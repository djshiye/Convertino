//! Running one sandboxed worker from the app side: reading its messages,
//! cancelling, and enforcing time and memory limits on everything it
//! starts (as a second line behind the worker's own watchdog).

use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};

use crate::engine::CancelToken;
use crate::error::ConvertError;
use crate::format::Format;
use crate::procfs::tree_rss;
use crate::protocol::{Message, WorkerError};
use crate::sandbox::WorkerLimits;

/// What the worker writes on standard output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// Protocol lines (`progress`, `error`, `done`).
    Lines,
    /// Raw bytes, at most this many (previews).
    Binary(usize),
}

/// Why a run failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunError {
    /// The worker reported an error.
    Worker(WorkerError),
    /// The person cancelled.
    Cancelled,
    /// The time limit passed.
    TimedOut,
    /// The job used too much memory.
    OutOfMemory,
    /// The sandbox could not start.
    Sandbox,
    /// The worker died without saying why.
    Crashed,
}

impl RunError {
    /// The user-facing error for converting `from` to `to`.
    pub fn into_error(self, from: Format, to: Format) -> ConvertError {
        match self {
            RunError::Worker(e) => e.into_convert_error(from, to),
            RunError::Cancelled => ConvertError::Cancelled,
            RunError::TimedOut => ConvertError::TimedOut,
            RunError::OutOfMemory => ConvertError::OutOfMemory,
            RunError::Sandbox => ConvertError::SandboxUnavailable,
            RunError::Crashed => ConvertError::Failed,
        }
    }
}

enum Event {
    Msg(Message),
    Bytes(Vec<u8>),
}

/// Extra time the app allows past the worker's own limit, so the worker's
/// watchdog normally reports first.
const GRACE: Duration = Duration::from_secs(2);

/// Starts `cmd` in its own process group and waits for it, passing
/// progress to `on_progress`. Returns the raw output in
/// [`Output::Binary`] mode (empty otherwise).
pub fn run(
    mut cmd: Command,
    output: Output,
    lim: WorkerLimits,
    on_progress: &mut dyn FnMut(f32),
    cancel: &CancelToken,
) -> Result<Vec<u8>, RunError> {
    let debug = std::env::var_os("CONVERTINO_DEBUG").is_some();
    cmd.process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        });
    let mut child = cmd.spawn().map_err(|_| RunError::Sandbox)?;
    let Some(stdout) = child.stdout.take() else {
        kill(&mut child, false);
        return Err(RunError::Sandbox);
    };
    let (tx, rx) = mpsc::channel::<Event>();
    let reader = std::thread::spawn(move || match output {
        Output::Lines => {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(m) = Message::parse(&line)
                    && tx.send(Event::Msg(m)).is_err()
                {
                    break;
                }
            }
        }
        Output::Binary(max) => {
            let mut buf = Vec::new();
            let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
            let _ = stdout.take(limit).read_to_end(&mut buf);
            let _ = tx.send(Event::Bytes(buf));
        }
    });
    let started = Instant::now();
    let mut last_memory_check = started;
    let mut done = false;
    let mut failure: Option<WorkerError> = None;
    let mut bytes = Vec::new();
    let mut reaped = false;
    let result = loop {
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Event::Msg(Message::Progress(p))) => on_progress(p),
            Ok(Event::Msg(Message::Done)) => done = true,
            Ok(Event::Msg(Message::Error(e))) => failure = Some(e),
            Ok(Event::Bytes(b)) => bytes = b,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Output closed: the worker is exiting. Wait for it to exit,
                // kill anything it left behind while its process group id is
                // still reserved, and only then collect its status.
                if let Some(pid) = pid_of(&child) {
                    let _ = rustix::process::waitid(
                        rustix::process::WaitId::Pid(pid),
                        rustix::process::WaitIdOptions::EXITED
                            | rustix::process::WaitIdOptions::NOWAIT,
                    );
                    let _ = rustix::process::kill_process_group(pid, Signal::KILL);
                }
                let status = child.wait();
                reaped = true;
                let ok = status.as_ref().is_ok_and(|s| s.success());
                break match (output, failure, done) {
                    (_, Some(WorkerError::OutOfMemory), _) => Err(RunError::OutOfMemory),
                    (_, Some(WorkerError::TimedOut), _) => Err(RunError::TimedOut),
                    (_, Some(WorkerError::Sandbox), _) => Err(RunError::Sandbox),
                    (Output::Lines, Some(e), _) => Err(RunError::Worker(e)),
                    (Output::Lines, None, true) if ok => Ok(()),
                    (Output::Binary(_), None, _) if ok => Ok(()),
                    // bwrap reports setup failures with status 1 and no output.
                    (_, None, false)
                        if status.is_ok_and(|s| s.code() == Some(1))
                            && bytes.is_empty()
                            && started.elapsed() < Duration::from_secs(2) =>
                    {
                        Err(RunError::Sandbox)
                    }
                    _ => Err(RunError::Crashed),
                };
            }
        }
        if cancel.is_cancelled() {
            break Err(RunError::Cancelled);
        }
        if started.elapsed() > lim.time + GRACE {
            break Err(RunError::TimedOut);
        }
        if last_memory_check.elapsed() >= Duration::from_millis(200) {
            last_memory_check = Instant::now();
            if tree_rss(child.id()) > lim.memory {
                break Err(RunError::OutOfMemory);
            }
        }
    };
    // Whatever happened, nothing the job started may outlive it.
    kill(&mut child, reaped);
    let _ = reader.join();
    result.map(|()| bytes)
}

