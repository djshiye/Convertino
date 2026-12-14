//! ODT (OpenDocument text) to the document model: headings, paragraphs,
//! simple bold and italic spans, lists, tables and links.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use super::builder::{Builder, Kind};
use super::model::{Align, Document, MAX_PICTURE_BYTES, Picture, PictureData, PictureKind};
use super::picture::css_points;
use super::spans::MAX_COLS;
use super::xml::{Elem, Ev, parse, part, part_bytes};
use crate::protocol::WorkerError;

/// Formatting an automatic style asks for.
#[derive(Default, Clone, Copy)]
struct Look {
    bold: bool,
    italic: bool,
    strike: bool,
    mono: bool,
}

/// Whether a font name is one for code.
fn mono_font(name: &str) -> bool {
    let f = name.to_ascii_lowercase();
    [
        "courier",
        "consolas",
        "mono",
        "menlo",
        "monaco",
        "source code",
    ]
    .iter()
    .any(|m| f.contains(m))
}

/// A `draw:frame` while its content streams by.
#[derive(Default)]
struct Frame {
    href: Option<String>,
    title: String,
    desc: String,
    size: Option<(f32, f32)>,
    /// Which of the two texts is being read.
    text: Option<bool>,
}

#[derive(Default)]
struct Reader<'a> {
    b: Builder,
    zip: Option<zip::ZipArchive<Cursor<&'a [u8]>>>,
    media: HashMap<String, Option<PictureData>>,
    frame: Option<Frame>,
    looks: HashMap<String, Look>,
    /// Numbered levels per list style name.
    numbered: HashMap<String, Vec<bool>>,
    style: Option<String>,
    list_style: Option<String>,
    /// Per open `text:span`/`text:a`: containers it opened.
    inline: Vec<u8>,
    /// Per open `text:list`: its style name and nesting level.
    lists: Vec<Option<String>>,
    skip: usize,
    in_text_block: usize,
    /// Open elements that need an `end` on close, by name.
    open: Vec<&'static str>,
    /// Paragraph styles that are quotations.
    quotes: HashSet<String>,
    /// Alignment each paragraph style asks for.
    aligns: HashMap<String, Align>,
    /// Whether each style breaks the page before and after its block.
    breaks: HashMap<String, (bool, bool)>,
    /// Open-element depths whose block ends with a page break.
    after: Vec<usize>,
    /// Open code spans.
    code: usize,
    /// Open footnotes.
    in_note: usize,
    /// Only style definitions count (styles.xml also holds page headers).
    styles_only: bool,
}

