//! DOCX (Office Open XML) to the document model: paragraphs, heading
//! styles, bold and italic, lists, tables, links and embedded pictures.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use super::builder::{Builder, Kind};
use super::docx_parts::{
    Draw, Rels, break_styles, heading_level, numbering, part_name, relationships, styles,
};
use super::model::{Align, Block, Document, MAX_PICTURE_BYTES, Picture, PictureData, PictureKind};
use super::xml::{Elem, Ev, parse, part, part_bytes};
use crate::protocol::WorkerError;

/// Paragraph state while its tags stream by.
#[derive(Default)]
struct Para {
    heading: Option<u8>,
    num_id: Option<String>,
    ilvl: u8,
    opened: bool,
    quote: bool,
    code: bool,
    rule: bool,
    /// A quotation was opened around the paragraph.
    wrapped: bool,
    /// `w:pageBreakBefore` set on the paragraph itself, if it says.
    break_before: Option<bool>,
    /// Its style starts a new page.
    style_break: bool,
    /// A page break inside it split it; the rest is a new paragraph.
    broke: bool,
}

/// Run formatting.
#[derive(Default)]
struct Run {
    bold: bool,
    italic: bool,
    mono: bool,
    text: String,
    pieces: Vec<Piece>,
}

enum Piece {
    Text(String),
    Break,
    PageBreak,
    Note(Vec<Block>),
}

impl Run {
    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            self.pieces
                .push(Piece::Text(std::mem::take(&mut self.text)));
        }
    }
}

struct Reader<'a> {
    b: Builder,
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    /// Picture bytes by part name, so a picture used twice is kept once.
    media: HashMap<String, Option<PictureData>>,
    draw: Option<Draw>,
    styles: HashMap<String, u8>,
    break_styles: HashSet<String>,
    numbering: HashMap<(String, u8), bool>,
    rels: Rels,
    paras: Vec<Para>,
    /// Open list levels: whether each is numbered.
    lists: Vec<bool>,
    run: Option<Run>,
    link: usize,
    skip: usize,
    in_text: bool,
    /// Footnote and endnote bodies by `f:id` / `e:id`.
    notes: HashMap<String, Vec<Block>>,
    /// While reading footnotes.xml: the note being read, and the builder
    /// of the text around it.
    collecting: bool,
    note: Option<(String, Builder)>,
}

/// Run styles that mean code.
fn code_style(style: &str) -> bool {
    let key = style.to_ascii_lowercase().replace([' ', '-', '_'], "");
    matches!(
        key.as_str(),
        "verbatimchar" | "code" | "htmlcode" | "sourcecode" | "htmltypewriter" | "codechar"
    )
}

/// Key of a footnote or endnote element or reference.
fn note_key(e: &Elem) -> String {
    let kind = if e.name.starts_with('f') { 'f' } else { 'e' };
    format!("{kind}:{}", e.attr("id").unwrap_or_default())
}

/// Fonts that mean code (by lower-case fragment of the name).
const MONO_FONTS: &[&str] = &[
    "courier",
    "consolas",
    "mono",
    "menlo",
    "monaco",
    "source code",
    "lucida console",
];

