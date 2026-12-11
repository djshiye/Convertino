//! Code that runs inside the sandbox, in the `convertino-worker` process.
//!
//! Each backend writes its result to `<out_dir>/result.<ext>` (or a folder
//! `<out_dir>/result/` for multi-file results) and reports progress through
//! a [`Reporter`].

pub mod cli;
mod document;
mod image;
mod media;
mod pdf;
pub mod probe;
pub mod selftest;
mod table;
pub mod thumbnail;
pub mod watchdog;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::format::Format;
use crate::plan::{Recipe, recipe};
use crate::protocol::{Message, RESULT_NAME, WorkerError};
use crate::tools::{TOOL_DIRS, Tool, find_in};

/// One conversion, as passed on the worker command line.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// Source format, as detected by the app.
    pub from: Format,
    /// Requested format.
    pub to: Format,
    /// The input file inside the sandbox.
    pub input: PathBuf,
    /// The empty output folder inside the sandbox.
    pub out_dir: PathBuf,
    /// Human title for the result (the cleaned source file name), used where
    /// formats carry a title or name inner files.
    pub title: String,
}

impl Job {
    /// Path of a single-file result.
    pub fn result_file(&self) -> PathBuf {
        self.out_dir
            .join(format!("{RESULT_NAME}.{}", self.to.extension()))
    }

    /// Path of a multi-file result folder.
    pub fn result_dir(&self) -> PathBuf {
        self.out_dir.join(RESULT_NAME)
    }
}

/// Receives progress and status messages.
pub trait Reporter {
    /// Sends one message.
    fn send(&mut self, m: Message);

    /// Reports a progress fraction.
    fn progress(&mut self, p: f32) {
        self.send(Message::Progress(p));
    }
}

/// Result type for worker steps.
pub type WResult<T = ()> = Result<T, WorkerError>;

/// Runs `job`, writing the result into its output folder.
pub fn run(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let r = recipe(job.from, job.to).ok_or(WorkerError::Unsupported)?;
    rep.progress(0.0);
    if matches!(
        job.from,
        Format::Docx | Format::Odt | Format::Xlsx | Format::Ods
    ) {
        zip_guard(&job.input)?;
    }
    match r {
        Recipe::Image => image::convert(job, rep),
        Recipe::ImageToPdf => image::to_pdf(job, rep),
        Recipe::PdfToImage => pdf::to_images(job, rep),
        Recipe::PdfToDocx => pdf::to_docx(job, rep),
        Recipe::Media => media::convert(job, rep),
        Recipe::Pandoc => document::pandoc(job),
        Recipe::PandocThenOffice => document::pandoc_then_office(job),
        Recipe::Office => document::office(job),
        Recipe::Table => table::convert(job),
        Recipe::TableThenOffice => table::then_office(job),
    }
}

/// Finds a tool inside the sandbox.
pub(crate) fn tool(t: Tool) -> WResult<PathBuf> {
    find_in(t, TOOL_DIRS).ok_or(WorkerError::Missing(t))
}

/// Runs a helper program with separate arguments (never through a shell),
/// with its output hidden unless `CONVERTINO_DEBUG` is set. Fails unless it
/// exits successfully.
pub(crate) fn run_tool<I, S>(t: Tool, args: I) -> WResult
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let status = command(t)?
        .args(args)
        .status()
        .map_err(|_| WorkerError::Missing(t))?;
    if status.success() {
        Ok(())
    } else {
        Err(WorkerError::Failed)
    }
}

/// A [`Command`] for `t` with quiet, input-less standard streams. With
/// `CONVERTINO_DEBUG` set, its output goes to standard error, never to
/// standard output, which carries the worker's messages.
pub(crate) fn command(t: Tool) -> WResult<Command> {
    let mut c = Command::new(tool(t)?);
    c.stdin(Stdio::null())
        .stdout(debug_stream())
        .stderr(debug_stream());
    Ok(c)
}

fn debug_stream() -> Stdio {
    use std::os::fd::AsFd;
    if std::env::var_os("CONVERTINO_DEBUG").is_none() {
        return Stdio::null();
    }
    std::io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map_or_else(|_| Stdio::null(), Stdio::from)
}

/// Checks that `path` is a non-empty regular file.
pub(crate) fn ensure_output(path: &Path) -> WResult {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() > 0 => Ok(()),
        _ => Err(WorkerError::Failed),
    }
}

/// Moves `src` to `dest` (both inside the sandbox; may cross `/tmp` and `/out`).
pub(crate) fn move_file(src: &Path, dest: &Path) -> WResult {
    ensure_output(src)?;
    if std::fs::rename(src, dest).is_err() {
        std::fs::copy(src, dest).map_err(|_| WorkerError::Failed)?;
        let _ = std::fs::remove_file(src);
    }
    Ok(())
}

/// A fresh scratch folder under `/tmp` (or the system temp folder in tests).
/// The folder is removed when the returned guard is dropped.
pub(crate) fn scratch(name: &str) -> WResult<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(name)
        .tempdir()
        .map_err(|_| WorkerError::Failed)
}

