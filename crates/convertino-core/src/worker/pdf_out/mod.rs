//! Convertino's own PDF writer: text is shaped with the system fonts, laid
//! out on A4 pages and written as a PDF with subsetted, searchable fonts.
//!
//! No document text is ever written into the file as syntax: glyphs are
//! written as numbers and links as escaped strings, so nothing a document
//! says can alter the PDF's structure.

mod align;
mod emit;
mod fonts;
mod image;
mod info;
mod layout;
mod page;
mod table;
mod text;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_bidi;
#[cfg(test)]
mod tests_span;
#[cfg(test)]
mod tests_text;
#[cfg(test)]
pub(crate) use tests::assert_text_extracts;

use std::collections::BTreeSet;

use fonts::{FONT_DIRS, FontSet};
use layout::{Ctx, Layouter, Stop};
use text::Shaper;

use super::doc::{Block, Document, Inline};
use crate::protocol::WorkerError;

/// Lays out `doc` with the system fonts and returns the PDF bytes.
pub fn render(doc: &Document) -> Result<Vec<u8>, WorkerError> {
    render_with(doc, FONT_DIRS)
}

fn chars_inline(items: &[Inline], out: &mut BTreeSet<char>) {
    for i in items {
        match i {
            Inline::Text(t) | Inline::Code(t) => out.extend(t.chars()),
            Inline::Strong(c) | Inline::Emph(c) | Inline::Strike(c) => chars_inline(c, out),
            Inline::Link { text, .. } => chars_inline(text, out),
            Inline::Note(b) => chars_blocks(b, out),
            Inline::LineBreak => {}
        }
    }
}

fn chars_blocks(blocks: &[Block], out: &mut BTreeSet<char>) {
    for b in blocks {
        match b {
            Block::Heading(_, i) | Block::Paragraph(i) => chars_inline(i, out),
            Block::CodeBlock(t) => out.extend(t.chars()),
            Block::Image(p) => out.extend(p.alt.chars()),
            Block::List { items, .. } => items.iter().for_each(|i| chars_blocks(i, out)),
            Block::Quote(c) => chars_blocks(c, out),
            Block::Table { header, rows, .. } => {
                for cell in header.iter().chain(rows.iter().flatten()) {
                    chars_inline(cell, out);
                }
            }
            Block::Rule | Block::PageBreak => {}
        }
    }
}

/// [`render`] with the font folders given.
pub fn render_with(doc: &Document, dirs: &[&str]) -> Result<Vec<u8>, WorkerError> {
    let mut chars: BTreeSet<char> = "0123456789 /.\u{2022}\u{25e6}\u{25aa}[]Notes"
        .chars()
        .collect();
    chars_blocks(&doc.blocks, &mut chars);
    let set = FontSet::find(dirs, &chars).ok_or(WorkerError::NoFonts)?;
    let mut shaper = Shaper::new(&set).ok_or(WorkerError::Failed)?;
    let mut lay = Layouter::new(&mut shaper);
    let ctx = Ctx {
        x: page::MARGIN,
        w: Layouter::full_width(false),
    };
    lay.blocks(&doc.blocks, ctx, 0);
    // Footnotes become a numbered list of notes after the text.
    if let Some(notes) = lay.notes.take().filter(|n| !n.is_empty()) {
        let title = vec![Inline::Text("Notes".to_owned())];
        let list = Block::List {
            ordered: true,
            start: 1,
            items: notes,
        };
        lay.blocks(&[Block::Heading(2, title), list], ctx, 0);
    }
    if lay.stop == Some(Stop::TooManyPages) {
        return Err(WorkerError::TooLarge);
    }
    let links = std::mem::take(&mut lay.links);
    let images = std::mem::take(&mut lay.images);
    let pages = lay.finish();
    emit::write(&pages, &links, &set, &doc.title, &images.list)
}
