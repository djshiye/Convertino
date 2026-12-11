//! Confinement the worker applies to itself at start-up, before it reads
//! the input or starts a converter. Everything here is inherited across
//! `fork` and `exec`, so it also binds FFmpeg, LibreOffice and the rest.
//!
//! - Resource limits: file size, open files, no core dumps, and death with
//!   the parent.
//! - Landlock (only for the [`Landlock`](super::SandboxKind::Landlock)
//!   backend): read-only system files and the input, read-write only the job
//!   folder, no TCP, no signals or abstract sockets outside the sandbox.
//! - The seccomp filter of [`super::seccomp`], in every backend.

use std::path::{Path, PathBuf};

use landlock::{
    ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset,
    RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
};
use rustix::process::{Resource, Rlimit, Signal};

use super::seccomp::{self, Profile};

/// Landlock version whose rules are tested here. Newer kernels enforce at
/// least this; older ones enforce what they can (see [`landlock_rules`]).
const LANDLOCK_ABI: ABI = ABI::V6;

/// System paths a converter may read and run, beyond the input itself.
/// `/etc` is cherry-picked: fonts, the dynamic linker cache, time zone and
/// LibreOffice's configuration.
///
/// `/etc/passwd` and `/etc/group` are not exposed: FFmpeg, Pandoc, Poppler
/// and libheif work without them.
///
/// LibreOffice does not work under this backend. It insists on creating
/// its single-instance socket directly in `/tmp` whenever `/tmp` looks
/// writable (it ignores `TMPDIR` for this), and exits when that fails.
/// Letting the sandbox create and delete sockets in the shared `/tmp`
/// would let a compromised converter replace other programs' sockets, so
/// that is not allowed; the capability check then hides LibreOffice's
/// conversions instead. Bubblewrap and Flatpak give it a private `/tmp`.
pub const READ_ONLY: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/app",
    "/etc/fonts",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/alternatives",
    "/etc/localtime",
    "/etc/libreoffice",
    "/var/cache/fontconfig",
    "/dev/urandom",
    "/dev/random",
    "/dev/zero",
];

/// Device files a converter may write to.
pub const READ_WRITE_DEVICES: &[&str] = &["/dev/null"];

/// What the worker should confine itself to, from its command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Confinement {
    /// Largest file it may write, in bytes.
    pub file_size: Option<u64>,
    /// Landlock: the job folder (read-write). `None` outside the Landlock
    /// backend, where a namespace sandbox already hides the file system.
    pub landlock_job: Option<PathBuf>,
    /// Landlock: extra files that may be read, such as the input.
    pub landlock_read: Vec<PathBuf>,
}

/// Why confinement failed. The worker refuses to run in every case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfineError {
    /// A resource limit could not be set.
    Limits,
    /// Landlock is missing or refused the rules.
    Landlock,
    /// The seccomp filter could not be installed.
    Seccomp,
}

/// Applies all confinement to the calling process. Must run before any
/// other thread starts: Landlock and seccomp bind the calling thread and
/// what it creates afterwards.
pub fn apply(c: &Confinement) -> Result<(), ConfineError> {
    limits(c.file_size)?;
    // Become a process-group leader so the whole job can be killed at once.
    // Fails harmlessly when the launcher already made us one.
    let _ = rustix::process::setsid();
    let profile = match &c.landlock_job {
        Some(job) => {
            landlock_rules(job, &c.landlock_read)?;
            Profile::Host
        }
        None => Profile::Namespaced,
    };
    if seccomp::install(profile) {
        Ok(())
    } else {
        Err(ConfineError::Seccomp)
    }
}

fn limits(file_size: Option<u64>) -> Result<(), ConfineError> {
    let set = |r, v: u64| {
        rustix::process::setrlimit(
            r,
            Rlimit {
                current: Some(v),
                maximum: Some(v),
            },
        )
        .map_err(|_| ConfineError::Limits)
    };
    set(Resource::Core, 0)?;
    set(Resource::Nofile, 256)?;
    if let Some(f) = file_size {
        set(Resource::Fsize, f)?;
    }
    rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
        .map_err(|_| ConfineError::Limits)
}

