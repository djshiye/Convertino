//! Starting the worker in a Flatpak sub-sandbox (design spec 11):
//!
//! ```text
//! flatpak-spawn --sandbox --no-network --watch-bus --clear-env
//!     --sandbox-expose-path-ro=<input> --sandbox-expose-path=<job dir>
//!     --directory=<job dir>/tmp --env=… -- convertino-worker …
//! ```
//!
//! The sub-sandbox has no network, no D-Bus, no home folder; it sees the
//! input read-only and the job folder read-write. `--watch-bus` ends it if
//! Convertino goes away. Inputs from the document portal are copied into
//! the job folder first instead of exposed (spike S3 is still open).

use std::ffi::OsString;
use std::path::Path;

use super::{Launch, Staging, base_env};

/// Whether `path` is a document-portal path, which may not be exposable to
/// a sub-sandbox.
pub fn is_portal_path(path: &Path) -> bool {
    path.starts_with("/run/flatpak/doc")
        || (path.starts_with("/run/user")
            && path
                .components()
                .nth(4)
                .is_some_and(|c| c.as_os_str() == "doc"))
}

fn opt(name: &str, value: &Path) -> OsString {
    let mut o = OsString::from(name);
    o.push("=");
    o.push(value);
    o
}

/// The argument list for `flatpak-spawn` (not including the program).
pub fn flatpak_args(l: &Launch) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["--sandbox", "--no-network", "--watch-bus", "--clear-env"]
        .map(OsString::from)
        .to_vec();
    if let (Some((input, _)), Staging::Link) = (l.input, l.staging) {
        a.push(opt("--sandbox-expose-path-ro", input));
    }
    a.push(opt("--sandbox-expose-path", l.job));
    a.push(opt("--directory", &l.job.join("tmp")));
    for (k, v) in base_env(&l.job.join("tmp")).iter().chain(l.env) {
        let mut e = OsString::from("--env=");
        e.push(k);
        e.push("=");
        e.push(v);
        a.push(e);
    }
    a.push("--".into());
    a.push(l.worker.as_os_str().to_owned());
    a.extend(l.limits.args());
    a.extend(l.args.iter().cloned());
    a
}

#[cfg(test)]
mod tests {
    use super::super::tests::launch;
    use super::*;

    #[test]
    fn builds_the_spec_command() {
        let job =
            Path::new("/home/u/.var/app/io.github.djshiye.Convertino/cache/convertino/jobs/job-1");
        let input = Path::new("/home/u/Downloads/a b;$(x).png");
        let l = launch(job, Some((input, "input.png")));
        let a: Vec<String> = flatpak_args(&l)
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &a[..4],
            &["--sandbox", "--no-network", "--watch-bus", "--clear-env"]
        );
        assert_eq!(
            a[4],
            "--sandbox-expose-path-ro=/home/u/Downloads/a b;$(x).png"
        );
        assert_eq!(a[5], format!("--sandbox-expose-path={}", job.display()));
        assert_eq!(a[6], format!("--directory={}/tmp", job.display()));
        assert!(a.contains(&format!("--env=TMPDIR={}/tmp", job.display())));
        assert!(
            !a.iter()
                .any(|x| x.contains("share=network") || x == "--share-net")
        );
        let sep = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[sep + 1], "/opt/w");
        assert_eq!(a[sep + 2], "--fsize=100");
        assert_eq!(a.last().unwrap(), "jpeg");
    }

    #[test]
    fn copied_inputs_are_not_exposed() {
        let job = Path::new("/c/job");
        let input = Path::new("/run/flatpak/doc/abc/x.png");
        let mut l = launch(job, Some((input, "input.png")));
        l.staging = Staging::Copy;
        let a = flatpak_args(&l);
        assert!(
            !a.iter()
                .any(|x| x.to_string_lossy().contains("expose-path-ro"))
        );
        assert!(a.iter().any(|x| x == "--sandbox-expose-path=/c/job"));
    }

    #[test]
    fn portal_paths() {
        assert!(is_portal_path(Path::new("/run/flatpak/doc/abc/x.png")));
        assert!(is_portal_path(Path::new("/run/user/1000/doc/abc/x.png")));
        assert!(!is_portal_path(Path::new("/run/user/1000/x.png")));
        assert!(!is_portal_path(Path::new("/home/u/doc/x.png")));
    }
}
