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
        /// The number of the first item when numbered (1 usually); unused
        /// for bullets.
        start: u32,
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
        /// Column alignment; shorter than the table means `Default` for the
        /// rest.
        align: Vec<Align>,
        /// Merged cells. The covered cells stay in the rows as empty cells.
        spans: Vec<Span>,
    },
    /// A horizontal rule.
    Rule,
    /// A picture.
    Image(Picture),
    /// An explicit page break; the next block starts a new page.
    PageBreak,
}

/// A merged table cell: starts at `row` (0 is the header, 1 the first of
/// `rows`) and `col`, and covers `cols` by `rows` cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub row: usize,
    pub col: usize,
    pub cols: u16,
    pub rows: u16,
}

/// How a table column is aligned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Align {
    /// Not said: writers choose (numbers right, text left).
    #[default]
    Default,
    Left,
    Center,
    Right,
}

/// A picture's encoding. Only these are kept; anything else keeps its
/// description only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureKind {
    Png,
    Jpeg,
    Gif,
}

impl PictureKind {
    /// Sniffs the encoding from the first bytes.
    pub fn sniff(data: &[u8]) -> Option<Self> {
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else {
            None
        }
    }

    /// File extension.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
        }
    }

    /// MIME type.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
        }
    }
}

/// Most bytes one picture may hold; bigger ones keep their description.
pub const MAX_PICTURE_BYTES: usize = 32 << 20;
/// Most pictures one document keeps; later ones keep their description.
pub const MAX_PICTURES: usize = 500;

/// A picture's encoding and shared bytes.
pub type PictureData = (PictureKind, std::sync::Arc<Vec<u8>>);

/// A picture in a document.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// Its description (alt text); may be empty.
    pub alt: String,
    /// The encoded bytes, shared so documents clone cheaply. `None` when
    /// only the description is known (a link to a file we cannot read).
    pub data: Option<PictureData>,
    /// Size the source asked for, in points, if it said.
    pub size_pt: Option<(f32, f32)>,
}

impl Picture {
    /// A picture known only by its description.
    pub fn alt_only(alt: impl Into<String>) -> Self {
        Self {
            alt: alt.into(),
            data: None,
            size_pt: None,
        }
    }

    /// A picture with bytes, if they are a kept encoding and not too big.
    pub fn with_data(alt: impl Into<String>, data: Vec<u8>, size_pt: Option<(f32, f32)>) -> Self {
        let data = (data.len() <= MAX_PICTURE_BYTES)
            .then(|| PictureKind::sniff(&data))
            .flatten()
            .map(|k| (k, std::sync::Arc::new(data)));
        Self {
            alt: alt.into(),
            data,
            size_pt,
        }
    }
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
    /// Struck through.
    Strike(Inlines),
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
    /// A footnote: its marker goes here, its text is these blocks. Writers
    /// without footnotes print them as numbered notes at the end.
    Note(Vec<Block>),
}

/// Whether `url` is safe to put in an output file: web, mail or in-page
/// links only. Anything else (`javascript:`, `file:`, `data:`) becomes text.
/// Spaces, which Word and web pages often leave in addresses
/// (`https://site/My Folder/a.docx`), are written as `%20`, as a browser
/// sends them, rather than losing the link.
pub fn safe_url(url: &str) -> Option<std::borrow::Cow<'_, str>> {
    let u = url.trim();
    if u.is_empty() || u.len() > 2000 || u.chars().any(char::is_control) {
        return None;
    }
    let lower = u.to_ascii_lowercase();
    let ok = ["http://", "https://", "mailto:", "ftp://", "#"]
        .iter()
        .any(|p| lower.starts_with(p));
    if !ok {
        return None;
    }
    Some(if u.contains(' ') {
        u.replace(' ', "%20").into()
    } else {
        u.into()
    })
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
            Inline::Strong(c) | Inline::Emph(c) | Inline::Strike(c) => push_inline_text(c, out),
            Inline::Link { text, .. } => push_inline_text(text, out),
            Inline::LineBreak => out.push('\n'),
            // A note's text is not part of the line it is attached to.
            Inline::Note(_) => {}
        }
    }
}

/// The plain text of a block, paragraphs separated by line breaks.
pub fn block_text(b: &Block) -> String {
    match b {
        Block::Heading(_, i) | Block::Paragraph(i) => inline_text(i),
        Block::CodeBlock(t) => t.clone(),
        Block::Image(p) => p.alt.clone(),
        Block::List { items, .. } => items
            .iter()
            .map(|i| blocks_text(i))
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Quote(c) => blocks_text(c),
        Block::Table { header, rows, .. } => std::iter::once(header)
            .chain(rows.iter())
            .map(|r| {
                r.iter()
                    .map(|c| inline_text(c))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Rule | Block::PageBreak => String::new(),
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
