//! Flowing blocks onto pages.

use super::image::ImageStore;
use super::page::{MARGIN, Op, Page};
use super::text::{Glyph, Line, NO_LINK, Para, Shaper, Span, break_lines, visual};
use crate::worker::doc::{Block, Inline, safe_url};

/// Most pages written before giving up.
pub const MAX_PAGES: usize = 2000;
const MAX_DEPTH: usize = 48;

pub const BODY: f32 = 10.5;
const CODE: f32 = 9.0;
const HEADING: [f32; 6] = [22.0, 18.0, 15.0, 13.0, 11.5, 10.5];
const LIST_INDENT: f32 = 20.0;
const QUOTE_INDENT: f32 = 14.0;
const CODE_PAD: f32 = 6.0;

/// Left edge and width of the area blocks are laid into.
#[derive(Debug, Clone, Copy)]
pub struct Ctx {
    pub x: f32,
    pub w: f32,
}

/// Inline look while walking inlines.
#[derive(Clone, Copy, Default)]
struct Look {
    bold: bool,
    italic: bool,
    mono: bool,
    sup: bool,
    strike: bool,
    link: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DecorKind {
    Quote,
    Code,
}

/// A rule or background that follows its content across pages.
struct Decor {
    kind: DecorKind,
    x: f32,
    w: f32,
    top: f32,
}

/// Why layout stopped.
#[derive(Debug, PartialEq)]
pub enum Stop {
    TooManyPages,
}

pub struct Layouter<'s, 'f> {
    pub shaper: &'s mut Shaper<'f>,
    cur: Page,
    done: Vec<Page>,
    pub links: Vec<String>,
    pub y: f32,
    gap: f32,
    landscape: bool,
    /// A page break was met; the next content starts a fresh page.
    pending_break: bool,
    decors: Vec<Decor>,
    marker: Option<(Vec<Glyph>, f32)>,
    /// Footnote bodies met so far, in order. `None` once they are being
    /// listed, where notes do not nest.
    pub notes: Option<Vec<Vec<Block>>>,
    pub stop: Option<Stop>,
    pub images: ImageStore,
}

/// Inlines as spans, links registered in `links`.
fn walk(
    items: &[Inline],
    look: Look,
    links: &mut Vec<String>,
    mut notes: Option<&mut Vec<Vec<Block>>>,
    out: &mut Vec<Span>,
    depth: usize,
) {
    for i in items {
        let mut push = |t: &str, l: Look| {
            if !t.is_empty() {
                out.push(Span {
                    text: t.to_owned(),
                    bold: l.bold,
                    italic: l.italic,
                    mono: l.mono,
                    sup: l.sup,
                    strike: l.strike,
                    link: l.link.unwrap_or(NO_LINK),
                });
            }
        };
        match i {
            Inline::Text(t) => push(t, look),
            Inline::Code(t) => push(t, Look { mono: true, ..look }),
            Inline::LineBreak => push("\n", look),
            Inline::Note(b) => {
                if let Some(n) = notes.as_deref_mut().filter(|n| n.len() < 10_000) {
                    n.push(b.clone());
                    push(&n.len().to_string(), Look { sup: true, ..look });
                }
            }
            _ if depth > MAX_DEPTH => {}
            Inline::Strong(c) => walk(
                c,
                Look { bold: true, ..look },
                links,
                notes.as_deref_mut(),
                out,
                depth + 1,
            ),
            Inline::Emph(c) => walk(
                c,
                Look {
                    italic: true,
                    ..look
                },
                links,
                notes.as_deref_mut(),
                out,
                depth + 1,
            ),
            Inline::Strike(c) => walk(
                c,
                Look {
                    strike: true,
                    ..look
                },
                links,
                notes.as_deref_mut(),
                out,
                depth + 1,
            ),
            Inline::Link { text, url } => {
                let l = match safe_url(url).filter(|u| !u.starts_with('#')) {
                    Some(u) => {
                        links.push(u.into_owned());
                        Look {
                            link: Some((links.len() - 1) as u32),
                            ..look
                        }
                    }
                    None => look,
                };
                walk(text, l, links, notes.as_deref_mut(), out, depth + 1);
            }
        }
    }
}

impl<'s, 'f> Layouter<'s, 'f> {
    pub fn new(shaper: &'s mut Shaper<'f>) -> Self {
        Layouter {
            shaper,
            cur: Page::new(false),
            done: Vec::new(),
            links: Vec::new(),
            y: MARGIN,
            gap: 0.0,
            landscape: false,
            pending_break: false,
            decors: Vec::new(),
            marker: None,
            notes: Some(Vec::new()),
            stop: None,
            images: ImageStore::default(),
        }
    }

