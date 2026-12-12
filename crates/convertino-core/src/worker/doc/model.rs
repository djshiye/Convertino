//! The document model every reader fills and every writer prints.

/// Deepest nesting (lists in quotes in lists ...) a reader keeps. Deeper
/// content is flattened into its parent, so writers can recurse safely.
pub const MAX_DEPTH: usize = 24;

/// A whole document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document {
    /// Title taken from the file name.
    pub title: String,
    /// Top-level blocks.
    pub blocks: Vec<Block>,
}

/// Text with simple formatting.
pub type Inlines = Vec<Inline>;

/// One block of a document.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::enum_variant_names)]
pub enum Block {
    /// A heading, level 1 to 6.
    Heading(u8, Inlines),
    /// A paragraph.
    Paragraph(Inlines),
    /// A bulleted or numbered list; each item holds blocks.
    List {
        /// Whether the items are numbered.
        ordered: bool,
        /// The items.
        items: Vec<Vec<Block>>,
    },
    /// Preformatted text.
    CodeBlock(String),
    /// A quotation.
    Quote(Vec<Block>),
    /// A table; the header is the first row.
    Table {
        /// Header cells.
        header: Vec<Inlines>,
        /// The other rows.
        rows: Vec<Vec<Inlines>>,
    },
    /// A horizontal rule.
    Rule,
    /// A picture, kept as its description only.
    Image(String),
}

/// One piece of text inside a block.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Plain text.
    Text(String),
    /// Bold.
    Strong(Inlines),
    /// Italic.
    Emph(Inlines),
    /// Code in a text line.
    Code(String),
    /// A link.
    Link {
        /// What the link says.
        text: Inlines,
        /// Where it goes.
        url: String,
    },
    /// A forced line break.
    LineBreak,
}

/// Whether `url` is safe to put in an output file: web, mail or in-page
/// links only. Anything else (`javascript:`, `file:`, `data:`) becomes text.
pub fn safe_url(url: &str) -> Option<&str> {
    let u = url.trim();
    if u.is_empty() || u.len() > 2000 || u.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    let lower = u.to_ascii_lowercase();
    let ok = ["http://", "https://", "mailto:", "ftp://", "#"]
        .iter()
        .any(|p| lower.starts_with(p));
    ok.then_some(u)
}

/// Removes characters XML 1.0 cannot hold.
pub fn xml_clean(s: &str) -> String {
    s.chars()
        .filter(|c| matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..))
        .collect()
}

/// Escapes text for XML content and attribute values.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in xml_clean(s).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// The plain text of some inline content.
pub fn inline_text(items: &[Inline]) -> String {
    let mut s = String::new();
    push_inline_text(items, &mut s);
    s
}

fn push_inline_text(items: &[Inline], out: &mut String) {
    for i in items {
        match i {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Strong(c) | Inline::Emph(c) => push_inline_text(c, out),
            Inline::Link { text, .. } => push_inline_text(text, out),
            Inline::LineBreak => out.push('\n'),
        }
    }
}

/// The plain text of a block, paragraphs separated by line breaks.
pub fn block_text(b: &Block) -> String {
    match b {
        Block::Heading(_, i) | Block::Paragraph(i) => inline_text(i),
        Block::CodeBlock(t) | Block::Image(t) => t.clone(),
        Block::List { items, .. } => items
            .iter()
            .map(|i| blocks_text(i))
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Quote(c) => blocks_text(c),
        Block::Table { header, rows } => std::iter::once(header)
            .chain(rows.iter())
            .map(|r| {
                r.iter()
                    .map(|c| inline_text(c))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Rule => String::new(),
    }
}

/// The plain text of several blocks.
pub fn blocks_text(b: &[Block]) -> String {
    b.iter()
        .map(block_text)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Flattens blocks into one run of inline content, for table cells.
pub fn blocks_to_inlines(blocks: Vec<Block>, out: &mut Inlines) {
    for b in blocks {
        let sep = !out.is_empty();
        match b {
            Block::Paragraph(i) | Block::Heading(_, i) => {
                if sep && !i.is_empty() {
                    out.push(Inline::LineBreak);
                }
                out.extend(i);
            }
            other => {
                let t = block_text(&other);
                if t.is_empty() {
                    continue;
                }
                if sep {
                    out.push(Inline::LineBreak);
                }
                out.push(Inline::Text(t.replace('\n', " ")));
            }
        }
    }
}

/// Number of columns of a table.
pub fn table_width(header: &[Inlines], rows: &[Vec<Inlines>]) -> usize {
    rows.iter()
        .map(Vec::len)
        .chain([header.len()])
        .max()
        .unwrap_or(0)
}
