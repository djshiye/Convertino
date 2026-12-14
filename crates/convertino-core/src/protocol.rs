//! The tiny line protocol between the app and the sandboxed worker.
//!
//! The worker writes one message per line on standard output:
//! `progress <0.0-1.0>`, `error <code>` or `done`. Nothing else is trusted.

use crate::error::ConvertError;
use crate::format::Format;
use crate::tools::Tool;

/// Name of the result entry the worker creates in its output folder. It is a
/// file `result.<ext>` or, for multi-file results, a folder `result`.
pub const RESULT_NAME: &str = "result";

/// A message from the worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Fraction done, from 0.0 to 1.0.
    Progress(f32),
    /// The conversion failed.
    Error(WorkerError),
    /// The result is complete.
    Done,
}

/// Failure reasons the worker can report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerError {
    /// The input could not be decoded.
    Damaged,
    /// The input exceeds a safety limit.
    TooLarge,
    /// A helper program is missing inside the sandbox.
    Missing(Tool),
    /// The worker does not know this pair.
    Unsupported,
    /// A helper program failed or produced nothing.
    Failed,
    /// Sound was asked for but the input has none.
    NoAudio,
    /// Text was asked for but the PDF has no text layer.
    NoText,
    /// The PDF needs a password to open.
    Protected,
    /// No fonts were found to lay out a document.
    NoFonts,
    /// The job used more memory than allowed and was stopped.
    OutOfMemory,
    /// The job ran out of time and was stopped.
    TimedOut,
    /// The worker could not confine itself, so it did nothing.
    Sandbox,
}

impl WorkerError {
    /// The code sent on the wire.
    pub fn code(self) -> String {
        match self {
            WorkerError::Damaged => "damaged".into(),
            WorkerError::TooLarge => "too-large".into(),
            WorkerError::Missing(t) => format!("missing:{}", tool_id(t)),
            WorkerError::Unsupported => "unsupported".into(),
            WorkerError::Failed => "failed".into(),
            WorkerError::NoAudio => "no-audio".into(),
            WorkerError::NoText => "no-text".into(),
            WorkerError::Protected => "protected".into(),
            WorkerError::NoFonts => "no-fonts".into(),
            WorkerError::OutOfMemory => "out-of-memory".into(),
            WorkerError::TimedOut => "timed-out".into(),
            WorkerError::Sandbox => "sandbox".into(),
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "damaged" => WorkerError::Damaged,
            "too-large" => WorkerError::TooLarge,
            "unsupported" => WorkerError::Unsupported,
            "failed" => WorkerError::Failed,
            "no-audio" => WorkerError::NoAudio,
            "no-text" => WorkerError::NoText,
            "protected" => WorkerError::Protected,
            "no-fonts" => WorkerError::NoFonts,
            "out-of-memory" => WorkerError::OutOfMemory,
            "timed-out" => WorkerError::TimedOut,
            "sandbox" => WorkerError::Sandbox,
            other => {
                let id = other.strip_prefix("missing:")?;
                WorkerError::Missing(Tool::ALL.iter().copied().find(|t| tool_id(*t) == id)?)
            }
        })
    }

    /// The user-facing error for this failure when converting `from` to `to`.
    pub fn into_convert_error(self, from: Format, to: Format) -> ConvertError {
        match self {
            WorkerError::Damaged => ConvertError::Damaged(from),
            WorkerError::TooLarge => ConvertError::TooLarge,
            WorkerError::Missing(t) => ConvertError::MissingTool(t),
            WorkerError::Unsupported => ConvertError::Unsupported { from, to },
            WorkerError::Failed => ConvertError::Failed,
            WorkerError::NoAudio => ConvertError::NoAudio,
            WorkerError::NoText => ConvertError::NoText,
            WorkerError::Protected => ConvertError::Protected,
            WorkerError::NoFonts => ConvertError::NoFonts,
            WorkerError::OutOfMemory => ConvertError::OutOfMemory,
            WorkerError::TimedOut => ConvertError::TimedOut,
            WorkerError::Sandbox => ConvertError::SandboxUnavailable,
        }
    }
}

fn tool_id(t: Tool) -> &'static str {
    t.executables().first().copied().unwrap_or("tool")
}

impl Message {
    /// Encodes the message as one line, without the newline.
    pub fn encode(&self) -> String {
        match self {
            Message::Progress(p) => format!("progress {:.4}", p.clamp(0.0, 1.0)),
            Message::Error(e) => format!("error {}", e.code()),
            Message::Done => "done".into(),
        }
    }

    /// Parses one line. Unknown or malformed lines give `None`.
    pub fn parse(line: &str) -> Option<Message> {
        let line = line.trim_end();
        if line == "done" {
            return Some(Message::Done);
        }
        let (kind, arg) = line.split_once(' ')?;
        match kind {
            "progress" => {
                let p: f32 = arg.parse().ok()?;
                p.is_finite().then(|| Message::Progress(p.clamp(0.0, 1.0)))
            }
            "error" => WorkerError::from_code(arg).map(Message::Error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let msgs = [
            Message::Progress(0.5),
            Message::Done,
            Message::Error(WorkerError::Damaged),
            Message::Error(WorkerError::TooLarge),
            Message::Error(WorkerError::Unsupported),
            Message::Error(WorkerError::Failed),
            Message::Error(WorkerError::NoAudio),
            Message::Error(WorkerError::NoText),
            Message::Error(WorkerError::OutOfMemory),
            Message::Error(WorkerError::TimedOut),
            Message::Error(WorkerError::Sandbox),
            Message::Error(WorkerError::Protected),
            Message::Error(WorkerError::Missing(Tool::HeifConvert)),
        ];
        for m in msgs {
            assert_eq!(Message::parse(&m.encode()), Some(m));
        }
    }

    #[test]
    fn rejects_garbage() {
        for l in [
            "",
            "progress",
            "progress NaN",
            "progress abc",
            "error nope",
            "hello world",
        ] {
            assert_eq!(Message::parse(l), None, "{l}");
        }
        assert_eq!(Message::parse("progress 7"), Some(Message::Progress(1.0)));
    }
}