/// Most bytes the parts of an office file may unpack to (design spec 11).
const MAX_UNPACKED: u64 = 1 << 30;
/// Most parts an office file may hold.
const MAX_PARTS: u64 = 100_000;

/// Refuses office files (ZIP archives) whose parts would unpack to more
/// than [`MAX_UNPACKED`], before any converter opens them. Reads only the
/// archive's central directory. The engine's memory watchdog catches
/// archives that lie about their sizes.
pub(crate) fn zip_guard(path: &Path) -> WResult {
    let data = std::fs::read(path).map_err(|_| WorkerError::Failed)?;
    check_zip(&data)
}

fn u16_at(d: &[u8], i: usize) -> Option<u64> {
    Some(u64::from(u16::from_le_bytes([*d.get(i)?, *d.get(i + 1)?])))
}

fn u32_at(d: &[u8], i: usize) -> Option<u64> {
    let b = d.get(i..i + 4)?;
    Some(u64::from(u32::from_le_bytes([
        *b.first()?,
        *b.get(1)?,
        *b.get(2)?,
        *b.get(3)?,
    ])))
}

pub(crate) fn check_zip(d: &[u8]) -> WResult {
    // End of central directory: signature, then the directory's size and offset.
    let search_from = d.len().saturating_sub(22 + 65_535);
    let eocd = (search_from..d.len().saturating_sub(21))
        .rev()
        .find(|&i| d.get(i..i + 4) == Some(b"PK\x05\x06"))
        .ok_or(WorkerError::Damaged)?;
    let count = u16_at(d, eocd + 10).ok_or(WorkerError::Damaged)?;
    let mut pos = usize::try_from(u32_at(d, eocd + 16).ok_or(WorkerError::Damaged)?)
        .map_err(|_| WorkerError::Damaged)?;
    if count == 0xFFFF || pos == 0xFFFF_FFFF {
        // ZIP64 archives are never needed for real office documents.
        return Err(WorkerError::TooLarge);
    }
    if count > MAX_PARTS {
        return Err(WorkerError::TooLarge);
    }
    let mut total: u64 = 0;
    for _ in 0..count {
        if d.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err(WorkerError::Damaged);
        }
        let size = u32_at(d, pos + 24).ok_or(WorkerError::Damaged)?;
        if size == 0xFFFF_FFFF {
            return Err(WorkerError::TooLarge);
        }
        total = total.saturating_add(size);
        if total > MAX_UNPACKED {
            return Err(WorkerError::TooLarge);
        }
        let name = u16_at(d, pos + 28).ok_or(WorkerError::Damaged)?;
        let extra = u16_at(d, pos + 30).ok_or(WorkerError::Damaged)?;
        let comment = u16_at(d, pos + 32).ok_or(WorkerError::Damaged)?;
        pos += 46 + usize::try_from(name + extra + comment).map_err(|_| WorkerError::Damaged)?;
    }
    Ok(())
}

/// Makes a file name safe for use inside the result folder.
pub(crate) fn safe_name(s: &str) -> String {
    let flat = s.replace(['/', '\\'], " ");
    let cleaned = crate::naming::clean_stem(Path::new(&format!("{flat}.x")));
    cleaned.replace(['<', '>', ':', '"', '|', '?', '*'], "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a stored ZIP whose central directory claims `sizes`.
    fn fake_zip(sizes: &[u32]) -> Vec<u8> {
        let mut cd = Vec::new();
        for (i, s) in sizes.iter().enumerate() {
            let name = format!("p{i}");
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&[0; 20]);
            cd.extend_from_slice(&s.to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&[0; 16]);
            cd.extend_from_slice(name.as_bytes());
        }
        let mut z = b"PK\x03\x04junk".to_vec();
        let offset = z.len() as u32;
        let cd_len = cd.len() as u32;
        z.extend_from_slice(&cd);
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&[0; 4]);
        z.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
        z.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
        z.extend_from_slice(&cd_len.to_le_bytes());
        z.extend_from_slice(&offset.to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        z
    }

    #[test]
    fn zip_guard_accepts_normal_and_refuses_bombs() {
        assert_eq!(check_zip(&fake_zip(&[1000, 2000])), Ok(()));
        assert_eq!(
            check_zip(&fake_zip(&[600 << 20, 600 << 20])),
            Err(WorkerError::TooLarge)
        );
        assert_eq!(
            check_zip(&fake_zip(&[u32::MAX])),
            Err(WorkerError::TooLarge)
        );
        assert_eq!(check_zip(b"not a zip"), Err(WorkerError::Damaged));
        let mut cut = fake_zip(&[10, 20]);
        cut.drain(10..20);
        assert!(check_zip(&cut).is_err());
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("Q1: \"Sales\"/Totals"), "Q1_ _Sales_ Totals");
        assert_eq!(safe_name(".."), "Converted");
    }
}

#[cfg(test)]
#[path = "inproc_tests.rs"]
mod inproc_tests;