fn pid_of(child: &Child) -> Option<Pid> {
    i32::try_from(child.id()).ok().and_then(Pid::from_raw)
}

/// Kills the job's whole process group, then reaps the child. The group is
/// only signalled while the child is unreaped (alive or a zombie), so its
/// id can't have been reused by an unrelated process.
fn kill(child: &mut Child, reaped: bool) {
    if !reaped && let Some(pid) = pid_of(child) {
        let _ = rustix::process::kill_process_group(pid, Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim(secs: u64) -> WorkerLimits {
        WorkerLimits {
            file_size: 1 << 20,
            memory: 4 << 30,
            time: Duration::from_secs(secs),
        }
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn reads_messages_and_status() {
        let mut seen = Vec::new();
        let r = run(
            sh("echo 'progress 0.5'; echo junk; echo done"),
            Output::Lines,
            lim(10),
            &mut |p| seen.push(p),
            &CancelToken::new(),
        );
        assert_eq!(r, Ok(vec![]));
        assert_eq!(seen, vec![0.5]);
        let r = run(
            sh("echo 'error damaged'; exit 1"),
            Output::Lines,
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::Worker(WorkerError::Damaged)));
        let r = run(
            sh("echo 'error out-of-memory'; exit 1"),
            Output::Lines,
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::OutOfMemory));
        let r = run(
            sh("exit 1"),
            Output::Lines,
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::Sandbox), "bwrap-style setup failure");
        let r = run(
            sh("exit 3"),
            Output::Lines,
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::Crashed));
        let r = run(
            sh("echo done; exit 1"),
            Output::Lines,
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(
            r,
            Err(RunError::Crashed),
            "done without success is not done"
        );
        let r = run(
            Command::new("/nonexistent"),
            Output::Lines,
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::Sandbox));
    }

    #[test]
    fn binary_output_is_capped() {
        let r = run(
            sh("printf 'abcdef'"),
            Output::Binary(4),
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(
            r,
            Ok(b"abcde".to_vec()),
            "one byte over, so the caller can tell"
        );
        let r = run(
            sh("printf 'ab'; exit 2"),
            Output::Binary(4),
            lim(10),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::Crashed));
    }

    #[test]
    fn cancel_and_timeout_kill_the_whole_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survivor");
        // A grandchild that would write a file after the job is gone.
        let script = format!("(sleep 3; touch '{}') & sleep 30", marker.display());
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.cancel();
        });
        let t = Instant::now();
        let r = run(sh(&script), Output::Lines, lim(60), &mut |_| {}, &cancel);
        assert_eq!(r, Err(RunError::Cancelled));
        assert!(t.elapsed() < Duration::from_secs(5));
        let mut l = lim(0);
        l.time = Duration::ZERO;
        let r = run(
            sh("sleep 30"),
            Output::Lines,
            l,
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::TimedOut));
        std::thread::sleep(Duration::from_secs(4));
        assert!(!marker.exists(), "the grandchild was killed with the group");
    }

    #[test]
    fn memory_limit_applies_to_the_tree() {
        let mut l = lim(30);
        l.memory = 1 << 20;
        let r = run(
            sh("sleep 5"),
            Output::Lines,
            l,
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r, Err(RunError::OutOfMemory));
    }

    #[test]
    fn errors_map_to_plain_words() {
        use Format::*;
        assert_eq!(
            RunError::Cancelled.into_error(Png, Jpeg),
            ConvertError::Cancelled
        );
        assert_eq!(
            RunError::TimedOut.into_error(Png, Jpeg),
            ConvertError::TimedOut
        );
        assert_eq!(
            RunError::OutOfMemory.into_error(Png, Jpeg),
            ConvertError::OutOfMemory
        );
        assert_eq!(
            RunError::Sandbox.into_error(Png, Jpeg),
            ConvertError::SandboxUnavailable
        );
        assert_eq!(
            RunError::Crashed.into_error(Png, Jpeg),
            ConvertError::Failed
        );
        assert_eq!(
            RunError::Worker(WorkerError::NoText).into_error(Pdf, Docx),
            ConvertError::NoText
        );
    }
}
