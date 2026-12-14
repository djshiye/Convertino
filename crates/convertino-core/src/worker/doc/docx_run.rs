//! Run state and small helpers for the DOCX reader.

use super::model::Block;
use super::xml::Elem;

/// Run formatting.
#[derive(Default)]
pub(super) struct Run {
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) strike: bool,
    pub(super) mono: bool,
    pub(super) text: String,
    pub(super) pieces: Vec<Piece>,
}

pub(super) enum Piece {
    Text(String),
    Break,
    PageBreak,
    Note(Vec<Block>),
}

impl Run {
    pub(super) fn flush_text(&mut self) {
        if !self.text.is_empty() {
            self.pieces
                .push(Piece::Text(std::mem::take(&mut self.text)));
        }
    }
}

/// Run styles that mean code.
pub(super) fn code_style(style: &str) -> bool {
    let key = style.to_ascii_lowercase().replace([' ', '-', '_'], "");
    matches!(
        key.as_str(),
        "verbatimchar" | "code" | "htmlcode" | "sourcecode" | "htmltypewriter" | "codechar"
    )
}

/// Key of a footnote or endnote element or reference.
pub(super) fn note_key(e: &Elem) -> String {
    let kind = if e.name.starts_with('f') { 'f' } else { 'e' };
    format!("{kind}:{}", e.attr("id").unwrap_or_default())
}

/// Fonts that mean code (by lower-case fragment of the name).
pub(super) const MONO_FONTS: &[&str] = &[
    "courier",
    "consolas",
    "mono",
    "menlo",
    "monaco",
    "source code",
    "lucida console",
];
