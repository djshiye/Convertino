use super::*;
use std::os::unix::fs::PermissionsExt;

fn names_for(stem: &'static str, ext: &'static str) -> impl Fn(u32) -> String {
    move |n| crate::naming::candidate(stem, ext, n)
}

fn src_file(dir: &Path, data: &[u8]) -> File {
    let p = dir.join("source");
    std::fs::write(&p, data).unwrap();
    File::open(p).unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn publish(out: &Path, src: &mut File, strategy: Strategy) -> io::Result<String> {
    let dir = OutputDir::open(out).unwrap();
    dir.publish_file(
        src,
        &names_for("out", "png"),
        &mut Copier::new(3, &mut |_, _| true),
        strategy,
    )
}

#[test]
fn every_strategy_numbers_and_never_overwrites() {
    for strategy in [Strategy::Rename, Strategy::Link, Strategy::Create] {
        let srcdir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("out.png"), b"keep").unwrap();
        std::fs::write(out.path().join("out (1).png"), b"keep 1").unwrap();
        let mut src = src_file(srcdir.path(), b"new");
        let name = publish(out.path(), &mut src, strategy).unwrap();
        assert_eq!(name, "out (2).png", "{strategy:?}");
        assert_eq!(std::fs::read(out.path().join("out.png")).unwrap(), b"keep");
        assert_eq!(std::fs::read(out.path().join(&name)).unwrap(), b"new");
        assert_eq!(
            listing(out.path()),
            vec!["out (1).png", "out (2).png", "out.png"],
            "no partial file left ({strategy:?})"
        );
        let mode = std::fs::metadata(out.path().join(&name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o666 & !crate::procfs::umask(),
            "{strategy:?}"
        );
    }
}

#[test]
fn symlinks_at_the_destination_are_not_followed() {
    let srcdir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let target = srcdir.path().join("secret");
    std::fs::write(&target, b"secret").unwrap();
    std::os::unix::fs::symlink(&target, out.path().join("out.png")).unwrap();
    std::os::unix::fs::symlink("/nonexistent", out.path().join("out (1).png")).unwrap();
    let mut src = src_file(srcdir.path(), b"new");
    let name = publish(out.path(), &mut src, Strategy::Rename).unwrap();
    assert_eq!(name, "out (2).png");
    assert_eq!(std::fs::read(&target).unwrap(), b"secret");
}

#[test]
fn the_open_folder_is_used_even_if_its_path_is_swapped() {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().join("Downloads");
    let moved = base.path().join("Moved");
    let elsewhere = base.path().join("Elsewhere");
    std::fs::create_dir(&real).unwrap();
    std::fs::create_dir(&elsewhere).unwrap();
    let dir = OutputDir::open(&real).unwrap();
    std::fs::rename(&real, &moved).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &real).unwrap();
    let mut src = src_file(base.path(), b"data");
    let name = dir
        .publish_file(
            &mut src,
            &names_for("a", "txt"),
            &mut Copier::new(4, &mut |_, _| true),
            Strategy::Rename,
        )
        .unwrap();
    assert!(moved.join(&name).is_file());
    assert!(listing(&elsewhere).is_empty());
}

#[test]
fn a_symlinked_folder_is_resolved_once() {
    let base = tempfile::tempdir().unwrap();
    std::fs::create_dir(base.path().join("real")).unwrap();
    std::os::unix::fs::symlink(base.path().join("real"), base.path().join("link")).unwrap();
    let mut src = src_file(base.path(), b"x");
    let name = publish(&base.path().join("link"), &mut src, Strategy::Rename).unwrap();
    assert!(base.path().join("real").join(name).is_file());
}

#[test]
fn works_across_file_systems() {
    // /dev/shm is a tmpfs; the source is on the disk holding the temp dir.
    let Ok(out) = tempfile::tempdir_in("/dev/shm") else {
        eprintln!("skipped: no /dev/shm");
        return;
    };
    let srcdir = tempfile::tempdir().unwrap();
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::metadata(p).unwrap().dev();
    if dev(srcdir.path()) == dev(out.path()) {
        eprintln!("note: the temp folder is on /dev/shm's file system too");
    }
    let data = vec![7u8; 3 << 20];
    let mut src = src_file(srcdir.path(), &data);
    let mut seen = Vec::new();
    let dir = OutputDir::open(out.path()).unwrap();
    let name = dir
        .publish_file(
            &mut src,
            &names_for("big", "bin"),
            &mut Copier::new(data.len() as u64, &mut |d, t| {
                seen.push((d, t));
                true
            }),
            Strategy::Rename,
        )
        .unwrap();
    assert_eq!(std::fs::read(out.path().join(name)).unwrap(), data);
    assert_eq!(seen.last().copied(), Some((3 << 20, 3 << 20)));
}

