//! The text of a PDF as a document: glyphs are collected page by page with
//! their positions and ordered into lines of cells (text split at wide
//! gaps). Footnote markers join the line they are raised above, text in
//! scripts without spaces (Chinese, Japanese) gets none, right-to-left runs
//! are put back in reading order, and running headers, footers and page
//! numbers are dropped. [`super::pdf_structure`] then finds paragraphs,
//! headings, lists and tables.
//!
//! This is best effort. PDFs hold positioned glyphs, not paragraphs, so the
//! structure is guessed from spacing and font sizes. Pages set in several
//! columns are read line by line across the page.

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::hayro_syntax::page::Page;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::kurbo::{Affine, BezPath, Rect, Shape};

use super::doc::{Document, Picture};
use super::pdf_images::Sink;
use super::pdf_structure::{Builder, Draft, paragraphs};
use crate::protocol::WorkerError;

/// Most glyphs kept from one page.
const MAX_GLYPHS: usize = 1_000_000;
/// Most characters of text kept from one PDF.
const MAX_CHARS: usize = 64 << 20;
/// Outlines are drawn on a grid of this many units to the em.
const UNITS_PER_EM: f64 = 1000.0;
/// A gap wider than this many ems splits a line into cells.
const CELL_GAP: f32 = 0.8;

/// One character on a page, in points with y growing downwards.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    text: String,
    x: f32,
    /// Right edge of the drawn shape, or an estimate.
    right: f32,
    y: f32,
    size: f32,
}

/// Collects the text a page draws.
struct Collector<'s> {
    pieces: Vec<Piece>,
    pics: &'s mut Sink,
}

impl<'a> Device<'a> for Collector<'_> {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.pics.add(&image, &props);
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for g in run.glyphs() {
            if self.pieces.len() >= MAX_GLYPHS {
                return;
            }
            let Some(uni) = g.as_unicode() else { continue };
            let text = match uni {
                hayro::hayro_interpret::hayro_cmap::BfString::Char(c) => c.to_string(),
                hayro::hayro_interpret::hayro_cmap::BfString::String(s) => s,
            };
            let text: String = text
                .chars()
                .map(|c| match c {
                    c if c.is_whitespace() => ' ',
                    // Bullets from the Symbol and Wingdings fonts.
                    '\u{f0b7}' | '\u{f0a7}' | '\u{f076}' | '\u{f0d8}' => '\u{2022}',
                    c => c,
                })
                .filter(|c| !c.is_control())
                .collect();
            if text.is_empty() {
                continue;
            }
            let m = props.transform * g.transform();
            let [_, _, c, d, e, f] = m.as_coeffs();
            let size = (c.hypot(d) * UNITS_PER_EM) as f32;
            if !size.is_finite() || size < 0.5 || !(e.is_finite() && f.is_finite()) {
                continue;
            }
            let width = glyph_width(g, &m);
            self.pieces.push(Piece {
                text,
                x: e as f32,
                right: (e + width) as f32,
                y: f as f32,
                size,
            });
        }
    }
}

/// How far a glyph reaches to the right of its origin, in points.
fn glyph_width(g: &hayro::hayro_interpret::font::PositionedGlyph<'_>, m: &Affine) -> f64 {
    let [a, ..] = m.as_coeffs();
    match &**g {
        Glyph::Outline(o) => {
            let bbox = o.outline().bounding_box();
            if bbox.width() > 0.0 {
                bbox.x1.max(0.0) * a.abs()
            } else {
                0.0
            }
        }
        Glyph::Type3(t) => f64::from(t.advance_width().unwrap_or(0.0)) * a.abs(),
    }
}

/// A run of a line's text between two wide gaps (a table cell, or all of
/// an ordinary line).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cell {
    pub text: String,
    pub left: f32,
    pub right: f32,
}

/// A line of text.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    /// All its cells, joined by spaces.
    pub text: String,
    pub left: f32,
    pub right: f32,
    pub y: f32,
    pub size: f32,
    pub cells: Vec<Cell>,
}

/// Orders pieces into lines (top to bottom), each left to right, with a
/// space wherever the gap between two characters is wide enough.
fn lines(mut pieces: Vec<Piece>) -> Vec<Line> {
    pieces.sort_by(|p, q| p.y.total_cmp(&q.y).then(p.x.total_cmp(&q.x)));
    // Cluster by baseline: a piece joins the open cluster if it sits within
    // a third of the font size of the cluster's first baseline.
    let mut clusters: Vec<Vec<Piece>> = Vec::new();
    for p in pieces {
        match clusters.last_mut() {
            Some(c)
                if c.first()
                    .is_some_and(|f| (p.y - f.y).abs() <= f.size.max(p.size) * 0.33) =>
            {
                c.push(p);
            }
            _ => clusters.push(vec![p]),
        }
    }
    merge_markers(&mut clusters);
    clusters.into_iter().filter_map(line).collect()
}

