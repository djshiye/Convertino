//! A small document model with readers and writers, so documents convert
//! without any outside program: Markdown, HTML, DOCX, ODT and plain text
//! go in; Markdown, HTML, DOCX, ODT and PDF come out.
//!
//! Readers are forgiving and bounded: nesting is capped (see
//! [`model::MAX_DEPTH`]), ZIP parts are capped, nothing is fetched and
//! nothing outside the input is read.

mod builder;
mod docx_read;
mod docx_write;
mod html_read;
mod html_write;
mod md_read;
mod md_write;
mod model;
mod odt_read;
mod odt_write;
mod pdf_write;
mod pkg;
mod txt_read;
mod xml;

#[allow(unused_imports)] // Align and PictureKind: used by readers and writers next.
pub(crate) use model::{
    Align, Block, Document, Inline, Inlines, Picture, PictureKind, inline_text, safe_url,
    xml_escape,
};
pub(crate) use pkg::Pkg;

use crate::format::Format;
use crate::protocol::WorkerError;
use crate::worker::table::decode_text;

/// Reads a file's bytes as a document of format `from`.
pub fn read(from: Format, data: &[u8], title: &str) -> Result<Document, WorkerError> {
    Ok(match from {
        Format::Docx => docx_read::read(data, title)?,
        Format::Odt => odt_read::read(data, title)?,
        Format::Markdown => md_read::read(&decode_text(data), title),
        Format::Html => html_read::read(&decode_text(data), title)?,
        Format::Txt => txt_read::read(&decode_text(data), title),
        _ => return Err(WorkerError::Unsupported),
    })
}

/// A table of cell texts as a document with one table in it.
pub fn table_document(title: &str, rows: Vec<Vec<String>>) -> Document {
    let mut rows: Vec<Vec<Vec<Inline>>> = rows
        .into_iter()
        .map(|r| r.into_iter().map(|c| vec![Inline::Text(c)]).collect())
        .collect();
    let blocks = if rows.is_empty() {
        Vec::new()
    } else {
        let header = rows.remove(0);
        vec![Block::Table {
            header,
            rows,
            align: Vec::new(),
        }]
    };
    Document {
        title: title.to_owned(),
        blocks,
    }
}

/// Writes a document as format `to`.
pub fn write(to: Format, doc: &Document) -> Result<Vec<u8>, WorkerError> {
    match to {
        Format::Docx => docx_write::write(doc),
        Format::Odt => odt_write::write(doc),
        Format::Pdf => pdf_write::write(doc),
        Format::Markdown => Ok(md_write::write(doc).into_bytes()),
        Format::Html => Ok(html_write::write(doc).into_bytes()),
        _ => Err(WorkerError::Unsupported),
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_notes;
