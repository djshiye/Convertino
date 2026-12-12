//! The document model as a PDF, laid out by Convertino's own writer.

use super::model::Document;
use crate::protocol::WorkerError;
use crate::worker::pdf_out;

/// Lays out `doc` and returns the PDF bytes.
pub fn write(doc: &Document) -> Result<Vec<u8>, WorkerError> {
    pdf_out::render(doc)
}