/// The largest size, mean baseline and horizontal extent of a cluster.
fn extent(c: &[Piece]) -> (f32, f32, f32, f32) {
    let size = c.iter().map(|p| p.size).fold(0.0, f32::max);
    let y = c.iter().map(|p| p.y).sum::<f32>() / c.len().max(1) as f32;
    let left = c.iter().map(|p| p.x).fold(f32::MAX, f32::min);
    let right = c.iter().map(|p| p.right.max(p.x)).fold(f32::MIN, f32::max);
    (size, y, left, right)
}

/// Footnote markers and other small raised or lowered text sit off the
/// baseline, so they form a cluster of their own. Each such tiny cluster
/// joins the line it belongs to; raised digits become superscript digits
/// and lowered ones subscript digits.
fn merge_markers(clusters: &mut Vec<Vec<Piece>>) {
    let mut i = 0;
    while i < clusters.len() {
        let Some(c) = clusters.get(i) else { break };
        let chars: usize = c.iter().map(|p| p.text.chars().count()).sum();
        let (size, y, left, right) = extent(c);
        let host = [i + 1, i.wrapping_sub(1)].into_iter().find(|&j| {
            clusters.get(j).is_some_and(|h| {
                let (hs, hy, hl, hr) = extent(h);
                chars <= 3
                    && size <= hs * 0.85
                    && (y - hy).abs() <= hs * 0.75
                    && left >= hl - hs
                    && right <= hr + hs * 2.0
            })
        });
        let Some(j) = host else {
            i += 1;
            continue;
        };
        let host_y = clusters.get(j).map_or(y, |h| extent(h).1);
        let raised = y < host_y;
        let moved: Vec<Piece> = clusters
            .remove(i)
            .into_iter()
            .map(|mut p| {
                p.text = p.text.chars().map(|ch| script_digit(ch, raised)).collect();
                p.y = host_y;
                p
            })
            .collect();
        let j = if j > i { j - 1 } else { j };
        if let Some(h) = clusters.get_mut(j) {
            h.extend(moved);
        }
        // Clusters before `i` are unchanged; look at the new one at `i`.
    }
}

/// A digit as a superscript (`raised`) or subscript digit.
fn script_digit(c: char, raised: bool) -> char {
    const SUP: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    const SUB: [char; 10] = ['₀', '₁', '₂', '₃', '₄', '₅', '₆', '₇', '₈', '₉'];
    match c.to_digit(10) {
        Some(d) => {
            let table = if raised { SUP } else { SUB };
            table.get(d as usize).copied().unwrap_or(c)
        }
        None => c,
    }
}

/// Scripts written without spaces between words.
fn spaceless(c: char) -> bool {
    matches!(c,
        '\u{2E80}'..='\u{2FDF}'   // CJK radicals
        | '\u{3000}'..='\u{30FF}' // CJK punctuation, Hiragana, Katakana
        | '\u{3400}'..='\u{4DBF}' // CJK extension A
        | '\u{4E00}'..='\u{9FFF}' // CJK ideographs
        | '\u{F900}'..='\u{FAFF}' // CJK compatibility ideographs
        | '\u{FF00}'..='\u{FFEF}' // full-width forms
        | '\u{0E00}'..='\u{0E7F}' // Thai
        | '\u{20000}'..='\u{2FFFF}')
}

