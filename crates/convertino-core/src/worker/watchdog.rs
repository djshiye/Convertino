//! Memory and time limits enforced by the worker on its whole process
//! group, from inside the sandbox (design spec 11). The engine watches too
//! where it can see the processes, but inside a Flatpak sub-sandbox it
//! can't, so the worker must police itself.

use std::io::Write;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};

use crate::procfs::{descendants, tree_rss};
use crate::protocol::{Message, WorkerError};

/// How often memory is measured.
const TICK: Duration = Duration::from_millis(200);

/// What the watchdog decided on one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Within limits.
    Fine,
    /// Over the memory limit.
    OutOfMemory,
    /// Over the time limit.
    TimedOut,
}

/// Checks one set of readings against the limits.
pub fn judge(rss: u64, elapsed: Duration, memory: Option<u64>, time: Option<Duration>) -> Verdict {
    if time.is_some_and(|t| elapsed > t) {
        Verdict::TimedOut
    } else if memory.is_some_and(|m| rss > m) {
        Verdict::OutOfMemory
    } else {
        Verdict::Fine
    }
}

/// Starts the watchdog thread. When a limit is hit it reports the error on
/// standard output and kills the whole job, the worker included.
pub fn start(memory: Option<u64>, time: Option<Duration>) {
    if memory.is_none() && time.is_none() {
        return;
    }
    let started = Instant::now();
    let me = std::process::id();
    let _ = std::thread::Builder::new()
        .name("watchdog".into())
        .spawn(move || {
            loop {
                std::thread::sleep(TICK);
                let rss = if memory.is_some() { tree_rss(me) } else { 0 };
                let error = match judge(rss, started.elapsed(), memory, time) {
                    Verdict::Fine => continue,
                    Verdict::OutOfMemory => WorkerError::OutOfMemory,
                    Verdict::TimedOut => WorkerError::TimedOut,
                };
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{}", Message::Error(error).encode());
                let _ = out.flush();
                kill_job(me);
            }
        });
}

/// Kills every process of the job, then the worker itself.
fn kill_job(me: u32) -> ! {
    let pgrp = rustix::process::getpgrp();
    if pgrp == rustix::process::getpid() {
        let _ = rustix::process::kill_process_group(pgrp, Signal::KILL);
    }
    for pid in descendants(me).into_iter().filter(|p| *p != me) {
        if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
            let _ = rustix::process::kill_process(pid, Signal::KILL);
        }
    }
    std::process::exit(137)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judges_limits() {
        let s = Duration::from_secs;
        assert_eq!(judge(10, s(1), Some(20), Some(s(5))), Verdict::Fine);
        assert_eq!(judge(30, s(1), Some(20), Some(s(5))), Verdict::OutOfMemory);
        assert_eq!(judge(30, s(6), Some(20), Some(s(5))), Verdict::TimedOut);
        assert_eq!(judge(u64::MAX, s(99), None, None), Verdict::Fine);
    }
}
