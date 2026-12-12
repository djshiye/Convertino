//! Documents through the Rust document model.

use std::path::Path;

use super::{Job, WResult, doc, ensure_output};
use crate::format::Format;
use crate::protocol::WorkerError;

/// Document conversions: read into the model, write in the new format.
pub fn convert(job: &Job) -> WResult {
    let data = std::fs::read(&job.input).map_err(|_| WorkerError::Failed)?;
    let doc = doc::read(job.from, &data, &job.title)?;
    write_document(&doc, job.to, &job.result_file())
}

/// Writes `doc` as format `to` into `out`.
pub(crate) fn write_document(doc: &doc::Document, to: Format, out: &Path) -> WResult {
    let bytes = doc::write(to, doc)?;
    std::fs::write(out, bytes).map_err(|_| WorkerError::Failed)?;
    ensure_output(out)
}
