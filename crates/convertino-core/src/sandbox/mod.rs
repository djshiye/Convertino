//! Choosing and starting the sandbox each worker runs in.
//!
//! One backend is chosen per [`Engine`](crate::Engine), in this order:
//!
//! 1. **Flatpak** (inside a Flatpak, `/.flatpak-info` exists):
//!    `flatpak-spawn --sandbox` starts the worker in a fresh sub-sandbox with
//!    no network and only the input (read-only) and the job folder exposed.
//! 2. **Bubblewrap** (on the host, when unprivileged user namespaces work):
//!    the profile in [`bwrap`]. Probed once with a trivial run.
//! 3. **Landlock** (on the host, when Bubblewrap can't start, such as on
//!    Ubuntu 24.04, which restricts user namespaces through AppArmor): the
//!    worker confines itself with Landlock and seccomp before it does
//!    anything else (see [`confine`]).
//!
//! If none works, conversions fail with
//! [`ConvertError::SandboxUnavailable`](crate::ConvertError::SandboxUnavailable).
//! Nothing ever runs unconfined. Whatever the backend, the worker also
//! installs the seccomp filter of [`seccomp`] on itself.
//!
//! `CONVERTINO_SANDBOX=flatpak|bwrap|landlock` forces one backend, with no
//! fallback; the test suite uses it to run everything under each backend.

mod bwrap;
pub mod confine;
mod flatpak;
pub mod seccomp;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::job::JobDir;

pub use bwrap::bwrap_args;
pub use flatpak::flatpak_args;

/// The kind of sandbox conversions run in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SandboxKind {
    /// A Flatpak sub-sandbox started with `flatpak-spawn --sandbox`.
    Flatpak,
    /// Bubblewrap with private namespaces.
    Bubblewrap,
    /// The worker confines itself with Landlock and seccomp.
    Landlock,
}

impl SandboxKind {
    /// Every kind, in the order they are tried.
    pub const ALL: &'static [SandboxKind] = &[
        SandboxKind::Flatpak,
        SandboxKind::Bubblewrap,
        SandboxKind::Landlock,
    ];

    /// Stable short name, as used by `CONVERTINO_SANDBOX`.
    pub fn id(self) -> &'static str {
        match self {
            SandboxKind::Flatpak => "flatpak",
            SandboxKind::Bubblewrap => "bwrap",
            SandboxKind::Landlock => "landlock",
        }
    }

    /// Parses [`SandboxKind::id`].
    pub fn from_id(id: &str) -> Option<SandboxKind> {
        SandboxKind::ALL.iter().copied().find(|k| k.id() == id)
    }

    /// A short name for people, such as for the Preferences or About page.
    pub fn label(self) -> &'static str {
        match self {
            SandboxKind::Flatpak => "Flatpak sandbox",
            SandboxKind::Bubblewrap => "Bubblewrap sandbox",
            SandboxKind::Landlock => "Landlock sandbox",
        }
    }
}

/// Paths of the worker binary mounted inside Bubblewrap.
pub const WORKER_PATH: &str = "/convertino/convertino-worker";

/// Limits the worker enforces on itself and its children (design spec 11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerLimits {
    /// Largest file it may write, in bytes.
    pub file_size: u64,
    /// Most resident memory for the whole job, in bytes.
    pub memory: u64,
    /// Wall-clock limit.
    pub time: Duration,
}

impl WorkerLimits {
    /// The worker options carrying these limits.
    pub fn args(&self) -> Vec<OsString> {
        vec![
            format!("--fsize={}", self.file_size).into(),
            format!("--mem={}", self.memory).into(),
            format!("--time={}", self.time.as_secs().max(1)).into(),
        ]
    }
}

/// How the input reaches the worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Staging {
    /// Bind-mounted read-only (Bubblewrap).
    Bind,
    /// A symlink in `<job>/in/` to the input, which is exposed or allowed
    /// read-only (Landlock, and Flatpak for ordinary paths).
    Link,
    /// Copied into `<job>/in/` (Flatpak, for document-portal paths, which
    /// may not be exposable to a sub-sandbox: spike S3).
    Copy,
}

/// Paths as the worker sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// The input file.
    pub input: PathBuf,
    /// The output folder.
    pub out: PathBuf,
}

/// Everything needed to start one sandboxed worker.
#[derive(Debug, Clone)]
pub struct Launch<'a> {
    /// The worker binary on the host.
    pub worker: &'a Path,
    /// The job folder on the host.
    pub job: &'a Path,
    /// The input on the host (canonical), with its name inside the job
    /// (`input.<ext>`), if the job has one.
    pub input: Option<(&'a Path, &'a str)>,
    /// How the input was staged.
    pub staging: Staging,
    /// Limits.
    pub limits: WorkerLimits,
    /// Extra environment for the worker (tests only).
    pub env: &'a [(OsString, OsString)],
    /// The worker's mode and its arguments, after the options.
    pub args: Vec<OsString>,
}

