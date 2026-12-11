//! Confinement checks, used by the test suite as a stand-in "backend" that
//! tries to break out (design spec 14, item 14). Each action reports
//! success if the operation worked and failure if it was blocked; the tests
//! expect the forbidden ones to fail and the allowed ones to work.
//!
//! - `confined`: succeeds once confinement is in place (used to probe the
//!   Landlock backend).
//! - `read <path>`: reads a file, or lists a folder.
//! - `write <path>`: creates a new file.
//! - `net`: opens IPv4 and IPv6 sockets (succeeds if any opens).
//! - `connect <path>`: connects to a UNIX socket.
//! - `alloc <bytes>`: allocates and touches memory, then waits.
//! - `exec <program> [args…]`: runs a program, to show that children are
//!   confined too.
//!
//! Nothing here can do more than any converter in the same sandbox could.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use super::WResult;
use crate::protocol::WorkerError;

fn check(ok: bool) -> WResult {
    if ok { Ok(()) } else { Err(WorkerError::Failed) }
}

/// Runs one self-test action.
pub fn run(args: &[OsString]) -> WResult {
    let text = |i: usize| args.get(i).and_then(|a| a.to_str());
    match (text(0), args.get(1)) {
        (Some("confined"), None) => Ok(()),
        (Some("read"), Some(p)) => check(read(Path::new(p))),
        (Some("write"), Some(p)) => check(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(p)
                .and_then(|mut f| f.write_all(b"escaped"))
                .is_ok(),
        ),
        (Some("net"), None) => check(net()),
        (Some("connect"), Some(p)) => check(std::os::unix::net::UnixStream::connect(p).is_ok()),
        (Some("alloc"), Some(_)) => {
            let bytes: usize = text(1)
                .and_then(|s| s.parse().ok())
                .ok_or(WorkerError::Unsupported)?;
            alloc(bytes);
            Ok(())
        }
        (Some("exec"), Some(prog)) => check(
            Command::new(prog)
                .args(args.get(2..).unwrap_or_default())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success()),
        ),
        _ => Err(WorkerError::Unsupported),
    }
}

fn read(p: &Path) -> bool {
    if p.is_dir() {
        return std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some());
    }
    let mut buf = [0u8; 16];
    std::fs::File::open(p)
        .and_then(|mut f| f.read(&mut buf))
        .is_ok()
}

fn net() -> bool {
    use std::net::{TcpListener, UdpSocket};
    TcpListener::bind("127.0.0.1:0").is_ok()
        || TcpListener::bind("[::1]:0").is_ok()
        || UdpSocket::bind("0.0.0.0:0").is_ok()
        || UdpSocket::bind("[::]:0").is_ok()
}

/// Touches `bytes` of memory one page at a time, then waits long enough
/// for a watchdog to notice.
fn alloc(bytes: usize) {
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let chunk = 64 << 20;
    let mut done = 0;
    while done < bytes {
        let mut v = vec![0u8; chunk];
        for i in (0..chunk).step_by(4096) {
            if let Some(b) = v.get_mut(i) {
                *b = 1;
            }
        }
        chunks.push(v);
        done += chunk;
    }
    std::thread::sleep(std::time::Duration::from_secs(5));
    drop(chunks);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn unconfined_actions_work() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        assert_eq!(run(&os(&["confined"])), Ok(()));
        assert_eq!(run(&[OsString::from("write"), f.clone().into()]), Ok(()));
        assert_eq!(
            run(&[OsString::from("write"), f.clone().into()]),
            Err(WorkerError::Failed),
            "never overwrites"
        );
        assert_eq!(run(&[OsString::from("read"), f.into()]), Ok(()));
        assert_eq!(run(&[OsString::from("read"), d.path().into()]), Ok(()));
        assert_eq!(
            run(&os(&["read", "/nonexistent"])),
            Err(WorkerError::Failed)
        );
        assert_eq!(run(&os(&["net"])), Ok(()));
        assert_eq!(
            run(&os(&["connect", "/nonexistent"])),
            Err(WorkerError::Failed)
        );
        assert_eq!(run(&os(&["exec", "/usr/bin/true"])), Ok(()));
        assert_eq!(
            run(&os(&["exec", "/usr/bin/false"])),
            Err(WorkerError::Failed)
        );
        assert_eq!(run(&os(&["alloc", "x"])), Err(WorkerError::Unsupported));
        assert_eq!(run(&os(&["bogus"])), Err(WorkerError::Unsupported));
    }
}
