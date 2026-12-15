//! The sandboxed half of Convertino. It is started by the app inside a
//! sandbox and is not meant to be run by hand. See
//! `convertino_core::worker::cli` for its command line.

use std::io::Write;
use std::process::ExitCode;

use convertino_core::protocol::{Message, WorkerError};
use convertino_core::sandbox::confine;
use convertino_core::worker::cli::{Mode, parse};
use convertino_core::worker::{Reporter, probe, run, selftest, thumbnail, watchdog};

struct Stdout;

impl Reporter for Stdout {
    fn send(&mut self, m: Message) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", m.encode());
        let _ = out.flush();
    }
}

fn finish(rep: &mut Stdout, r: Result<(), WorkerError>) -> ExitCode {
    match r {
        Ok(()) => {
            rep.send(Message::Done);
            ExitCode::SUCCESS
        }
        Err(e) => {
            rep.send(Message::Error(e));
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut rep = Stdout;
    let Some(inv) = parse(&args) else {
        eprintln!(
            "convertino-worker is started by Convertino; it is not meant to be run directly."
        );
        rep.send(Message::Error(WorkerError::Unsupported));
        return ExitCode::from(2);
    };
    // Confinement comes first, before any thread starts or any input is read.
    if confine::apply(&inv.confine).is_err() {
        rep.send(Message::Error(WorkerError::Sandbox));
        return ExitCode::from(3);
    }
    watchdog::start(inv.memory, inv.time);
    match inv.mode {
        Mode::Convert(job) => {
            let r = run(&job, &mut rep);
            finish(&mut rep, r)
        }
        Mode::Thumbnail { from, input } => match thumbnail::thumbnail(from, &input) {
            // Raw pixels only: nothing else is written to standard output.
            Ok(bytes) => {
                let mut out = std::io::stdout().lock();
                if out.write_all(&bytes).and_then(|()| out.flush()).is_ok() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(_) => ExitCode::FAILURE,
        },
        Mode::Probe(cap) => {
            let r = probe::probe(cap, &std::env::temp_dir());
            finish(&mut rep, r)
        }
        Mode::ProbeAll => {
            let mut failed = None;
            for cap in convertino_core::capability::Capability::all() {
                let r = probe::probe(cap, &std::env::temp_dir());
                eprintln!("{:<5} {}", if r.is_ok() { "ok" } else { "FAIL" }, cap.id());
                failed = failed.or(r.err());
            }
            finish(&mut rep, failed.map_or(Ok(()), Err))
        }
        Mode::SelfTest(args) => {
            let r = selftest::run(&args);
            finish(&mut rep, r)
        }
    }
}
