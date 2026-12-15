//! Sandbox checks with a stand-in backend that tries to break out (design
//! spec 14, item 14), under every host backend that works here.
//!
//! The "stub" is the worker's `selftest` mode: it runs inside the same
//! sandbox as a real conversion, with the same limits and the same
//! Landlock and seccomp confinement, and reports whether each forbidden
//! operation worked. Some actions run through a child program (`cat`,
//! `touch`, `python3`) to show that confinement survives `exec`.
//!
//! When run as root (as in some CI containers): root bypasses file
//! permission checks, but none of these results rely on permissions.
//! Bubblewrap hides the paths entirely and drops every capability inside
//! its user namespace; Landlock and seccomp apply to root as to anyone.

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::worker;
use convertino_core::{ConvertError, Engine, SandboxKind};

/// An engine per host backend that works here.
fn engines() -> Vec<(SandboxKind, Engine)> {
    let mut v = Vec::new();
    for kind in [SandboxKind::Bubblewrap, SandboxKind::Landlock] {
        let e = Engine::with_backend(worker(), kind);
        if e.sandbox_ready() {
            v.push((kind, e));
        } else {
            eprintln!("SKIPPED: the {kind:?} backend doesn't work here");
        }
    }
    assert!(!v.is_empty(), "no sandbox backend works here");
    v
}

fn args(v: &[&dyn AsRef<std::ffi::OsStr>]) -> Vec<OsString> {
    v.iter().map(|a| a.as_ref().to_owned()).collect()
}

/// The stub reported that the operation was refused (not a crash).
const BLOCKED: Result<bool, ConvertError> = Ok(false);
/// The stub reported that the operation worked.
const WORKED: Result<bool, ConvertError> = Ok(true);

#[test]
fn stub_cannot_open_network_sockets() {
    for (kind, e) in engines() {
        assert_eq!(e.selftest(&args(&[&"net"])), BLOCKED, "{kind:?}");
        let py = Path::new("/usr/bin/python3");
        if py.exists() {
            let inet = "import socket; socket.socket(socket.AF_INET, socket.SOCK_STREAM)";
            let inet6 = "import socket; socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)";
            let unix = "import socket; socket.socketpair()";
            for code in [inet, inet6] {
                assert_eq!(
                    e.selftest(&args(&[&"exec", &py, &"-c", &code])),
                    BLOCKED,
                    "{kind:?}: a child program can't either: {code}"
                );
            }
            assert_eq!(
                e.selftest(&args(&[&"exec", &py, &"-c", &unix])),
                WORKED,
                "{kind:?}: local socket pairs still work"
            );
        } else {
            eprintln!("note: no python3, child-process socket check skipped");
        }
    }
}

#[test]
fn stub_cannot_reach_host_sockets() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("bus");
    let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    for (kind, e) in engines() {
        assert_eq!(e.selftest(&args(&[&"connect", &sock])), BLOCKED, "{kind:?}");
    }
}

#[test]
fn stub_cannot_read_home_or_other_files() {
    let home = std::env::var_os("HOME").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, b"top secret").unwrap();
    for (kind, e) in engines() {
        assert_eq!(
            e.selftest(&args(&[&"read", &home])),
            BLOCKED,
            "{kind:?}: $HOME"
        );
        assert_eq!(e.selftest(&args(&[&"read", &secret])), BLOCKED, "{kind:?}");
        assert_eq!(
            e.selftest(&args(&[&"exec", &"/usr/bin/cat", &secret])),
            BLOCKED,
            "{kind:?}: through a child"
        );
        assert_eq!(
            e.selftest(&args(&[&"read", &"/etc/shadow"])),
            BLOCKED,
            "{kind:?}"
        );
        assert_eq!(
            e.selftest(&args(&[&"read", &"/etc/passwd"])),
            BLOCKED,
            "{kind:?}"
        );
        // The checks themselves work: system files can be read.
        assert_eq!(
            e.selftest(&args(&[&"read", &"/usr/share"])),
            WORKED,
            "{kind:?}"
        );
        assert_eq!(
            e.selftest(&args(&[&"exec", &"/usr/bin/true"])),
            WORKED,
            "{kind:?}"
        );
    }
}

#[test]
fn stub_cannot_write_outside_the_job() {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for (kind, e) in engines() {
        let outside = dir.path().join(format!("escape-{}", kind.id()));
        let in_home = home.join(format!(".convertino-escape-test-{}", kind.id()));
        let via_child = dir.path().join(format!("child-{}", kind.id()));
        assert_eq!(
            e.selftest(&args(&[&"write", &outside])),
            BLOCKED,
            "{kind:?}"
        );
        assert_eq!(
            e.selftest(&args(&[&"write", &in_home])),
            BLOCKED,
            "{kind:?}"
        );
        assert_eq!(
            e.selftest(&args(&[&"write", &"/usr/escape"])),
            BLOCKED,
            "{kind:?}"
        );
        assert_eq!(
            e.selftest(&args(&[&"exec", &"/usr/bin/touch", &via_child])),
            BLOCKED,
            "{kind:?}: through a child"
        );
        let leaked = [&outside, &in_home, &via_child].map(|p| p.exists());
        let _ = std::fs::remove_file(&in_home);
        assert_eq!(leaked, [false; 3], "{kind:?}: nothing was written");
        // Writing inside the job (its scratch folder is the working
        // directory) works.
        assert_eq!(
            e.selftest(&args(&[&"write", &"inside.txt"])),
            WORKED,
            "{kind:?}"
        );
    }
}

#[test]
fn stub_using_3_gb_is_stopped_for_memory() {
    for (kind, e) in engines() {
        let started = std::time::Instant::now();
        let r = e.selftest(&args(&[&"alloc", &(3u64 << 30).to_string()]));
        assert_eq!(r, Err(ConvertError::OutOfMemory), "{kind:?}");
        assert_eq!(r.unwrap_err().title(), "Not enough memory");
        assert!(started.elapsed().as_secs() < 30, "{kind:?}");
    }
}

#[test]
fn every_backend_converts_a_hostile_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let input = common::sample_png(dir.path(), "-rf ;rm x.png");
    for (kind, e) in engines() {
        let out = tempfile::tempdir().unwrap();
        let o = e
            .convert(
                &convertino_core::Request {
                    input: input.clone(),
                    to: convertino_core::Format::Jpeg,
                    folder: Some(out.path().to_owned()),
                    replace: false,
                    options: Default::default(),
                },
                &mut |_| {},
                &convertino_core::CancelToken::new(),
            )
            .unwrap();
        assert_eq!(o.output.file_name().unwrap(), "rf ;rm x.jpg", "{kind:?}");
    }
}
