//! The Bubblewrap profile.
//!
//! Inside the sandbox the worker sees:
//! - read-only system files (`/usr` and a few `/etc` entries for fonts, the
//!   dynamic linker and LibreOffice),
//! - the input file, read-only, as `/in/input.<ext>`,
//! - the job's output folder at `/out` and its scratch folder at `/tmp`,
//!
//! and nothing else: no home folder, no network, no other processes, no
//! session bus, no capabilities. The worker sets its own resource limits
//! and seccomp filter once it starts (see [`super::confine`]).

use std::ffi::OsString;
use std::path::Path;

use super::{Launch, Staging, WORKER_PATH, base_env};

/// Folder holding the input inside the sandbox.
pub const IN_DIR: &str = "/in";
/// Output folder inside the sandbox.
pub const OUT_DIR: &str = "/out";

/// Entries of `/etc` some converters need. Everything else stays hidden,
/// including `/etc/passwd` and `/etc/group`: no backend needs them
/// (LibreOffice, FFmpeg, Pandoc, Poppler and libheif were checked).
const ETC_ENTRIES: &[&str] = &[
    "/etc/fonts",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/alternatives",
    "/etc/localtime",
    "/etc/libreoffice",
];

/// `/usr`, plus the merged-`/usr` links or folders at the top level.
fn system_args() -> Vec<OsString> {
    let mut a: Vec<OsString> = ["--ro-bind", "/usr", "/usr"].map(OsString::from).to_vec();
    for dir in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
        let p = Path::new(dir);
        match std::fs::read_link(p) {
            Ok(target) => a.extend(["--symlink".into(), target.into_os_string(), dir.into()]),
            Err(_) if p.is_dir() => a.extend(["--ro-bind".into(), dir.into(), dir.into()]),
            Err(_) => {}
        }
    }
    a
}

/// Arguments for the one-off check that Bubblewrap can start at all.
pub fn probe_args() -> Vec<OsString> {
    let mut a: Vec<OsString> = ["--unshare-all", "--die-with-parent", "--cap-drop", "ALL"]
        .map(OsString::from)
        .to_vec();
    a.extend(system_args());
    a.extend(["--", "/usr/bin/true"].map(OsString::from));
    a
}

/// The full argument list for `bwrap` (not including `bwrap` itself).
pub fn bwrap_args(l: &Launch) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
    ]
    .map(OsString::from)
    .to_vec();
    a.extend(system_args());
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
            "--dir",
            IN_DIR,
        ]
        .map(OsString::from),
    );
    if let (Some((input, name)), Staging::Bind) = (l.input, l.staging) {
        a.push("--ro-bind".into());
        a.push(input.as_os_str().to_owned());
        a.push(Path::new(IN_DIR).join(name).into_os_string());
    }
    // Scratch space is on disk in the job folder, not a tmpfs, so a large
    // temporary file can't eat RAM outside the memory watchdog's view.
    a.push("--bind".into());
    a.push(l.job.join("out").into_os_string());
    a.push(OUT_DIR.into());
    a.push("--bind".into());
    a.push(l.job.join("tmp").into_os_string());
    a.push("/tmp".into());
    a.push("--ro-bind".into());
    a.push(l.worker.as_os_str().to_owned());
    a.push(WORKER_PATH.into());
    a.extend(["--chdir", "/tmp", "--clearenv"].map(OsString::from));
    for (k, v) in base_env(Path::new("/tmp")).iter().chain(l.env) {
        a.extend(["--setenv".into(), k.clone(), v.clone()]);
    }
    a.push("--".into());
    a.push(WORKER_PATH.into());
    a.extend(l.limits.args());
    a.extend(l.args.iter().cloned());
    a
}

#[cfg(test)]
mod tests {
    use super::super::tests::launch;
    use super::*;

    fn strings(a: &[OsString]) -> Vec<String> {
        a.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn hostile_names_stay_single_arguments() {
        let input = Path::new("/home/u/--help; rm -rf ~ $(id).png");
        let mut l = launch(Path::new("/c/job-x"), Some((input, "input.png")));
        l.staging = Staging::Bind;
        let args = bwrap_args(&l);
        let pos = args.iter().position(|a| a == input.as_os_str()).unwrap();
        assert_eq!(args[pos - 1], "--ro-bind");
        assert_eq!(args[pos + 1], "/in/input.png");
    }

    #[test]
    fn isolates_network_home_and_env() {
        let mut l = launch(
            Path::new("/c/job-x"),
            Some((Path::new("/a.png"), "input.png")),
        );
        l.staging = Staging::Bind;
        let s = strings(&bwrap_args(&l));
        for flag in [
            "--unshare-all",
            "--clearenv",
            "--die-with-parent",
            "--new-session",
        ] {
            assert!(s.contains(&flag.to_owned()), "{flag}");
        }
        assert!(!s.iter().any(|a| a == "--share-net"));
        assert!(!s.iter().any(|a| a.starts_with("/home")));
        assert!(!s.iter().any(|a| a == "/etc/passwd" || a == "/etc/group"));
        assert!(
            !s.windows(2).any(|w| w[0] == "--ro-bind" && w[1] == "/etc"),
            "no whole /etc"
        );
        assert!(!s.iter().any(|a| a == "--tmpfs"), "scratch is on disk");
        assert!(
            s.windows(3)
                .any(|w| w[0] == "--bind" && w[1] == "/c/job-x/out" && w[2] == "/out")
        );
        assert!(
            s.windows(3)
                .any(|w| w[0] == "--bind" && w[1] == "/c/job-x/tmp" && w[2] == "/tmp")
        );
        let sep = s.iter().position(|a| a == "--").unwrap();
        assert_eq!(s[sep + 1], WORKER_PATH);
        assert_eq!(s[sep + 2], "--fsize=100");
        assert_eq!(s.last().unwrap(), "jpeg");
    }

    #[test]
    fn probe_runs_true() {
        let s = strings(&probe_args());
        assert!(s.contains(&"--unshare-all".to_owned()));
        assert_eq!(s.last().unwrap(), "/usr/bin/true");
    }
}