/// Adds a rule for `path` if it exists. Missing optional paths (no `/app`
/// outside Flatpak, no `/lib32` on most systems) are skipped.
fn beneath(path: &Path, access: landlock::BitFlags<AccessFs>) -> Option<PathBeneath<PathFd>> {
    let fd = PathFd::new(path).ok()?;
    let file_only = AccessFs::from_file(LANDLOCK_ABI);
    let access = if path.is_dir() {
        access
    } else {
        access & file_only
    };
    Some(PathBeneath::new(fd, access))
}

/// Restricts the process with Landlock. Fails if the kernel has no
/// Landlock at all; a kernel older than [`LANDLOCK_ABI`] enforces the
/// subset it knows (file access is covered from the first version; TCP
/// from version 4; signal and abstract-socket scoping from version 6 —
/// seccomp blocks network sockets either way).
pub fn landlock_rules(job: &Path, read: &[PathBuf]) -> Result<(), ConfineError> {
    let abi = LANDLOCK_ABI;
    let err = |_| ConfineError::Landlock;
    let read_access = AccessFs::from_read(abi);
    let all = AccessFs::from_all(abi);
    let mut rules: Vec<PathBeneath<PathFd>> = Vec::new();
    for p in READ_ONLY {
        rules.extend(beneath(Path::new(p), read_access));
    }
    for p in read {
        // The input must be readable; refuse to start without it.
        rules.push(beneath(p, read_access).ok_or(ConfineError::Landlock)?);
    }
    for p in READ_WRITE_DEVICES {
        rules.extend(beneath(
            Path::new(p),
            AccessFs::ReadFile | AccessFs::WriteFile,
        ));
    }
    rules.push(beneath(job, all).ok_or(ConfineError::Landlock)?);
    let status = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(all)
        .map_err(err)?
        .handle_access(AccessNet::from_all(abi))
        .map_err(err)?
        .scope(Scope::from_all(abi))
        .map_err(err)?
        .create()
        .map_err(err)?
        .add_rules(rules.into_iter().map(Ok::<_, landlock::RulesetError>))
        .map_err(err)?
        .restrict_self()
        .map_err(err)?;
    match status.ruleset {
        RulesetStatus::FullyEnforced | RulesetStatus::PartiallyEnforced => Ok(()),
        RulesetStatus::NotEnforced => Err(ConfineError::Landlock),
    }
}

/// Whether the running kernel enforces Landlock. Checked by restricting a
/// short-lived scratch thread, which leaves the rest of the process alone.
pub fn landlock_available() -> bool {
    std::thread::spawn(|| {
        Ruleset::default()
            .set_compatibility(CompatLevel::BestEffort)
            .handle_access(AccessFs::from_all(LANDLOCK_ABI))
            .and_then(|r| r.create())
            .and_then(|r| r.restrict_self())
            .is_ok_and(|s| s.ruleset != RulesetStatus::NotEnforced)
    })
    .join()
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landlock_binds_only_its_thread() {
        if !landlock_available() {
            eprintln!("skipped: no Landlock in this kernel");
            return;
        }
        let job = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"x").unwrap();
        let input = outside.path().join("input");
        std::fs::write(&input, b"in").unwrap();
        let (j, o, i) = (
            job.path().to_owned(),
            outside.path().to_owned(),
            input.clone(),
        );
        let res = std::thread::spawn(move || {
            landlock_rules(&j, std::slice::from_ref(&i)).unwrap();
            (
                std::fs::write(j.join("ok"), b"ok").is_ok(),
                std::fs::read(o.join("secret")).is_err(),
                std::fs::write(o.join("new"), b"x").is_err(),
                std::fs::read(&i).is_ok(),
                std::fs::write(&i, b"changed").is_err(),
                std::fs::read_dir("/usr/share").is_ok(),
            )
        })
        .join()
        .unwrap();
        assert_eq!(res, (true, true, true, true, true, true));
        assert!(std::fs::read(outside.path().join("secret")).is_ok());
    }

    #[test]
    fn landlock_needs_the_input_to_exist() {
        if !landlock_available() {
            return;
        }
        let job = tempfile::tempdir().unwrap();
        let j = job.path().to_owned();
        let r =
            std::thread::spawn(move || landlock_rules(&j, &[PathBuf::from("/nonexistent/input")]))
                .join()
                .unwrap();
        assert_eq!(r, Err(ConfineError::Landlock));
    }
}