#[test]
fn cancelling_leaves_nothing() {
    let srcdir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut src = src_file(srcdir.path(), &vec![1u8; 1 << 20]);
    let dir = OutputDir::open(out.path()).unwrap();
    let err = dir
        .publish_file(
            &mut src,
            &names_for("a", "bin"),
            &mut Copier::new(1 << 20, &mut |_, _| false),
            Strategy::Rename,
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    assert!(listing(out.path()).is_empty());
}

#[test]
fn gives_up_after_999() {
    let srcdir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let dir = OutputDir::open(out.path()).unwrap();
    let mut src = src_file(srcdir.path(), b"x");
    let err = dir.publish_file(
        &mut src,
        &|_| "taken".to_owned(),
        &mut Copier::new(1, &mut |_, _| true),
        Strategy::Rename,
    );
    // "taken" is free the first time, then always taken.
    assert_eq!(err.unwrap(), "taken");
    let err = dir
        .publish_file(
            &mut src_file(srcdir.path(), b"y"),
            &|_| "taken".to_owned(),
            &mut Copier::new(1, &mut |_, _| true),
            Strategy::Rename,
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(listing(out.path()), vec!["taken"]);
    assert!(dir.make_folder(&|_| "taken".to_owned()).is_err());
}

#[test]
fn folders_are_numbered_and_copied() {
    let job = tempfile::tempdir().unwrap();
    let res = job.path().join("result");
    std::fs::create_dir_all(res.join("media")).unwrap();
    std::fs::write(res.join("page 1.png"), b"one").unwrap();
    std::fs::write(res.join("media").join("pic.png"), b"pic").unwrap();
    let out = tempfile::tempdir().unwrap();
    std::fs::create_dir(out.path().join("Report pages")).unwrap();
    let dir = OutputDir::open(out.path()).unwrap();
    let job_fd = open_dir_at(rustix::fs::CWD, job.path().as_os_str()).unwrap();
    let Found::Folder(src) = find_result(job_fd.as_fd(), "png").unwrap() else {
        panic!("expected a folder")
    };
    let name = dir
        .publish_folder(
            src.as_fd(),
            &names_for("Report pages", ""),
            &mut Copier::new(6, &mut |_, _| true),
        )
        .unwrap();
    assert_eq!(name, "Report pages (1)");
    let made = out.path().join(&name);
    assert_eq!(listing(&made), vec!["media", "page 1.png"]);
    assert_eq!(std::fs::read(made.join("media/pic.png")).unwrap(), b"pic");
}

#[test]
fn bad_folders_are_refused_and_removed() {
    let job = tempfile::tempdir().unwrap();
    let res = job.path().join("result");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("a.png"), b"a").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", res.join("b.png")).unwrap();
    let job_fd = open_dir_at(rustix::fs::CWD, job.path().as_os_str()).unwrap();
    assert!(find_result(job_fd.as_fd(), "png").is_err());
    // Even if handed over directly, copying stops and cleans up.
    let out = tempfile::tempdir().unwrap();
    let dir = OutputDir::open(out.path()).unwrap();
    let src = open_dir_at(rustix::fs::CWD, res.as_os_str()).unwrap();
    assert!(
        dir.publish_folder(
            src.as_fd(),
            &names_for("x", ""),
            &mut Copier::new(1, &mut |_, _| true)
        )
        .is_err()
    );
    assert!(listing(out.path()).is_empty());
}

#[test]
fn results_are_checked() {
    let job = tempfile::tempdir().unwrap();
    let fd = || open_dir_at(rustix::fs::CWD, job.path().as_os_str()).unwrap();
    assert!(find_result(fd().as_fd(), "png").is_err(), "nothing there");
    std::fs::write(job.path().join("result.png"), b"").unwrap();
    assert!(find_result(fd().as_fd(), "png").is_err(), "empty");
    std::fs::write(job.path().join("result.png"), b"x").unwrap();
    assert!(matches!(
        find_result(fd().as_fd(), "png"),
        Ok(Found::File(_))
    ));
    std::fs::remove_file(job.path().join("result.png")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", job.path().join("result.png")).unwrap();
    assert!(find_result(fd().as_fd(), "png").is_err(), "symlink");
    std::fs::remove_file(job.path().join("result.png")).unwrap();
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        job.path().join("result.png"),
        Mode::from_raw_mode(0o600),
    )
    .unwrap();
    assert!(
        find_result(fd().as_fd(), "png").is_err(),
        "fifo, without hanging"
    );
    std::fs::remove_file(job.path().join("result.png")).unwrap();
    std::fs::create_dir_all(job.path().join("result/a/b/c")).unwrap();
    std::fs::write(job.path().join("result/a/b/c/deep.png"), b"x").unwrap();
    assert!(find_result(fd().as_fd(), "png").is_err(), "too deep");
    std::fs::remove_dir_all(job.path().join("result")).unwrap();
    std::fs::create_dir_all(job.path().join("result")).unwrap();
    std::fs::write(job.path().join("result/.hidden"), b"x").unwrap();
    assert!(find_result(fd().as_fd(), "png").is_err(), "hidden name");
    std::fs::remove_file(job.path().join("result/.hidden")).unwrap();
    assert!(find_result(fd().as_fd(), "png").is_err(), "empty folder");
    std::fs::remove_dir(job.path().join("result")).unwrap();
    std::os::unix::fs::symlink("/etc", job.path().join("result")).unwrap();
    assert!(
        find_result(fd().as_fd(), "png").is_err(),
        "symlinked folder"
    );
}

#[test]
fn stale_partials_are_removed_but_live_ones_kept() {
    let out = tempfile::tempdir().unwrap();
    let stale = ".a.png.convertino-partial-abc123";
    let live = ".b.png.convertino-partial-def456";
    std::fs::write(out.path().join(stale), b"x").unwrap();
    std::fs::write(out.path().join(live), b"x").unwrap();
    std::fs::write(out.path().join("keep.png"), b"x").unwrap();
    std::fs::write(out.path().join(".convertino-partial-"), b"x").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", out.path().join(".c.convertino-partial-x")).unwrap();
    let lock = File::open(out.path().join(live)).unwrap();
    rustix::fs::flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
    OutputDir::open(out.path()).unwrap().clean_partials();
    assert_eq!(
        listing(out.path()),
        vec![
            ".b.png.convertino-partial-def456",
            ".c.convertino-partial-x",
            ".convertino-partial-",
            "keep.png"
        ]
    );
}

#[test]
fn partial_names() {
    assert!(is_partial_name(b".a.png.convertino-partial-x1"));
    assert!(!is_partial_name(b"a.png.convertino-partial-x1"));
    assert!(!is_partial_name(b".convertino-partial-x1"));
    assert!(!is_partial_name(b".a.convertino-partial-"));
    assert!(!is_partial_name(&[b'.', 0xFF]));
    assert_eq!(random_suffix().len(), 8);
    assert_ne!(random_suffix(), random_suffix());
}

#[test]
fn writability_is_checked() {
    let out = tempfile::tempdir().unwrap();
    assert!(OutputDir::open(out.path()).unwrap().writable());
    assert!(OutputDir::open(&out.path().join("missing")).is_err());
    assert!(OutputDir::open(Path::new("/etc/hostname")).is_err());
}

#[test]
fn copying_falls_back_to_read_write() {
    // A pipe can't be the source of copy_file_range on every kernel; the
    // read/write path must give the same result.
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"through a pipe").unwrap();
    drop(writer);
    let mut src = File::from(OwnedFd::from(reader));
    let out = tempfile::tempfile().unwrap();
    let mut dst = out.try_clone().unwrap();
    copy_data(&mut src, &mut dst, &mut Copier::new(0, &mut |_, _| true)).unwrap();
    let mut back = String::new();
    let mut o = out;
    o.seek(SeekFrom::Start(0)).unwrap();
    o.read_to_string(&mut back).unwrap();
    assert_eq!(back, "through a pipe");
}