    pub fn page(&mut self) -> &mut Page {
        &mut self.cur
    }

    pub fn page_size(&self) -> (f32, f32) {
        (self.cur.w, self.cur.h)
    }

    pub fn bottom(&self) -> f32 {
        self.page_size().1 - MARGIN
    }

    pub fn is_landscape(&self) -> bool {
        self.landscape
    }

    /// Content width of a page of the given orientation.
    pub fn full_width(landscape: bool) -> f32 {
        Page::new(landscape).w - 2.0 * MARGIN
    }

    /// Asks for at least `v` points of space before the next content.
    pub fn gap(&mut self, v: f32) {
        self.gap = self.gap.max(v);
    }

    fn flush_gap(&mut self) {
        if self.y > MARGIN + 0.01 {
            self.y += self.gap;
        }
        self.gap = 0.0;
    }

    fn close_decors(&mut self, restart: bool) {
        let y = self.y;
        let ds: Vec<(DecorKind, f32, f32, f32)> = self
            .decors
            .iter()
            .map(|d| (d.kind, d.x, d.w, d.top))
            .collect();
        for (k, x, w, top) in ds {
            if y > top {
                let op = match k {
                    DecorKind::Quote => Op::Rect {
                        x: x + 2.0,
                        y: top,
                        w: 2.5,
                        h: y - top,
                        fill: Some([0.72, 0.74, 0.78]),
                        stroke: None,
                    },
                    DecorKind::Code => Op::Rect {
                        x,
                        y: top,
                        w,
                        h: y - top,
                        fill: Some([0.955, 0.958, 0.965]),
                        stroke: None,
                    },
                };
                self.page().back.push(op);
            }
        }
        if restart {
            for d in &mut self.decors {
                d.top = MARGIN;
            }
        }
    }

    /// Starts a new page. A blank current page is reused.
    pub fn new_page(&mut self, landscape: bool) {
        self.gap = 0.0;
        if self.cur.is_blank() && self.decors.is_empty() {
            self.cur = Page::new(landscape);
        } else {
            self.close_decors(true);
            if self.done.len() + 1 >= MAX_PAGES {
                self.stop = Some(Stop::TooManyPages);
            }
            let old = std::mem::replace(&mut self.cur, Page::new(landscape));
            self.done.push(old);
        }
        self.landscape = landscape;
        self.y = MARGIN;
    }

    pub fn next_page(&mut self) {
        let l = self.landscape;
        self.new_page(l);
    }

    /// Moves to a new page unless `h` points still fit.
    pub fn ensure(&mut self, h: f32) {
        self.flush_gap();
        if self.y + h > self.bottom() && self.y > MARGIN + 0.01 {
            self.next_page();
        }
    }

    pub fn spans_of(&mut self, items: &[Inline], look_bold: bool, italic: bool) -> Vec<Span> {
        let mut out = Vec::new();
        let look = Look {
            bold: look_bold,
            italic,
            ..Look::default()
        };
        walk(
            items,
            look,
            &mut self.links,
            self.notes.as_mut(),
            &mut out,
            0,
        );
        out
    }

    /// Lays out the top-level blocks.
    pub fn blocks(&mut self, blocks: &[Block], ctx: Ctx, depth: usize) {
        for b in blocks {
            if self.stop.is_some() {
                return;
            }
            if depth == 0 && self.landscape && !matches!(b, Block::Table { .. }) {
                self.new_page(false);
            }
            self.block(b, ctx, depth);
        }
    }

