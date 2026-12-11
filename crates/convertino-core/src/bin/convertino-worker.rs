//! The sandboxed half of Convertino. It is started by the app inside
//! Bubblewrap and is not meant to be run by hand.
//!
//! Usage: `convertino-worker <from> <to> <input> <out-dir> <title>`

use std::io::Write;
use std::process::ExitCode;

use convertino_core::Format;
use convertino_core::protocol::{Message, WorkerError};
use convertino_core::worker::{Job, Reporter, run};

struct Stdout;

impl Reporter for Stdout {
    fn send(&mut self, m: Message) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", m.encode());
        let _ = out.flush();
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let job = match args.as_slice() {
        [from, to, input, out, title] => match (Format::from_id(from), Format::from_id(to)) {
            (Some(from), Some(to)) => Some(Job {
                from,
                to,
                input: input.into(),
                out_dir: out.into(),
                title: title.clone(),
            }),
            _ => None,
        },
        _ => None,
    };
    let mut rep = Stdout;
    let Some(job) = job else {
        eprintln!(
            "convertino-worker is started by Convertino; it is not meant to be run directly."
        );
        rep.send(Message::Error(WorkerError::Unsupported));
        return ExitCode::from(2);
    };
    match run(&job, &mut rep) {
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