/// Spec 7.2: "Replace" swaps the file in place, leaves no partial file, and
/// never follows a link at the name or puts a file over a folder.
#[test]
fn replace_overwrites_only_the_entry() {
    let srcdir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("out.png"), b"old").unwrap();
    let mut src = src_file(srcdir.path(), b"new");
    let name = publish(out.path(), &mut src, Strategy::Replace).unwrap();
    assert_eq!(name, "out.png");
    assert_eq!(std::fs::read(out.path().join("out.png")).unwrap(), b"new");
    assert_eq!(listing(out.path()), vec!["out.png"]);

    // A link at the name is replaced itself; its target is untouched.
    let target = elsewhere.path().join("precious");
    std::fs::write(&target, b"precious").unwrap();
    std::fs::remove_file(out.path().join("out.png")).unwrap();
    std::os::unix::fs::symlink(&target, out.path().join("out.png")).unwrap();
    let mut src = src_file(srcdir.path(), b"newer");
    publish(out.path(), &mut src, Strategy::Replace).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"precious");
    let meta = std::fs::symlink_metadata(out.path().join("out.png")).unwrap();
    assert!(meta.is_file());

    // A folder at the name is kept; the file gets the next free name.
    std::fs::remove_file(out.path().join("out.png")).unwrap();
    std::fs::create_dir(out.path().join("out.png")).unwrap();
    let mut src = src_file(srcdir.path(), b"x");
    let name = publish(out.path(), &mut src, Strategy::Replace).unwrap();
    assert_eq!(name, "out (1).png");
    assert!(out.path().join("out.png").is_dir());
}

#[test]
fn names_near_the_length_limit_publish() {
    // A 250-byte name is valid, but the partial file's name adds the marker
    // and used to pass the 255-byte limit, failing every such publish.
    let long = format!("{}.csv", "季".repeat(82));
    assert!(long.len() > 240 && long.len() <= 255);
    for strategy in [Strategy::Rename, Strategy::Link, Strategy::Create] {
        let srcdir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let mut src = src_file(srcdir.path(), b"data");
        let dir = OutputDir::open(out.path()).unwrap();
        let fixed = long.clone();
        let name = dir
            .publish_file(
                &mut src,
                &move |_| fixed.clone(),
                &mut Copier::new(4, &mut |_, _| true),
                strategy,
            )
            .unwrap();
        assert_eq!(name, long);
        assert_eq!(listing(out.path()), vec![long.clone()], "{strategy:?}");
        assert_eq!(std::fs::read(out.path().join(&long)).unwrap(), b"data");
    }
}