/// Strong right-to-left letters (Hebrew, Arabic and their forms).
fn rtl(c: char) -> bool {
    matches!(c,
        '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

/// PDFs place right-to-left text in visual order, so read left to right it
/// comes out backwards. Each run of right-to-left glyphs (with the spaces
/// between them) is turned around, glyph by glyph: a glyph that stands for
/// several letters (a ligature) already holds them in reading order.
fn fix_rtl(units: &[String]) -> String {
    let is_rtl = |u: &String| u.chars().any(rtl);
    let is_gap = |u: &String| u.chars().all(|c| c == ' ' || is_mark(c));
    let mut out = String::new();
    let mut i = 0;
    while let Some(u) = units.get(i) {
        if !is_rtl(u) {
            out.push_str(u);
            i += 1;
            continue;
        }
        // The run ends at the last RTL glyph before a non-RTL, non-space one.
        let mut end = i;
        let mut j = i;
        while let Some(v) = units.get(j) {
            if is_rtl(v) {
                end = j;
            } else if !is_gap(v) {
                break;
            }
            j += 1;
        }
        for v in units.get(i..=end).into_iter().flatten().rev() {
            out.push_str(v);
        }
        i = end + 1;
    }
    out
}

/// Combining marks (Arabic vowel signs and the like).
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{065F}' | '\u{0670}')
}

fn line(mut c: Vec<Piece>) -> Option<Line> {
    c.sort_by(|p, q| p.x.total_cmp(&q.x));
    let size = c.iter().map(|p| p.size).fold(0.0, f32::max);
    // The baseline of the line's own text, not of raised markers.
    let main: Vec<&Piece> = c.iter().filter(|p| p.size >= size * 0.85).collect();
    let y = main.iter().map(|p| p.y).sum::<f32>() / main.len().max(1) as f32;
    let mut cells: Vec<Cell> = Vec::new();
    // Each cell's text as drawn units (one glyph's text, or an added
    // space), so right-to-left runs can be turned around glyph by glyph.
    let mut units: Vec<Vec<String>> = vec![Vec::new()];
    let mut cur = Cell {
        text: String::new(),
        left: c.first()?.x,
        right: c.first()?.x,
    };
    let mut last_right: Option<f32> = None;
    for p in &c {
        if let Some(r) = last_right {
            // Overlapping glyphs (bold drawn twice) are only counted once.
            if p.x < r - p.size * 0.3
                && cur.text.ends_with(p.text.as_str())
                && p.x < r - p.size * 0.5
            {
                continue;
            }
            let gap = p.x - r;
            // The gap is measured from the drawn shape, not the advance, so
            // glyphs like "1" leave some room of their own.
            let em = p.size.max(1.0);
            let next = p.text.chars().next().unwrap_or(' ');
            let prev = cur.text.chars().next_back().unwrap_or(' ');
            if gap > em * CELL_GAP && !cur.text.trim().is_empty() {
                units.push(Vec::new());
                cells.push(std::mem::replace(
                    &mut cur,
                    Cell {
                        text: String::new(),
                        left: p.x,
                        right: p.x,
                    },
                ));
            } else {
                let tight = p.text.starts_with(['.', ',', ';', ':', ')', '!', '?', '%']);
                let limit = if tight {
                    0.4
                } else if rtl(prev) && rtl(next) {
                    0.35
                } else {
                    0.22
                };
                let joined = spaceless(prev) && spaceless(next);
                if gap > em * limit
                    && !joined
                    && !cur.text.ends_with(' ')
                    && !p.text.starts_with(' ')
                {
                    cur.text.push(' ');
                    if let Some(u) = units.last_mut() {
                        u.push(" ".to_owned());
                    }
                }
            }
        }
        cur.text.push_str(&p.text);
        if let Some(u) = units.last_mut() {
            u.push(p.text.clone());
        }
        cur.right = cur.right.max(p.right.max(p.x));
        last_right = Some(p.right.max(p.x));
    }
    cells.push(cur);
    let cells: Vec<Cell> = cells
        .into_iter()
        .zip(units)
        .map(|(mut k, u)| {
            k.text = fix_rtl(&u).split_whitespace().collect::<Vec<_>>().join(" ");
            k
        })
        .filter(|k| !k.text.is_empty())
        .collect();
    let text = cells
        .iter()
        .map(|k| k.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    (!text.is_empty()).then_some(Line {
        text,
        left: cells.first()?.left,
        right: cells.iter().map(|k| k.right).fold(f32::MIN, f32::max),
        y,
        size,
        cells,
    })
}

/// One page's lines, its height and its pictures with their top edges.
pub(super) struct PageText {
    pub lines: Vec<Line>,
    pub height: f32,
    pub pics: Vec<(f32, Picture)>,
}

fn page_text<'a>(page: &Page<'a>, cache: &InterpreterCache<'a>, sink: &mut Sink) -> PageText {
    let (w, h) = page.render_dimensions();
    let mut ctx = Context::new(
        page.initial_transform(true).to_kurbo(),
        Rect::new(0.0, 0.0, f64::from(w), f64::from(h)),
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut dev = Collector {
        pieces: Vec::new(),
        pics: sink,
    };
    interpret_page(page, &mut ctx, &mut dev);
    let pieces = dev.pieces;
    PageText {
        lines: lines(pieces),
        height: h,
        pics: sink.take_page(),
    }
}

/// A line's text with digits blanked, to recognise page numbers and running
/// titles that differ only in the number.
fn shape(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect()
}

/// Removes lines at the top or bottom edge that repeat on most pages.
fn drop_running(pages: &mut [PageText]) {
    if pages.len() < 3 {
        return;
    }
    let edge = |l: &Line, h: f32| l.y < h * 0.09 || l.y > h * 0.91;
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for p in pages.iter() {
        let mut seen = std::collections::HashSet::new();
        for l in p.lines.iter().filter(|l| edge(l, p.height)) {
            if seen.insert(shape(&l.text)) {
                *counts.entry(shape(&l.text)).or_default() += 1;
            }
        }
    }
    let need = pages.len() / 2 + 1;
    for p in pages.iter_mut() {
        let h = p.height;
        p.lines
            .retain(|l| !(edge(l, h) && counts.get(&shape(&l.text)).is_some_and(|n| *n >= need)));
    }
}

/// Whether a line is a page number: "7", "7 / 12", "- 7 -", "Page 7 of 12".
fn page_number(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    let t = t
        .strip_prefix("page")
        .or_else(|| t.strip_prefix("p."))
        .unwrap_or(&t)
        .trim();
    let t = t.trim_matches(|c: char| matches!(c, '-' | '\u{2013}' | '\u{2014}' | ' '));
    let mut parts = t.split('/').flat_map(|p| p.split(" of "));
    let num = |p: &str| {
        let p = p.trim();
        (1..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit())
    };
    let first = parts.next().is_some_and(num);
    let rest: Vec<&str> = parts.collect();
    first && rest.len() <= 1 && rest.iter().all(|p| num(p))
}

/// Removes page numbers at the top or bottom edge of every page.
fn drop_page_numbers(pages: &mut [PageText]) {
    for p in pages.iter_mut() {
        let h = p.height;
        let last = p.lines.len().saturating_sub(1);
        let mut n = 0;
        p.lines.retain(|l| {
            let outer = n == 0 || n == last;
            n += 1;
            !(outer && (l.y < h * 0.09 || l.y > h * 0.91) && page_number(&l.text))
        });
    }
}

/// The font size most characters use: the body text.
fn body_size(pages: &[PageText]) -> f32 {
    let mut tally: std::collections::BTreeMap<i32, usize> = std::collections::BTreeMap::new();
    for l in pages.iter().flat_map(|p| &p.lines) {
        *tally.entry((l.size * 2.0).round() as i32).or_default() += l.text.chars().count();
    }
    tally
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map_or(10.0, |(s, _)| s as f32 / 2.0)
        .max(1.0)
}

/// The document for a PDF.
pub(crate) fn document(
    pdf: &Pdf,
    title: &str,
    mut progress: impl FnMut(f32),
) -> Result<Document, WorkerError> {
    let pages = pdf.pages();
    let count = pages.len();
    let cache = InterpreterCache::new();
    let mut sink = Sink::default();
    let mut texts = Vec::with_capacity(count);
    let mut chars = 0usize;
    for (i, page) in pages.iter().enumerate() {
        let t = page_text(page, &cache, &mut sink);
        chars += t.lines.iter().map(|l| l.text.len()).sum::<usize>();
        if chars > MAX_CHARS {
            return Err(WorkerError::TooLarge);
        }
        texts.push(t);
        progress((i + 1) as f32 / count as f32);
    }
    drop_running(&mut texts);
    drop_page_numbers(&mut texts);
    let body = body_size(&texts);
    let drafts: Vec<Draft> = paragraphs(&texts)
        .into_iter()
        .filter(|d| !d.text.trim().is_empty())
        .collect();
    // Pictures go where they sit: before the first paragraph of their page
    // that starts below their top edge, or after the page's text.
    let mut pics: Vec<std::collections::VecDeque<(f32, Picture)>> = texts
        .iter_mut()
        .map(|t| {
            let mut v = std::mem::take(&mut t.pics);
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v.into()
        })
        .collect();
    let mut out = Builder::new(&drafts, body);
    for d in &drafts {
        for (n, page) in pics.iter_mut().enumerate().take(d.first + 1) {
            while page
                .front()
                .is_some_and(|(top, _)| n < d.first || *top < d.y)
            {
                if let Some((_, p)) = page.pop_front() {
                    out.picture(p);
                }
            }
        }
        out.draft(d);
    }
    for (_, p) in pics.into_iter().flatten() {
        out.picture(p);
    }
    Ok(Document {
        title: title.to_owned(),
        blocks: out.finish(),
    })
}

#[cfg(test)]
#[path = "pdf_text_tests.rs"]
mod tests;