    fn block(&mut self, b: &Block, ctx: Ctx, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if self.pending_break && !matches!(b, Block::PageBreak) {
            self.pending_break = false;
            self.next_page();
        }
        match b {
            Block::PageBreak => self.pending_break = true,
            Block::Heading(l, inl) => {
                let size = HEADING
                    .get(usize::from(*l).saturating_sub(1))
                    .copied()
                    .unwrap_or(BODY);
                let spans = self.spans_of(inl, true, false);
                let para = self.shaper.shape(&spans, size);
                self.gap(size * 0.9);
                self.paragraph(&para, ctx, size, 1.25, true);
                self.gap(size * 0.35);
            }
            Block::Paragraph(inl) => {
                let spans = self.spans_of(inl, false, false);
                self.shaper.mono_scale = 0.92;
                let para = self.shaper.shape(&spans, BODY);
                self.shaper.mono_scale = 1.0;
                self.gap(4.0);
                self.paragraph(&para, ctx, BODY, 1.4, false);
                self.gap(6.0);
            }
            Block::Image(p) => self.picture_block(p, ctx),
            Block::List {
                ordered,
                start,
                items,
            } => self.list((*ordered).then_some(*start), items, ctx, depth),
            Block::Quote(inner) => {
                self.flush_gap();
                self.decors.push(Decor {
                    kind: DecorKind::Quote,
                    x: ctx.x,
                    w: ctx.w,
                    top: self.y,
                });
                let c = Ctx {
                    x: ctx.x + QUOTE_INDENT,
                    w: (ctx.w - QUOTE_INDENT).max(20.0),
                };
                for ib in inner {
                    self.block(ib, c, depth + 1);
                }
                self.close_last_decor();
                self.gap(6.0);
            }
            Block::CodeBlock(t) => self.code(t, ctx),
            Block::Table {
                header,
                rows,
                align,
                spans,
            } => self.table(header, rows, align, spans, ctx, depth),
            Block::Rule => {
                self.ensure(8.0);
                let y = self.y + 3.0;
                self.page().ops.push(Op::Rect {
                    x: ctx.x,
                    y,
                    w: ctx.w,
                    h: 0.0,
                    fill: None,
                    stroke: Some(([0.6, 0.6, 0.6], 0.7)),
                });
                self.y += 6.0;
                self.gap(6.0);
            }
        }
    }

    fn close_last_decor(&mut self) {
        if let Some(d) = self.decors.pop() {
            let saved = std::mem::replace(&mut self.decors, vec![d]);
            self.close_decors(false);
            self.decors = saved;
        }
    }

    /// Lays out a list; `first` is the first number when it is numbered.
    fn list(&mut self, first: Option<u32>, items: &[Vec<Block>], ctx: Ctx, depth: usize) {
        let ordered = first.is_some();
        let first = first.unwrap_or(1);
        let last = first.saturating_add(u32::try_from(items.len()).unwrap_or(u32::MAX));
        let digits = last.to_string().len();
        let indent = if ordered {
            LIST_INDENT.max(8.0 + 6.0 * (digits as f32 + 1.0))
        } else {
            LIST_INDENT
        };
        self.gap(4.0);
        for (n, item) in items.iter().enumerate() {
            if self.stop.is_some() {
                return;
            }
            let text = if ordered {
                format!(
                    "{}.",
                    first.saturating_add(u32::try_from(n).unwrap_or(u32::MAX))
                )
            } else {
                ["\u{2022}", "\u{25e6}", "\u{25aa}"]
                    .get(depth % 3)
                    .copied()
                    .unwrap_or("\u{2022}")
                    .to_owned()
            };
            let spans = vec![Span {
                text,
                bold: false,
                italic: false,
                mono: false,
                sup: false,
                strike: false,
                link: NO_LINK,
            }];
            let m = self.shaper.shape(&spans, BODY);
            let w: f32 = m.glyphs.iter().map(|g| g.adv).sum();
            self.marker = Some((m.glyphs, ctx.x + indent - 5.0 - w));
            let c = Ctx {
                x: ctx.x + indent,
                w: (ctx.w - indent).max(20.0),
            };
            self.gap(2.0);
            for ib in item {
                self.block(ib, c, depth + 1);
            }
            self.marker = None;
        }
        self.gap(4.0);
    }

    fn code(&mut self, text: &str, ctx: Ctx) {
        let text = text.trim_end_matches(['\n', '\r']).replace('\t', "    ");
        let spans = vec![Span {
            text,
            bold: false,
            italic: false,
            mono: true,
            sup: false,
            strike: false,
            link: NO_LINK,
        }];
        let para = self.shaper.shape(&spans, CODE);
        self.flush_gap();
        self.ensure(CODE * 1.3 * 2.0 + 2.0 * CODE_PAD);
        self.decors.push(Decor {
            kind: DecorKind::Code,
            x: ctx.x,
            w: ctx.w,
            top: self.y,
        });
        self.y += CODE_PAD;
        let c = Ctx {
            x: ctx.x + CODE_PAD,
            w: (ctx.w - 2.0 * CODE_PAD).max(20.0),
        };
        self.paragraph(&para, c, CODE, 1.3, false);
        self.y += CODE_PAD;
        self.close_last_decor();
        self.gap(8.0);
    }

