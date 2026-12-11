//! Building the Bubblewrap command line that confines a conversion.
//!
//! Inside the sandbox the worker sees:
//! - read-only system files (`/usr` and a few `/etc` entries for fonts and the
//!   dynamic linker),
//! - the input file, read-only, as `/in/input.<ext>`,
//! - an empty private output folder at `/out`,
//! - a private `/tmp`,
//!
//! and nothing else: no home folder, no network, no other processes, no
//! session bus, no capabilities. Resource limits are applied with `prlimit`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Where the worker binary is mounted inside the sandbox.
pub const WORKER_PATH: &str = "/convertino/convertino-worker";
/// Folder holding the input inside the sandbox.
pub const IN_DIR: &str = "/in";
/// Output folder inside the sandbox.
pub const OUT_DIR: &str = "/out";

/// Entries of `/etc` some converters need. Everything else stays hidden.
const ETC_ENTRIES: &[&str] = &[
    "/etc/fonts",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/alternatives",
    "/etc/localtime",
    "/etc/libreoffice",
    "/etc/passwd",
    "/etc/group",
    "/etc/nsswitch.conf",
];

/// Kernel resource limits for one conversion. Memory is not limited here:
/// the engine watches resident memory instead, because FFmpeg and
/// LibreOffice reserve far more address space than they use.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Largest file the worker may write, in bytes.
    pub file_size: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { file_size: 8 << 30 }
    }
}

/// Everything needed to start one sandboxed worker.
#[derive(Debug, Clone)]
pub struct SandboxSpec<'a> {
    /// Path to `bwrap`.
    pub bwrap: &'a Path,
    /// Path to `prlimit`, if available.
    pub prlimit: Option<&'a Path>,
    /// The worker binary on the host.
    pub worker: &'a Path,
    /// The input file on the host (already canonical).
    pub input: &'a Path,
    /// File name for the input inside the sandbox, such as `input.png`.
    pub input_name: &'a str,
    /// The private output folder on the host.
    pub out_dir: &'a Path,
    /// Arguments passed to the worker after its path.
    pub worker_args: Vec<OsString>,
    /// Resource limits.
    pub limits: Limits,
}

impl SandboxSpec<'_> {
    /// The full argument list for `bwrap` (not including `bwrap` itself).
    pub fn args(&self) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
        push(&[
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
        ]);
        for dir in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
            let p = Path::new(dir);
            match std::fs::read_link(p) {
                Ok(target) => {
                    a.extend(["--symlink".into(), target.into_os_string(), dir.into()]);
                }
                Err(_) if p.is_dir() => a.extend(["--ro-bind".into(), dir.into(), dir.into()]),
                Err(_) => {}
            }
        }
        // Flatpak runtimes keep tools in /app.
        if Path::new("/app/bin").is_dir() {
            a.extend(["--ro-bind".into(), "/app".into(), "/app".into()]);
        }
        for e in ETC_ENTRIES {
            a.extend(["--ro-bind-try".into(), (*e).into(), (*e).into()]);
        }
        a.extend(
            [
                "--ro-bind-try",
                "/var/cache/fontconfig",
                "/var/cache/fontconfig",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--dir",
                IN_DIR,
            ]
            .map(OsString::from),
        );
        a.push("--ro-bind".into());
        a.push(self.input.as_os_str().to_owned());
        a.push(in_path(self.input_name).into_os_string());
        a.push("--bind".into());
        a.push(self.out_dir.as_os_str().to_owned());
        a.push(OUT_DIR.into());
        a.push("--ro-bind".into());
        a.push(self.worker.as_os_str().to_owned());
        a.push(WORKER_PATH.into());
        a.extend(
            [
                "--chdir",
                "/tmp",
                "--clearenv",
                "--setenv",
                "PATH",
                "/app/bin:/usr/local/bin:/usr/bin",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "TMPDIR",
                "/tmp",
                "--setenv",
                "LANG",
                "C.UTF-8",
                "--",
            ]
            .map(OsString::from),
        );
        if let Some(prlimit) = self.prlimit {
            a.push(prlimit.as_os_str().to_owned());
            a.push(format!("--fsize={}", self.limits.file_size).into());
            a.push("--core=0".into());
            a.push("--nofile=256".into());
            a.push("--".into());
        }
        a.push(WORKER_PATH.into());
        a.extend(self.worker_args.iter().cloned());
        a
    }
}

/// Path of the input inside the sandbox.
pub fn in_path(input_name: &str) -> PathBuf {
    Path::new(IN_DIR).join(input_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec<'a>(input: &'a Path, out: &'a Path) -> SandboxSpec<'a> {
        SandboxSpec {
            bwrap: Path::new("/usr/bin/bwrap"),
            prlimit: Some(Path::new("/usr/bin/prlimit")),
            worker: Path::new("/opt/w"),
            input,
            input_name: "input.png",
            out_dir: out,
            worker_args: vec!["png".into(), "jpeg".into()],
            limits: Limits::default(),
        }
    }

    #[test]
    fn hostile_names_stay_single_arguments() {
        let input = Path::new("/home/u/--help; rm -rf ~ $(id).png");
        let args = spec(input, Path::new("/home/u/.convertino-x")).args();
        assert!(args.iter().any(|a| a == input.as_os_str()));
        let pos = args.iter().position(|a| a == input.as_os_str()).unwrap();
        assert_eq!(args[pos - 1], "--ro-bind");
        assert_eq!(args[pos + 1], "/in/input.png");
    }

    #[test]
    fn isolates_network_home_and_env() {
        let args = spec(Path::new("/a.png"), Path::new("/o")).args();
        let s: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(s.contains(&"--unshare-all".to_owned()));
        assert!(s.contains(&"--clearenv".to_owned()));
        assert!(s.contains(&"--die-with-parent".to_owned()));
        assert!(!s.iter().any(|a| a == "--share-net"));
        assert!(!s.iter().any(|a| a.starts_with("/home")));
        assert!(
            !s.windows(2).any(|w| w[0] == "--ro-bind" && w[1] == "/etc"),
            "no whole /etc"
        );
        let sep = s.iter().position(|a| a == "--").unwrap();
        assert_eq!(s[sep + 1], "/usr/bin/prlimit");
        assert_eq!(s.last().unwrap(), "jpeg");
    }
}
