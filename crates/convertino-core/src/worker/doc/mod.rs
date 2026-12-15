//! A small document model with readers and writers, so documents convert
//! without any outside program: Markdown, HTML, DOCX, ODT, EPUB and plain
//! text go in; Markdown, HTML, DOCX, ODT, PDF and plain text come out.
//!
//! Readers are forgiving and bounded: nesting is capped (see
//! [`model::MAX_DEPTH`]), ZIP parts are capped, nothing is fetched and
//! nothing outside the input is read.

mod builder;
mod docx_parts;
mod docx_read;
mod docx_run;
mod docx_write;
mod epub_read;
mod html_read;
mod html_write;
mod md_read;
mod md_write;
mod merge;
mod model;
mod odt_read;
mod odt_write;
mod pdf_write;
mod picture;
mod pkg;
mod spans;
mod txt_read;
mod txt_write;
mod xml;

pub(crate) use model::{
    Align, Block, Document, Inline, Inlines, Picture, PictureKind, Span, inline_text, safe_url,
    xml_escape,
};
pub(crate) use picture::{MAX_PIXELS, fit_size, jpeg_info};
pub(crate) use pkg::Pkg;
pub(crate) use spans::{Slot, SpanMap};
pub(crate) use xml::{Elem as XmlElem, Ev as XmlEv, parse as parse_xml, part as xml_part};

use crate::format::Format;
use crate::protocol::WorkerError;
use crate::worker::table::decode_text;

/// The plain text of blocks (tests only).
#[cfg(test)]
pub(crate) use model::blocks_text as blocks_text_for_tests;

/// Reads a file's bytes as a document of format `from`.
pub fn read(from: Format, data: &[u8], title: &str) -> Result<Document, WorkerError> {
    Ok(match from {
        Format::Docx => docx_read::read(data, title)?,
        Format::Odt => odt_read::read(data, title)?,
        Format::Epub => epub_read::read(data, title)?,
        Format::Markdown => md_read::read(&decode_text(data), title),
        Format::Html => html_read::read(&decode_text(data), title)?,
        Format::Txt => txt_read::read(&decode_text(data), title),
        _ => return Err(WorkerError::Unsupported),
    })
}

/// A table of cell texts as a document with one table in it.
#[cfg(test)]
pub fn table_document(title: &str, rows: Vec<Vec<String>>) -> Document {
    table_document_spans(title, rows, Vec::new())
}

/// [`table_document`] with merged cells (row 0 is the first row).
pub fn table_document_spans(title: &str, rows: Vec<Vec<String>>, spans: Vec<Span>) -> Document {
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
            spans,
        }]
    };
    Document {
        title: title.to_owned(),
        blocks,
    }
}

/// Writes a document as Markdown with its pictures in a folder: the text,
/// and the picture files to put in the `<stem> media` folder beside it.
pub fn write_markdown(doc: &Document, stem: &str) -> (String, Vec<md_write::MediaFile>) {
    md_write::write_with_media(doc, Some(stem))
}

/// The name of the folder holding a Markdown file's pictures.
pub fn markdown_media_dir(stem: &str) -> String {
    md_write::media_dir(stem)
}

/// Writes a document as format `to`.
pub fn write(to: Format, doc: &Document) -> Result<Vec<u8>, WorkerError> {
    match to {
        Format::Docx => docx_write::write(doc),
        Format::Odt => odt_write::write(doc),
        Format::Pdf => pdf_write::write(doc),
        Format::Markdown => Ok(md_write::write(doc).into_bytes()),
        Format::Html => Ok(html_write::write(doc).into_bytes()),
        Format::Txt => Ok(txt_write::write(doc).into_bytes()),
        _ => Err(WorkerError::Unsupported),
    }
}

/// Base64 for tests in other modules.
#[cfg(test)]
pub(crate) fn base64_for_tests(data: &[u8]) -> String {
    picture::base64_encode(data)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_breaks;
#[cfg(test)]
mod tests_fidelity;
#[cfg(test)]
mod tests_notes;
#[cfg(test)]
mod tests_span;