    /// Places a shaped paragraph, line by line, across pages.
    pub fn paragraph(&mut self, para: &Para, ctx: Ctx, size: f32, lh_factor: f32, keep_next: bool) {
        let lines = break_lines(&para.glyphs, ctx.w);
        if lines.is_empty() {
            return;
        }
        let lh = size * lh_factor;
        self.flush_gap();
        if keep_next {
            self.ensure(lh * (lines.len().min(2) as f32 + 2.0));
        }
        let mut idx = 0usize;
        while idx < lines.len() && self.stop.is_none() {
            let remaining = lines.len() - idx;
            let fit = ((self.bottom() - self.y) / lh + 0.001).floor().max(0.0) as usize;
            let at_top = self.y <= MARGIN + 0.01;
            let mut take = remaining.min(fit);
            if take < remaining {
                if idx == 0 && take == 1 && remaining >= 2 && !at_top {
                    take = 0;
                } else if remaining - take == 1 && take >= 3 {
                    take -= 1;
                } else if keep_next && take > 0 {
                    take = 0;
                }
                if take == 0 && at_top {
                    take = 1;
                }
            }
            if take == 0 {
                self.next_page();
                continue;
            }
            for l in lines.iter().skip(idx).take(take) {
                let x = para.line_x(ctx.x, ctx.w, l.width, self.marker.is_some());
                self.line(&para.glyphs, *l, x, size, lh);
            }
            idx += take;
            if idx < lines.len() {
                self.next_page();
            }
        }
    }

    fn line(&mut self, g: &[Glyph], l: Line, x: f32, size: f32, lh: f32) {
        let base = self.y + lh * 0.5 + size * 0.33;
        let glyphs: Vec<Glyph> = visual(g.get(l.start..l.end).unwrap_or_default());
        if let Some((m, mx)) = self.marker.take() {
            self.page().ops.push(Op::Text {
                x: mx,
                y: base,
                glyphs: m,
            });
        }
        self.cell_line(x, base, size, glyphs);
        self.y += lh;
    }

    /// Draws one line of glyphs at `x` on baseline `base`, with link areas.
    pub fn cell_line(&mut self, x: f32, base: f32, size: f32, glyphs: Vec<Glyph>) {
        let mut cx = x;
        let mut i = 0;
        while let Some(gl) = glyphs.get(i) {
            if gl.link == NO_LINK {
                cx += gl.adv;
                i += 1;
                continue;
            }
            let start = cx;
            let link = gl.link;
            while let Some(n) = glyphs.get(i).filter(|n| n.link == link) {
                cx += n.adv;
                i += 1;
            }
            let page = self.page();
            page.ops.push(Op::Link {
                x: start,
                y: base - size * 0.85,
                w: cx - start,
                h: size * 1.2,
                link,
            });
            page.ops.push(Op::Rect {
                x: start,
                y: base + size * 0.12,
                w: cx - start,
                h: 0.0,
                fill: None,
                stroke: Some((super::page::LINK_RGB, 0.5)),
            });
        }
        self.page().ops.push(Op::Text { x, y: base, glyphs });
    }

    /// Adds "n / total" under every page and returns all pages.
    pub fn finish(mut self) -> Vec<Page> {
        self.close_decors(false);
        let old = std::mem::replace(&mut self.cur, Page::new(false));
        self.done.push(old);
        let mut pages = std::mem::take(&mut self.done);
        let total = pages.len();
        for (n, p) in pages.iter_mut().enumerate() {
            let spans = vec![Span {
                text: format!("{} / {}", n + 1, total),
                bold: false,
                italic: false,
                mono: false,
                sup: false,
                strike: false,
                link: NO_LINK,
            }];
            let para = self.shaper.shape(&spans, 9.0);
            let w: f32 = para.glyphs.iter().map(|g| g.adv).sum();
            p.ops.push(Op::Text {
                x: (p.w - w) / 2.0,
                y: p.h - MARGIN / 2.0 + 3.0,
                glyphs: para.glyphs,
            });
        }
        pages
    }
}
