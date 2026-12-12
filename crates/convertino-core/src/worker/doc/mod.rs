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

pub(crate) use model::{Block, Document, Inline, Inlines, safe_url, xml_escape};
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

/// Text from `pdftotext` as paragraphs: blank lines and page breaks end a
/// paragraph, other line ends become spaces, and words split by a hyphen at
/// a line end are joined.
pub fn from_pdf_text(text: &str, title: &str) -> Document {
    let mut blocks = Vec::new();
    for chunk in text.split(['\u{c}']).flat_map(|p| p.split("\n\n")) {
        let mut para = String::new();
        for line in chunk.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if para.ends_with('-') && line.chars().next().is_some_and(char::is_lowercase) {
                para.pop();
            } else if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(line);
        }
        let para: String = para.chars().filter(|c| !c.is_control()).collect();
        if !para.trim().is_empty() {
            blocks.push(Block::Paragraph(vec![Inline::Text(para)]));
        }
    }
    Document {
        title: title.to_owned(),
        blocks,
    }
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
        vec![Block::Table { header, rows }]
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