impl Reader<'_> {
    fn event(&mut self, ev: Ev) {
        if self.skip > 0 {
            match ev {
                Ev::Start(e) => {
                    if let Some(f) = self.frame.as_mut() {
                        match e.name.as_str() {
                            "image" if f.href.is_none() => {
                                f.href = e.attr("href").map(str::to_owned);
                            }
                            "title" => f.text = Some(true),
                            "desc" => f.text = Some(false),
                            _ => {}
                        }
                    }
                    self.skip += 1;
                }
                Ev::End(_) => {
                    self.skip -= 1;
                    if let Some(f) = self.frame.as_mut() {
                        f.text = None;
                    }
                    if self.skip == 0 && self.frame.is_some() {
                        self.finish_frame();
                    }
                }
                Ev::Text(t) => {
                    if let Some(f) = self.frame.as_mut() {
                        match f.text {
                            Some(true) => f.title.push_str(&t),
                            Some(false) => f.desc.push_str(&t),
                            None => {}
                        }
                    }
                }
            }
            return;
        }
        match ev {
            Ev::Start(e) => self.start(&e),
            Ev::End(n) => self.end(&n),
            Ev::Text(t) => {
                if self.in_text_block > 0 {
                    if self.code > 0 {
                        self.b.code(&t);
                    } else {
                        self.b.text(&t);
                    }
                }
            }
        }
    }

    /// Ends a `draw:frame`: a picture from the package, if it holds one.
    fn finish_frame(&mut self) {
        let Some(f) = self.frame.take() else {
            return;
        };
        let href = f.href.as_deref().map(|h| h.trim_start_matches("./"));
        let data = match href {
            Some(h) if self.b.picture_room() && !h.contains("..") && !h.contains(':') => {
                self.load(h)
            }
            _ => None,
        };
        let alt = [f.desc.trim(), f.title.trim()]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        if data.is_none() && alt.is_empty() {
            return;
        }
        self.b.picture(Picture {
            alt: alt.to_owned(),
            data,
            size_pt: f.size,
        });
    }

    fn load(&mut self, name: &str) -> Option<PictureData> {
        if let Some(hit) = self.media.get(name) {
            return hit.clone();
        }
        let loaded = self
            .zip
            .as_mut()
            .and_then(|z| part_bytes(z, name, MAX_PICTURE_BYTES))
            .filter(|d| self.b.picture_allows(d.len()))
            .and_then(|d| Some((PictureKind::sniff(&d)?, Arc::new(d))));
        self.media.insert(name.to_owned(), loaded.clone());
        loaded
    }

    fn lookup(&self, e: &Elem) -> Look {
        e.attr("style-name")
            .and_then(|s| self.looks.get(s))
            .copied()
            .unwrap_or_default()
    }

    fn start(&mut self, e: &Elem) {
        let block = !self.styles_only && matches!(e.name.as_str(), "p" | "h" | "table");
        let (before, after) = match e.attr("style-name") {
            Some(s) if block => self.breaks.get(s).copied().unwrap_or_default(),
            _ => (false, false),
        };
        if before && self.skip == 0 {
            self.b.break_flow();
            self.b.page_break();
        }
        let depth = self.open.len();
        self.start_inner(e);
        if after && self.open.len() > depth {
            self.after.push(self.open.len());
        }
    }

    fn start_inner(&mut self, e: &Elem) {
        let style_tag = matches!(
            e.name.as_str(),
            "style"
                | "text-properties"
                | "paragraph-properties"
                | "table-properties"
                | "list-style"
                | "list-level-style-number"
                | "list-level-style-bullet"
                | "list-level-style-image"
        );
        if self.styles_only && !style_tag {
            return;
        }
        match e.name.as_str() {
            "tracked-changes" | "annotation" | "sequence-decls" | "forms" | "scripts"
            | "font-face-decls" => self.skip = 1,
            "frame" => {
                self.skip = 1;
                let size = match (e.attr("width"), e.attr("height")) {
                    (Some(w), Some(h)) => css_points(w).zip(css_points(h)),
                    _ => None,
                };
                self.frame = Some(Frame {
                    size: size.filter(|(w, h)| *w > 0.0 && *h > 0.0),
                    ..Frame::default()
                });
            }
            "note" => {
                self.b.begin(Kind::Note);
                self.in_note += 1;
                self.open.push("note");
            }
            "note-citation" => self.skip = 1,
            "h" => {
                let level = e
                    .attr("outline-level")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1);
                self.b.break_flow();
                self.b.begin(Kind::Heading(level));
                self.in_text_block += 1;
                self.open.push("block");
            }
            "p" => {
                let style = e
                    .attr("style-name")
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .replace("_20_", "");
                self.b.break_flow();
                let raw = e.attr("style-name").unwrap_or_default();
                if self.in_note == 0
                    && let Some(a) = self.aligns.get(raw)
                {
                    self.b.cell_align(*a);
                }
                let quote = self.quotes.contains(raw);
                match style.as_str() {
                    _ if quote => {
                        self.b.begin(Kind::Quote);
                        self.b.begin(Kind::Paragraph);
                        self.in_text_block += 1;
                        self.open.push("quote");
                        return;
                    }
                    "horizontalline" => self.b.rule(),
                    "preformattedtext" | "sourcecode" => {
                        self.b.begin(Kind::CodeBlock);
                        self.in_text_block += 1;
                        self.open.push("block");
                        return;
                    }
                    "quotations" | "quote" | "blockquote" => {
                        self.b.begin(Kind::Quote);
                        self.b.begin(Kind::Paragraph);
                        self.in_text_block += 1;
                        self.open.push("quote");
                        return;
                    }
                    _ => {}
                }
                self.b.begin(Kind::Paragraph);
                self.in_text_block += 1;
                self.open.push("block");
            }
            "list" => {
                let style = e
                    .attr("style-name")
                    .map(str::to_owned)
                    .or_else(|| self.lists.iter().rev().flatten().next().cloned());
                let level = self.lists.len();
                let ordered = style
                    .as_ref()
                    .and_then(|s| self.numbered.get(s))
                    .and_then(|l| l.get(level))
                    .copied()
                    .unwrap_or(false);
                self.lists.push(style);
                self.b.break_flow();
                self.b.begin(Kind::List(ordered.then_some(1)));
                self.open.push("list");
            }
            "list-item" | "list-header" => {
                if let Some(n) = e.attr("start-value").and_then(|v| v.trim().parse().ok()) {
                    self.b.list_start(n);
                }
                self.b.begin(Kind::Item);
                self.open.push("item");
            }
            "table" => {
                self.b.break_flow();
                self.b.begin(Kind::Table);
                self.open.push("table");
            }
            "table-row" => {
                self.b.begin(Kind::Row);
                self.open.push("row");
            }
            "table-cell" | "covered-table-cell" => {
                if e.name == "covered-table-cell"
                    && let Some(n) = e
                        .attr("number-columns-repeated")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                {
                    for _ in 1..n.min(MAX_COLS) {
                        self.b.begin(Kind::Cell);
                        self.b.end();
                    }
                }
                self.b.begin(Kind::Cell);
                let num = |n: &str| e.attr(n).and_then(|v| v.trim().parse::<usize>().ok());
                let (cols, rows) = (
                    num("number-columns-spanned").unwrap_or(1),
                    num("number-rows-spanned").unwrap_or(1),
                );
                // The covered cells are in the file already.
                if cols > 1 || rows > 1 {
                    self.b.cell_span(cols, rows, false);
                }
                self.open.push("cell");
            }
            "span" => {
                let look = self.lookup(e);
                let mut n = 0u8;
                if look.mono {
                    n |= 0x80;
                    self.code += 1;
                }
                if look.bold {
                    self.b.begin(Kind::Strong);
                    n += 1;
                }
                if look.italic {
                    self.b.begin(Kind::Emph);
                    n += 1;
                }
                if look.strike {
                    self.b.begin(Kind::Strike);
                    n += 1;
                }
                self.inline.push(n);
                self.open.push("span");
            }
            "a" => {
                let url = e.attr("href").unwrap_or_default().to_owned();
                self.b.begin(Kind::Link(url));
                self.inline.push(1);
                self.open.push("span");
            }
            "line-break" => self.b.line_break(),
            "tab" => self.b.text("\t"),
            "s" => {
                let n: usize = e.attr("c").and_then(|v| v.parse().ok()).unwrap_or(1);
                self.b.text(&" ".repeat(n.min(200)));
            }
            // Automatic styles: remember what each name looks like.
            "style" => {
                self.style = e.attr("name").map(str::to_owned);
                if let Some(n) = self.style.clone() {
                    let parent = e.attr("parent-style-name").unwrap_or_default();
                    let names = [n.as_str(), e.attr("display-name").unwrap_or_default()];
                    let quote = names.iter().any(|x| {
                        let x = x.to_ascii_lowercase();
                        x.contains("quotation") || x.contains("quote")
                    });
                    if (quote && e.attr("family") != Some("text")) || self.quotes.contains(parent) {
                        self.quotes.insert(n.clone());
                    }
                    let mono_name = matches!(
                        n.as_str(),
                        "Source_20_Text" | "Teletype" | "Preformatted_20_Text"
                    );
                    let inherited = self.looks.get(parent).copied().unwrap_or_default();
                    let look = self.looks.entry(n.clone()).or_default();
                    look.mono |= mono_name || inherited.mono;
                    if let Some(b) = self.breaks.get(parent).copied() {
                        self.breaks.insert(n.clone(), b);
                    }
                    if let Some(a) = self.aligns.get(parent).copied() {
                        self.aligns.insert(n, a);
                    }
                }
            }
            "paragraph-properties" | "table-properties" => {
                let page = |k| e.attr(k) == Some("page");
                if let (Some(n), true) = (
                    self.style.clone(),
                    page("break-before") || page("break-after"),
                ) {
                    self.breaks
                        .insert(n, (page("break-before"), page("break-after")));
                }
                let a = match e.attr("text-align") {
                    Some("end" | "right") => Align::Right,
                    Some("center") => Align::Center,
                    Some("start" | "left") => Align::Left,
                    _ => Align::Default,
                };
                if let (Some(n), true) = (self.style.clone(), a != Align::Default) {
                    self.aligns.insert(n, a);
                }
            }
            "text-properties" => {
                if let Some(n) = self.style.clone() {
                    let l = self.looks.entry(n).or_default();
                    l.bold |= matches!(e.attr("font-weight"), Some("bold" | "700" | "800" | "900"));
                    l.italic |= matches!(e.attr("font-style"), Some("italic" | "oblique"));
                    l.strike |= matches!(
                        e.attr("text-line-through-style"),
                        Some(
                            "solid"
                                | "dash"
                                | "dotted"
                                | "dot-dash"
                                | "dot-dot-dash"
                                | "wave"
                                | "long-dash"
                        )
                    );
                    l.mono |= ["font-name", "font-family"]
                        .iter()
                        .filter_map(|k| e.attr(k))
                        .any(mono_font);
                }
            }
            "list-style" => {
                self.list_style = e.attr("name").map(str::to_owned);
                if let Some(n) = &self.list_style {
                    self.numbered.entry(n.clone()).or_default();
                }
            }
            "list-level-style-number" | "list-level-style-bullet" | "list-level-style-image" => {
                if let Some(n) = self.list_style.clone() {
                    let ordered = e.name == "list-level-style-number";
                    self.numbered.entry(n).or_default().push(ordered);
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        let depth = self.open.len();
        self.end_inner(name);
        if self.after.last() == Some(&depth) && self.open.len() < depth {
            self.after.pop();
            self.b.break_flow();
            self.b.page_break();
        }
    }

    fn end_inner(&mut self, name: &str) {
        if self.styles_only && !matches!(name, "style" | "list-style") {
            return;
        }
        match name {
            "style" => self.style = None,
            "list-style" => self.list_style = None,
            "h" | "p" | "note" | "list" | "list-item" | "list-header" | "table" | "table-row"
            | "table-cell" | "covered-table-cell" | "span" | "a" => {
                let Some(kind) = self.open.pop() else {
                    return;
                };
                match kind {
                    "block" => {
                        self.in_text_block = self.in_text_block.saturating_sub(1);
                        self.b.end();
                    }
                    "quote" => {
                        self.in_text_block = self.in_text_block.saturating_sub(1);
                        self.b.end();
                        self.b.end();
                    }
                    "list" => {
                        self.lists.pop();
                        self.b.end();
                    }
                    "span" => {
                        let n = self.inline.pop().unwrap_or(0);
                        if n & 0x80 != 0 {
                            self.code = self.code.saturating_sub(1);
                        }
                        for _ in 0..(n & 0x7f) {
                            self.b.end();
                        }
                    }
                    "note" => {
                        self.in_note = self.in_note.saturating_sub(1);
                        self.b.end();
                    }
                    _ => self.b.end(),
                }
            }
            _ => {}
        }
    }
}

/// Reads an ODT file's bytes.
pub fn read(data: &[u8], title: &str) -> Result<Document, WorkerError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| WorkerError::Damaged)?;
    let content = part(&mut zip, "content.xml")?.ok_or(WorkerError::Damaged)?;
    let mut r = Reader {
        zip: zip::ZipArchive::new(Cursor::new(data)).ok(),
        ..Reader::default()
    };
    // Named styles (such as a "Strong" span style) live in styles.xml.
    if let Some(s) = part(&mut zip, "styles.xml")? {
        r.styles_only = true;
        parse(&s, |ev| r.event(ev))?;
        r.styles_only = false;
    }
    parse(&content, |ev| r.event(ev))?;
    let mut doc = r.b.finish(title);
    doc.blocks = super::merge::merge_runs(doc.blocks, 0);
    Ok(doc)
}
