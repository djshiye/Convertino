//! Output file names: clean, readable, and never clobbering an existing file.

use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};

/// Longest stem kept, in bytes, leaving room for " (999).extension".
const MAX_STEM_BYTES: usize = 200;

/// Makes a safe, readable file stem from the source file name.
///
/// Keeps Unicode and spaces, removes path separators and control characters,
/// stops names from starting with a dot or dash, and limits the length.
pub fn clean_stem(source: &Path) -> String {
    let raw = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_start_matches(['.', '-', ' ']);
    let mut s = s.to_owned();
    if s.len() > MAX_STEM_BYTES {
        let mut cut = MAX_STEM_BYTES;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s = s.trim_end().to_owned();
    }
    if s.is_empty() {
        "Converted".to_owned()
    } else {
        s
    }
}

/// The `n`th candidate name: `stem.ext`, then `stem (1).ext`, `stem (2).ext`, ...
/// An empty `ext` gives a folder name.
pub fn candidate(stem: &str, ext: &str, n: u32) -> String {
    let base = if n == 0 {
        stem.to_owned()
    } else {
        format!("{stem} ({n})")
    };
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}

/// Moves `from` into `dir` as `stem.ext`, or the first free `stem (n).ext`.
///
/// Uses `renameat2(RENAME_NOREPLACE)` so an existing file, folder or symlink
/// at the destination is never replaced, even if one appears during the move.
/// Both paths must be on the same file system.
pub fn move_into_place(from: &Path, dir: &Path, stem: &str, ext: &str) -> io::Result<PathBuf> {
    for n in 0..1000 {
        let dest = dir.join(candidate(stem, ext, n));
        match renameat_with(CWD, from, CWD, &dest, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(dest),
            Err(rustix::io::Errno::EXIST) => continue,
            Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS) => {
                return link_fallback(from, dir, stem, ext, n);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// For file systems without `RENAME_NOREPLACE`: `link()` also refuses to
/// replace, but only works for files.
fn link_fallback(
    from: &Path,
    dir: &Path,
    stem: &str,
    ext: &str,
    start: u32,
) -> io::Result<PathBuf> {
    if !std::fs::symlink_metadata(from)?.is_file() {
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
    for n in start..1000 {
        let dest = dir.join(candidate(stem, ext, n));
        match std::fs::hard_link(from, &dest) {
            Ok(()) => {
                std::fs::remove_file(from)?;
                return Ok(dest);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_are_cleaned() {
        assert_eq!(
            clean_stem(Path::new("/x/Holiday photo.HEIC")),
            "Holiday photo"
        );
        assert_eq!(clean_stem(Path::new("über café 🎉.png")), "über café 🎉");
        assert_eq!(clean_stem(Path::new("-rf.txt")), "rf");
        assert_eq!(clean_stem(Path::new(".hidden.txt")), "hidden");
        assert_eq!(clean_stem(Path::new("a\nb\tc.txt")), "a b c");
        assert_eq!(clean_stem(Path::new("---.txt")), "Converted");
        assert_eq!(clean_stem(Path::new("")), "Converted");
        let long = format!("{}.txt", "é".repeat(300));
        let s = clean_stem(Path::new(&long));
        assert!(s.len() <= MAX_STEM_BYTES && s.chars().all(|c| c == 'é'));
    }

    #[test]
    fn candidates_count_up() {
        assert_eq!(candidate("a", "png", 0), "a.png");
        assert_eq!(candidate("a", "png", 2), "a (2).png");
        assert_eq!(candidate("a", "", 1), "a (1)");
    }

    #[test]
    fn never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("out.png"), b"keep me").unwrap();
        std::fs::write(dir.path().join("out (1).png"), b"keep me too").unwrap();
        let src = dir.path().join("tmp");
        std::fs::write(&src, b"new").unwrap();
        let dest = move_into_place(&src, dir.path(), "out", "png").unwrap();
        assert_eq!(dest, dir.path().join("out (2).png"));
        assert_eq!(
            std::fs::read(dir.path().join("out.png")).unwrap(),
            b"keep me"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        assert!(!src.exists());
    }

    #[test]
    fn does_not_follow_or_replace_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret");
        std::fs::write(&target, b"secret").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("out.txt")).unwrap();
        let src = dir.path().join("tmp");
        std::fs::write(&src, b"new").unwrap();
        let dest = move_into_place(&src, dir.path(), "out", "txt").unwrap();
        assert_eq!(dest, dir.path().join("out (1).txt"));
        assert_eq!(std::fs::read(&target).unwrap(), b"secret");
    }

    #[test]
    fn moves_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("pages")).unwrap();
        let src = dir.path().join("tmpdir");
        std::fs::create_dir(&src).unwrap();
        let dest = move_into_place(&src, dir.path(), "pages", "").unwrap();
        assert_eq!(dest, dir.path().join("pages (1)"));
        assert!(dest.is_dir());
    }
}