impl Reader<'_> {
    fn close_lists(&mut self, keep: usize) {
        while self.lists.len() > keep {
            self.b.end(); // item
            self.b.end(); // list
            self.lists.pop();
        }
    }

    /// Opens the block a paragraph turns into, once its properties are known.
    fn open_para(&mut self) {
        let Some(p) = self.paras.last_mut() else {
            return;
        };
        if p.opened {
            return;
        }
        p.opened = true;
        let page_first = p.break_before.unwrap_or(p.style_break);
        let (heading, num) = (p.heading, p.num_id.clone().map(|id| (id, p.ilvl)));
        let (quote, code) = (p.quote, p.code);
        let in_cell = self.b.in_kind(|k| matches!(k, Kind::Cell));
        if page_first && !in_cell {
            self.close_lists(0);
            self.b.page_break();
        }
        if let (Some((id, lvl)), None, false) = (num, heading, in_cell) {
            let lvl = usize::from(lvl.min(8));
            let ordered = self
                .numbering
                .get(&(id, lvl as u8))
                .copied()
                .unwrap_or(false);
            self.close_lists(lvl + 1);
            if self.lists.len() == lvl + 1 {
                if self.lists.get(lvl) == Some(&ordered) {
                    self.b.end();
                    self.b.begin(Kind::Item);
                } else {
                    self.close_lists(lvl);
                }
            }
            while self.lists.len() < lvl + 1 {
                self.b.begin(Kind::List(ordered));
                self.b.begin(Kind::Item);
                self.lists.push(ordered);
            }
            self.b.begin(Kind::Paragraph);
        } else {
            if !in_cell {
                self.close_lists(0);
            }
            match heading {
                Some(l) => self.b.begin(Kind::Heading(l)),
                None if code => self.b.begin(Kind::CodeBlock),
                None if quote => {
                    self.b.begin(Kind::Quote);
                    self.b.begin(Kind::Paragraph);
                    if let Some(p) = self.paras.last_mut() {
                        p.wrapped = true;
                    }
                }
                None => self.b.begin(Kind::Paragraph),
            }
        }
    }

    fn end_run(&mut self) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        run.flush_text();
        if run.pieces.is_empty() {
            return;
        }
        let mut inside = false;
        let fmt = (run.bold, run.italic);
        for p in run.pieces {
            if matches!(p, Piece::PageBreak) {
                if inside {
                    self.end_format(fmt);
                    inside = false;
                }
                self.page_break();
                continue;
            }
            if !inside {
                self.open_para();
                if run.bold {
                    self.b.begin(Kind::Strong);
                }
                if run.italic {
                    self.b.begin(Kind::Emph);
                }
                inside = true;
            }
            match p {
                Piece::Text(t) if run.mono => self.b.code(&t),
                Piece::Text(t) => self.b.text(&t),
                Piece::Break => self.b.line_break(),
                Piece::Note(blocks) => self.b.note(blocks),
                Piece::PageBreak => {}
            }
        }
        if inside {
            self.end_format(fmt);
        }
    }

    fn end_format(&mut self, (bold, italic): (bool, bool)) {
        if italic {
            self.b.end();
        }
        if bold {
            self.b.end();
        }
    }

    /// An explicit page break: the paragraph so far ends, the break is a
    /// block, and what follows becomes a new paragraph of the same style.
    fn page_break(&mut self) {
        let Some(p) = self.paras.last_mut() else {
            return;
        };
        let first = p.break_before.unwrap_or(p.style_break);
        if p.opened {
            p.opened = false;
            let wrapped = std::mem::take(&mut p.wrapped);
            self.b.end();
            if wrapped {
                self.b.end();
            }
        } else if !self.b.in_kind(|k| matches!(k, Kind::Cell)) {
            self.close_lists(0);
            if first {
                self.b.page_break();
            }
        }
        self.b.page_break();
        if let Some(p) = self.paras.last_mut() {
            p.broke = true;
            // The style's own break applies once, before the first part.
            p.break_before = Some(false);
        }
    }

    /// The bytes of the picture part a relationship id names.
    fn load(&mut self, id: &str) -> Option<PictureData> {
        let name = part_name(self.rels.internal.get(id)?)?;
        if let Some(hit) = self.media.get(&name) {
            return hit.clone();
        }
        let loaded = part_bytes(&mut self.zip, &name, MAX_PICTURE_BYTES)
            .filter(|d| self.b.picture_allows(d.len()))
            .and_then(|d| Some((PictureKind::sniff(&d)?, Arc::new(d))));
        self.media.insert(name, loaded.clone());
        loaded
    }

    /// Ends a `w:drawing` or `w:pict`: the picture goes into the paragraph.
    fn finish_picture(&mut self) {
        let Some(d) = self.draw.take() else {
            return;
        };
        let data = match &d.embed {
            Some(id) if self.b.picture_room() => self.load(id),
            _ => None,
        };
        let size_pt = match (d.cx, d.cy) {
            (Some(x), Some(y)) if x > 0.0 && y > 0.0 => Some((x / 12700.0, y / 12700.0)),
            _ => None,
        };
        let pic = Picture {
            alt: d.alt.unwrap_or_default(),
            data,
            size_pt,
        };
        if pic.data.is_none() && pic.alt.trim().is_empty() {
            return;
        }
        // Text before the picture in the same run comes first.
        let fmt = self.run.as_ref().map(|r| (r.bold, r.italic, r.mono));
        self.end_run();
        if let Some((bold, italic, mono)) = fmt {
            self.run = Some(Run {
                bold,
                italic,
                mono,
                ..Run::default()
            });
        }
        self.open_para();
        self.b.picture(pic);
    }

    fn event(&mut self, ev: Ev) {
        if self.skip > 0 {
            match ev {
                Ev::Start(e) => {
                    if let Some(d) = self.draw.as_mut() {
                        d.element(&e);
                    }
                    self.skip += 1;
                }
                Ev::End(_) => {
                    self.skip -= 1;
                    if self.skip == 0 && self.draw.is_some() {
                        self.finish_picture();
                    }
                }
                Ev::Text(_) => {}
            }
            return;
        }
        match ev {
            Ev::Start(e) => self.start(&e),
            Ev::End(name) => self.end(&name),
            Ev::Text(t) => {
                if self.in_text
                    && let Some(r) = self.run.as_mut()
                {
                    r.text.push_str(&t);
                }
            }
        }
    }

    fn start(&mut self, e: &Elem) {
        let val = e.attr("val");
        let on = || !matches!(val, Some("0" | "false" | "off" | "none"));
        match e.name.as_str() {
            // Content that repeats or is not part of the visible text.
            "Fallback" | "del" | "instrText" | "delText" => self.skip = 1,
            // Pictures: nothing inside is text, but their details are kept.
            "drawing" | "pict" => {
                self.skip = 1;
                let mut d = Draw::default();
                d.element(e);
                self.draw = Some(d);
            }
            "footnoteReference" | "endnoteReference" => {
                self.skip = 1;
                let key = note_key(e);
                if !self.collecting
                    && let Some(blocks) = self.notes.get(&key)
                    && let Some(r) = self.run.as_mut()
                {
                    r.flush_text();
                    r.pieces.push(Piece::Note(blocks.clone()));
                }
            }
            "footnote" | "endnote" if self.collecting => {
                let skipped = matches!(
                    e.attr("type"),
                    Some("separator" | "continuationSeparator" | "continuationNotice")
                );
                if skipped {
                    self.skip = 1;
                } else {
                    let key = note_key(e);
                    self.note = Some((key, std::mem::take(&mut self.b)));
                }
            }
            // The automatic number at the start of a note's text.
            "footnoteRef" | "endnoteRef" => self.run = None,
            "rStyle" => {
                if let (Some(r), Some(s)) = (self.run.as_mut(), val)
                    && code_style(s)
                {
                    r.mono = true;
                }
            }
            "jc" if !self.paras.is_empty() => match val {
                Some("left" | "start") => self.b.cell_align(Align::Left),
                Some("center") => self.b.cell_align(Align::Center),
                Some("right" | "end") => self.b.cell_align(Align::Right),
                _ => {}
            },
            "tbl" => {
                if !self.b.in_kind(|k| matches!(k, Kind::Cell)) {
                    self.close_lists(0);
                }
                self.b.begin(Kind::Table);
            }
            "gridSpan" => {
                let n = val.and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                self.b.cell_span(n, 1, true);
            }
            "vMerge" => self.b.cell_vmerge(matches!(val, Some("restart"))),
            "tr" => self.b.begin(Kind::Row),
            "tc" => self.b.begin(Kind::Cell),
            "p" => self.paras.push(Para::default()),
            // A bottom border on an empty paragraph is a horizontal rule.
            "bottom" => {
                if let Some(p) = self.paras.last_mut() {
                    p.rule = e.attr("val").is_some_and(|v| v != "none" && v != "nil");
                }
            }
            "pStyle" => {
                if let (Some(p), Some(s)) = (self.paras.last_mut(), val) {
                    p.heading = self.styles.get(s).copied().or_else(|| heading_level(s));
                    p.style_break = self.break_styles.contains(s);
                    let key = s.to_ascii_lowercase().replace([' ', '-', '_'], "");
                    p.quote = matches!(
                        key.as_str(),
                        "quote" | "intensequote" | "blockquote" | "blocktext" | "quotations"
                    );
                    p.code = matches!(
                        key.as_str(),
                        "code" | "sourcecode" | "preformattedtext" | "htmlpreformatted"
                    );
                }
            }
            "pageBreakBefore" => {
                if let Some(p) = self.paras.last_mut() {
                    p.break_before = Some(on());
                }
            }
            "numId" => {
                if let Some(p) = self.paras.last_mut() {
                    p.num_id = val.filter(|v| *v != "0").map(str::to_owned);
                }
            }
            "ilvl" => {
                if let Some(p) = self.paras.last_mut() {
                    p.ilvl = val.and_then(|v| v.parse().ok()).unwrap_or(0);
                }
            }
            "hyperlink" => {
                self.open_para();
                self.link += 1;
                let url = e
                    .attr("id")
                    .and_then(|i| self.rels.external.get(i))
                    .cloned()
                    .unwrap_or_default();
                // Kept even when empty so the close below stays balanced.
                self.b.begin(Kind::Link(url));
            }
            "r" => self.run = Some(Run::default()),
            "b" => {
                if let Some(r) = self.run.as_mut() {
                    r.bold = on();
                }
            }
            "i" => {
                if let Some(r) = self.run.as_mut() {
                    r.italic = on();
                }
            }
            "rFonts" => {
                let f = e.attr("ascii").unwrap_or_default().to_ascii_lowercase();
                if let Some(r) = self.run.as_mut() {
                    r.mono |= MONO_FONTS.iter().any(|m| f.contains(m));
                }
            }
            "t" => self.in_text = true,
            "tab" => {
                if let Some(r) = self.run.as_mut() {
                    r.text.push('\t');
                }
            }
            "br" | "cr" => {
                if let Some(r) = self.run.as_mut() {
                    r.flush_text();
                    r.pieces.push(if e.attr("type") == Some("page") {
                        Piece::PageBreak
                    } else {
                        Piece::Break
                    });
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        match name {
            "t" => self.in_text = false,
            "r" => self.end_run(),
            "hyperlink" => {
                if self.link > 0 {
                    self.link -= 1;
                    self.b.end();
                }
            }
            "p" => {
                let rule = self.paras.last().is_some_and(|p| p.rule);
                if rule && !self.paras.last().is_some_and(|p| p.opened) {
                    self.paras.pop();
                    self.close_lists(0);
                    self.b.rule();
                    return;
                }
                // A paragraph that ended with a page break has no rest.
                if self.paras.last().is_some_and(|p| p.broke && !p.opened) {
                    self.paras.pop();
                    return;
                }
                self.open_para();
                if let Some(p) = self.paras.pop() {
                    self.b.end(); // paragraph, heading or code
                    if p.wrapped {
                        self.b.end();
                    }
                }
            }
            "tc" | "tr" | "tbl" => self.b.end(),
            "footnote" | "endnote" if self.collecting => {
                self.close_lists(0);
                if let Some((key, outer)) = self.note.take() {
                    let inner = std::mem::replace(&mut self.b, outer);
                    self.notes.insert(key, inner.finish("").blocks);
                }
            }
            _ => {}
        }
    }
}

/// Reads a DOCX file's bytes.
pub fn read(data: &[u8], title: &str) -> Result<Document, WorkerError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| WorkerError::Damaged)?;
    let main = part(&mut zip, "word/document.xml")?.ok_or(WorkerError::Damaged)?;
    let mut r = Reader {
        b: Builder::new(),
        zip: zip::ZipArchive::new(Cursor::new(data)).map_err(|_| WorkerError::Damaged)?,
        media: HashMap::new(),
        draw: None,
        styles: match part(&mut zip, "word/styles.xml")? {
            Some(x) => styles(&x)?,
            None => HashMap::new(),
        },
        break_styles: match part(&mut zip, "word/styles.xml")? {
            Some(x) => break_styles(&x)?,
            None => HashSet::new(),
        },
        numbering: match part(&mut zip, "word/numbering.xml")? {
            Some(x) => numbering(&x)?,
            None => HashMap::new(),
        },
        rels: match part(&mut zip, "word/_rels/document.xml.rels")? {
            Some(x) => relationships(&x)?,
            None => Rels::default(),
        },
        paras: Vec::new(),
        lists: Vec::new(),
        run: None,
        link: 0,
        skip: 0,
        in_text: false,
        notes: HashMap::new(),
        collecting: false,
        note: None,
    };
    for name in ["word/footnotes.xml", "word/endnotes.xml"] {
        if let Some(x) = part(&mut zip, name)? {
            r.collecting = true;
            parse(&x, |ev| r.event(ev))?;
            r.collecting = false;
        }
    }
    parse(&main, |ev| r.event(ev))?;
    r.close_lists(0);
    let mut doc = r.b.finish(title);
    doc.blocks = super::builder::merge_runs(doc.blocks, 0);
    Ok(doc)
}
