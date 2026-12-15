//! Documents through the Rust document model.

use std::path::Path;

use super::{Job, WResult, doc, ensure_output, safe_name};
use crate::format::Format;
use crate::protocol::WorkerError;

/// Document conversions: read into the model, write in the new format.
pub fn convert(job: &Job) -> WResult {
    let data = std::fs::read(&job.input).map_err(|_| WorkerError::Failed)?;
    let doc = doc::read(job.from, &data, &job.title)?;
    publish(&doc, job)
}

/// Writes a document read from any source in the job's target format.
pub(crate) fn publish(doc: &doc::Document, job: &Job) -> WResult {
    if job.to == Format::Markdown {
        return write_markdown(doc, job);
    }
    write_document(doc, job.to, &job.result_file())
}

/// Markdown: one file, or, when the document has pictures, a folder with
/// `<name>.md` and the pictures in `<name> media` (the links say so).
fn write_markdown(doc: &doc::Document, job: &Job) -> WResult {
    let stem = safe_name(&job.title);
    let (text, files) = doc::write_markdown(doc, &stem);
    if files.is_empty() {
        let out = job.result_file();
        std::fs::write(&out, text).map_err(|_| WorkerError::Failed)?;
        return ensure_output(&out);
    }
    let dir = job.result_dir();
    let media = dir.join(doc::markdown_media_dir(&stem));
    std::fs::create_dir_all(&media).map_err(|_| WorkerError::Failed)?;
    for f in &files {
        std::fs::write(media.join(&f.name), f.data.as_slice()).map_err(|_| WorkerError::Failed)?;
    }
    let md = dir.join(format!("{stem}.md"));
    std::fs::write(&md, text).map_err(|_| WorkerError::Failed)?;
    ensure_output(&md)
}

/// Writes `doc` as format `to` into `out`.
pub(crate) fn write_document(doc: &doc::Document, to: Format, out: &Path) -> WResult {
    let bytes = doc::write(to, doc)?;
    std::fs::write(out, bytes).map_err(|_| WorkerError::Failed)?;
    ensure_output(out)
}