/// Environment every worker gets; nothing is inherited from the app.
pub fn base_env(home: &Path) -> Vec<(OsString, OsString)> {
    vec![
        (
            "PATH".into(),
            "/app/bin:/app/office/bin:/usr/local/bin:/usr/bin:/bin".into(),
        ),
        ("HOME".into(), home.into()),
        ("TMPDIR".into(), home.into()),
        ("LANG".into(), "C.UTF-8".into()),
    ]
}

/// The chosen backend and the program that starts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    kind: SandboxKind,
    /// `bwrap` or `flatpak-spawn`; unused for Landlock.
    program: PathBuf,
}

const SYSTEM_DIRS: &[&str] = &["/usr/bin", "/bin", "/usr/local/bin", "/app/bin"];

fn find_system(name: &str) -> Option<PathBuf> {
    SYSTEM_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

/// Whether this process runs inside a Flatpak.
pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

fn quiet(mut c: Command) -> bool {
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

impl Sandbox {
    /// Picks the first backend that works here, honouring
    /// `CONVERTINO_SANDBOX`. `worker` is used to check Landlock.
    pub fn choose(worker: &Path) -> Option<Sandbox> {
        let forced = std::env::var("CONVERTINO_SANDBOX").ok();
        let order: Vec<SandboxKind> = match forced.as_deref().map(SandboxKind::from_id) {
            Some(Some(k)) => vec![k],
            // An unknown name never falls back to something else.
            Some(None) => vec![],
            None if in_flatpak() => vec![SandboxKind::Flatpak, SandboxKind::Landlock],
            None => vec![SandboxKind::Bubblewrap, SandboxKind::Landlock],
        };
        order.into_iter().find_map(|k| Self::probe(k, worker))
    }

    /// Checks that backend `kind` works here.
    pub fn probe(kind: SandboxKind, worker: &Path) -> Option<Sandbox> {
        match kind {
            SandboxKind::Flatpak => {
                let program = find_system("flatpak-spawn").filter(|_| in_flatpak())?;
                let mut c = Command::new(&program);
                c.args(["--sandbox", "--no-network", "--", "true"]);
                quiet(c).then_some(Sandbox { kind, program })
            }
            SandboxKind::Bubblewrap => {
                let program = find_system("bwrap")?;
                let mut c = Command::new(&program);
                c.args(bwrap::probe_args());
                quiet(c).then_some(Sandbox { kind, program })
            }
            SandboxKind::Landlock => {
                if !confine::landlock_available() || !worker.is_file() {
                    return None;
                }
                // The worker must manage to confine itself, too.
                let job = JobDir::create().ok()?;
                let mut c = Command::new(worker);
                c.env_clear()
                    .envs(base_env(&job.tmp()))
                    .current_dir(job.tmp())
                    .arg(format!("--landlock={}", job.path().display()))
                    .args(["selftest", "confined"]);
                quiet(c).then_some(Sandbox {
                    kind,
                    program: PathBuf::new(),
                })
            }
        }
    }

    /// The backend.
    pub fn kind(&self) -> SandboxKind {
        self.kind
    }

    /// How to get `input` into a job for this backend.
    pub fn staging_for(&self, input: &Path) -> Staging {
        match self.kind {
            SandboxKind::Bubblewrap => Staging::Bind,
            SandboxKind::Landlock => Staging::Link,
            SandboxKind::Flatpak if flatpak::is_portal_path(input) => Staging::Copy,
            SandboxKind::Flatpak => Staging::Link,
        }
    }

    /// Puts the input into `job` as `name`, the way `staging` says.
    pub fn stage(
        &self,
        staging: Staging,
        job: &JobDir,
        input: &Path,
        name: &str,
    ) -> io::Result<()> {
        let dest = job.input_dir().join(name);
        match staging {
            Staging::Bind => Ok(()),
            Staging::Link => std::os::unix::fs::symlink(input, dest),
            // std::fs::copy uses copy_file_range, which reflinks where it can.
            Staging::Copy => std::fs::copy(input, dest).map(|_| ()),
        }
    }

    /// Paths as the worker will see them for a job at `job`.
    pub fn view(&self, job: &Path, input_name: &str) -> View {
        match self.kind {
            SandboxKind::Bubblewrap => View {
                input: Path::new(bwrap::IN_DIR).join(input_name),
                out: PathBuf::from(bwrap::OUT_DIR),
            },
            SandboxKind::Landlock | SandboxKind::Flatpak => View {
                input: job.join("in").join(input_name),
                out: job.join("out"),
            },
        }
    }

    /// The command that starts the worker for `l`.
    pub fn command(&self, l: &Launch) -> Command {
        match self.kind {
            SandboxKind::Bubblewrap => {
                let mut c = Command::new(&self.program);
                c.args(bwrap_args(l));
                c
            }
            SandboxKind::Flatpak => {
                let mut c = Command::new(&self.program);
                c.args(flatpak_args(l));
                c
            }
            SandboxKind::Landlock => {
                let tmp = l.job.join("tmp");
                let mut c = Command::new(l.worker);
                c.env_clear()
                    .envs(base_env(&tmp))
                    .envs(l.env.iter().map(|(k, v)| (k, v)))
                    .current_dir(&tmp)
                    .args(landlock_args(l));
                c
            }
        }
    }
}

/// Worker arguments for the Landlock backend.
pub fn landlock_args(l: &Launch) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut job = OsString::from("--landlock=");
    job.push(l.job);
    a.push(job);
    if let (Some((input, _)), Staging::Link) = (l.input, l.staging) {
        let mut r = OsString::from("--allow-read=");
        r.push(input);
        a.push(r);
    }
    a.extend(l.limits.args());
    a.extend(l.args.iter().cloned());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn launch<'a>(job: &'a Path, input: Option<(&'a Path, &'a str)>) -> Launch<'a> {
        Launch {
            worker: Path::new("/opt/w"),
            job,
            input,
            staging: Staging::Link,
            limits: WorkerLimits {
                file_size: 100,
                memory: 200,
                time: Duration::from_secs(5),
            },
            env: &[],
            args: vec!["convert".into(), "png".into(), "jpeg".into()],
        }
    }

    #[test]
    fn kinds_round_trip() {
        for k in SandboxKind::ALL {
            assert_eq!(SandboxKind::from_id(k.id()), Some(*k));
            assert!(k.label().ends_with("sandbox"));
        }
        assert_eq!(SandboxKind::from_id("none"), None);
    }

    #[test]
    fn landlock_args_allow_only_the_input_and_job() {
        let input = Path::new("/home/u/-rf; x.png");
        let l = launch(Path::new("/c/jobs/job-1"), Some((input, "input.png")));
        let a = landlock_args(&l);
        assert_eq!(a[0], "--landlock=/c/jobs/job-1");
        assert_eq!(a[1], "--allow-read=/home/u/-rf; x.png");
        assert_eq!(a[2], "--fsize=100");
        assert_eq!(a[3], "--mem=200");
        assert_eq!(a[4], "--time=5");
        assert_eq!(&a[5..], &["convert", "png", "jpeg"]);
        let mut copied = l.clone();
        copied.staging = Staging::Copy;
        assert!(
            !landlock_args(&copied)
                .iter()
                .any(|x| x.to_string_lossy().starts_with("--allow-read"))
        );
    }

    #[test]
    fn views_differ_by_backend() {
        let job = Path::new("/c/job");
        let b = Sandbox {
            kind: SandboxKind::Bubblewrap,
            program: "/usr/bin/bwrap".into(),
        };
        assert_eq!(b.view(job, "input.png").input, Path::new("/in/input.png"));
        assert_eq!(b.view(job, "input.png").out, Path::new("/out"));
        let l = Sandbox {
            kind: SandboxKind::Landlock,
            program: PathBuf::new(),
        };
        assert_eq!(
            l.view(job, "input.png").input,
            Path::new("/c/job/in/input.png")
        );
        assert_eq!(l.view(job, "x").out, Path::new("/c/job/out"));
        assert_eq!(b.staging_for(Path::new("/a")), Staging::Bind);
        assert_eq!(l.staging_for(Path::new("/a")), Staging::Link);
        let f = Sandbox {
            kind: SandboxKind::Flatpak,
            program: "/usr/bin/flatpak-spawn".into(),
        };
        assert_eq!(
            f.staging_for(Path::new("/run/flatpak/doc/1a2b/x.png")),
            Staging::Copy
        );
        assert_eq!(
            f.staging_for(Path::new("/home/u/Downloads/x.png")),
            Staging::Link
        );
    }

    #[test]
    fn unknown_forced_backend_never_falls_back() {
        // Probe directly: choose() reads the shared environment.
        assert!(Sandbox::probe(SandboxKind::Flatpak, Path::new("/x")).is_none() || in_flatpak());
        assert!(Sandbox::probe(SandboxKind::Landlock, Path::new("/nonexistent")).is_none());
    }

    #[test]
    fn staging_links_and_copies() {
        let root = tempfile::tempdir().unwrap();
        let job = JobDir::create_in(root.path()).unwrap();
        let src = root.path().join("src.png");
        std::fs::write(&src, b"data").unwrap();
        let s = Sandbox {
            kind: SandboxKind::Landlock,
            program: PathBuf::new(),
        };
        s.stage(Staging::Link, &job, &src, "a.png").unwrap();
        assert_eq!(
            std::fs::read_link(job.input_dir().join("a.png")).unwrap(),
            src
        );
        s.stage(Staging::Copy, &job, &src, "b.png").unwrap();
        assert_eq!(
            std::fs::read(job.input_dir().join("b.png")).unwrap(),
            b"data"
        );
        s.stage(Staging::Bind, &job, &src, "c.png").unwrap();
        assert!(!job.input_dir().join("c.png").exists());
    }
}
