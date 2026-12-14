//! The text of a PDF as a document: glyphs are collected page by page with
//! their positions, ordered into lines, regrouped into paragraphs and
//! headings, and running headers and footers are dropped.
//!
//! This is best effort. PDFs hold positioned glyphs, not paragraphs, so the
//! structure is guessed from spacing and font sizes. Columns and tables are
//! read as lines of text.

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::hayro_syntax::page::Page;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::kurbo::{Affine, BezPath, Rect, Shape};

use super::doc::{Block, Document, Inline, Picture};
use super::pdf_images::Sink;
use crate::protocol::WorkerError;

/// Most glyphs kept from one page.
const MAX_GLYPHS: usize = 1_000_000;
/// Most characters of text kept from one PDF.
const MAX_CHARS: usize = 64 << 20;
/// Outlines are drawn on a grid of this many units to the em.
const UNITS_PER_EM: f64 = 1000.0;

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

/// A line of text.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    text: String,
    left: f32,
    right: f32,
    y: f32,
    size: f32,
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
    clusters.into_iter().filter_map(line).collect()
}

fn line(mut c: Vec<Piece>) -> Option<Line> {
    c.sort_by(|p, q| p.x.total_cmp(&q.x));
    let size = c.iter().map(|p| p.size).fold(0.0, f32::max);
    let y = c.iter().map(|p| p.y).sum::<f32>() / c.len() as f32;
    let left = c.first()?.x;
    let mut right = left;
    let mut text = String::new();
    let mut last_right: Option<f32> = None;
    for p in &c {
        if let Some(r) = last_right {
            // Overlapping glyphs (bold drawn twice) are only counted once.
            if p.x < r - p.size * 0.3 && text.ends_with(p.text.as_str()) && p.x < r - p.size * 0.5 {
                continue;
            }
            let gap = p.x - r;
            // The gap is measured from the drawn shape, not the advance, so
            // glyphs like "1" leave some room of their own.
            let em = p.size.max(1.0);
            let tight = p.text.starts_with(['.', ',', ';', ':', ')', '!', '?', '%']);
            let wide = gap > em * if tight { 0.4 } else { 0.22 };
            if wide && !text.ends_with(' ') && !p.text.starts_with(' ') {
                text.push(' ');
            }
        }
        text.push_str(&p.text);
        last_right = Some(p.right.max(p.x));
        right = right.max(p.right);
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(Line {
        text,
        left,
        right,
        y,
        size,
    })
}

/// One page's lines and its height.
struct PageText {
    lines: Vec<Line>,
    height: f32,
    pics: Vec<Picture>,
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

/// Whether a paragraph so far ended a sentence.
fn ends_sentence(s: &str) -> bool {
    s.trim_end()
        .ends_with(['.', '!', '?', ':', ';', '\u{201d}', '"', '\u{2026}'])
}

/// Appends a line to a paragraph, joining words split by a hyphen.
fn join(para: &mut String, line: &str) {
    if para.ends_with('-')
        && para.chars().rev().nth(1).is_some_and(char::is_alphabetic)
        && line.chars().next().is_some_and(char::is_lowercase)
    {
        para.pop();
    } else if !para.is_empty() {
        para.push(' ');
    }
    para.push_str(line);
}

/// A paragraph being built.
struct Draft {
    text: String,
    size: f32,
    lines: usize,
    /// First and last page its lines come from.
    first: usize,
    last: usize,
}

fn starts_item(s: &str) -> bool {
    let t = s.trim_start();
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits)
        && let Some(rest) = t.get(digits..)
        && rest.starts_with(['.', ')'])
        && rest.get(1..).is_some_and(|r| r.starts_with(' '))
    {
        return true;
    }
    t.starts_with([
        '\u{2022}', '\u{25cf}', '\u{25aa}', '\u{2013}', '\u{2014}', '*',
    ])
}

/// Groups the lines of all pages into drafts.
fn paragraphs(pages: &[PageText]) -> Vec<Draft> {
    let mut out: Vec<Draft> = Vec::new();
    for (n, page) in pages.iter().enumerate() {
        let (min_left, max_right) = page.lines.iter().fold((f32::MAX, 0.0f32), |(l, r), x| {
            (l.min(x.left), r.max(x.right))
        });
        let width = (max_right - min_left).max(1.0);
        let mut prev: Option<&Line> = None;
        let mut first_on_page = true;
        for l in &page.lines {
            let new = match (prev, out.last()) {
                (Some(p), Some(d)) => {
                    let step = l.y - p.y;
                    let size = p.size.max(l.size);
                    let bigger = (l.size - p.size).abs() > p.size.max(l.size) * 0.12;
                    let short = p.right - p.left < width * 0.6 && d.lines >= 1;
                    let indent = l.left > p.left + size * 1.2 && l.left < p.left + size * 6.0;
                    step > size * 1.65
                        || step < -size * 0.5
                        || bigger
                        || short
                        || indent
                        || starts_item(&l.text)
                }
                (None, Some(d)) if first_on_page => {
                    // A paragraph may run across a page break.
                    !(!ends_sentence(&d.text)
                        && l.text.chars().next().is_some_and(char::is_lowercase)
                        && (l.size - d.size).abs() < d.size * 0.12)
                }
                _ => true,
            };
            first_on_page = false;
            if new {
                out.push(Draft {
                    text: l.text.clone(),
                    size: l.size,
                    lines: 1,
                    first: n,
                    last: n,
                });
            } else if let Some(d) = out.last_mut() {
                join(&mut d.text, &l.text);
                d.lines += 1;
                d.last = n;
            }
            prev = Some(l);
        }
    }
    out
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
    let body = body_size(&texts);
    let drafts: Vec<Draft> = paragraphs(&texts)
        .into_iter()
        .filter(|d| !d.text.trim().is_empty())
        .collect();
    // A page's pictures follow its text: after the last paragraph that
    // touches the page and before the next page's first one.
    let mut pics: Vec<std::vec::IntoIter<Picture>> = texts
        .iter_mut()
        .map(|t| std::mem::take(&mut t.pics).into_iter())
        .collect();
    let mut next_page = 0usize;
    let mut blocks = Vec::new();
    let mut flush = |upto: usize, blocks: &mut Vec<Block>| {
        while next_page < upto.min(count) {
            let page = pics.get_mut(next_page).into_iter().flatten();
            blocks.extend(page.map(Block::Image));
            next_page += 1;
        }
    };
    flush(drafts.first().map_or(count, |d| d.first), &mut blocks);
    for (i, d) in drafts.iter().enumerate() {
        blocks.push(block(d, body));
        flush(drafts.get(i + 1).map_or(count, |n| n.first), &mut blocks);
    }
    Ok(Document {
        title: title.to_owned(),
        blocks,
    })
}

fn block(d: &Draft, body: f32) -> Block {
    let ratio = d.size / body;
    let heading = ratio >= 1.15 && d.lines <= 3 && d.text.chars().count() <= 160;
    let text = vec![Inline::Text(d.text.clone())];
    if heading {
        let level = if ratio >= 1.7 {
            1
        } else if ratio >= 1.35 {
            2
        } else {
            3
        };
        Block::Heading(level, text)
    } else {
        Block::Paragraph(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::doc::{Block, Inline};

    const MULTI: &[u8] = include_bytes!("../../tests/fixtures/multipage.pdf");

    fn texts(doc: &Document) -> Vec<(String, &'static str)> {
        doc.blocks
            .iter()
            .map(|b| match b {
                Block::Heading(_, i) | Block::Paragraph(i) => {
                    let t = match i.first() {
                        Some(Inline::Text(t)) => t.clone(),
                        _ => String::new(),
                    };
                    (
                        t,
                        if matches!(b, Block::Heading(..)) {
                            "h"
                        } else {
                            "p"
                        },
                    )
                }
                _ => (String::new(), "?"),
            })
            .collect()
    }

    #[test]
    fn reading_order_paragraphs_and_headings() {
        let pdf = super::super::pdf::open(MULTI.to_vec()).unwrap();
        let doc = document(&pdf, "T", |_| {}).unwrap();
        let t = texts(&doc);
        assert_eq!(t.iter().filter(|(_, k)| *k == "h").count(), 5, "{t:#?}");
        assert_eq!(t.iter().filter(|(_, k)| *k == "p").count(), 12, "{t:#?}");
        assert_eq!(t[0], ("Fidelity Sample Report".to_owned(), "h"));
        assert_eq!(t[1], ("Section 1 overview".to_owned(), "h"));
        assert!(
            t[2].0
                .starts_with("CONVERTINO-PDF-MARKER-P1. The quick brown fox"),
            "{}",
            t[2].0
        );
        assert!(t[2].0.contains("some café style accents"), "{}", t[2].0);
        assert!(
            t.iter()
                .all(|(s, _)| !s.contains("Fidelity Report") && !s.starts_with("Page ")),
            "running header and page numbers are dropped"
        );
        // Markers come in page order.
        let marks: Vec<_> = t
            .iter()
            .filter_map(|(s, _)| s.strip_prefix("CONVERTINO-PDF-MARKER-P"))
            .map(|s| s.chars().next().unwrap())
            .collect();
        assert_eq!(marks, ['1', '2', '3', '4']);
    }

    #[test]
    fn mutated_files_never_panic() {
        // A cheap fuzz: flip bytes and cut the file at many places.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..60 {
            let mut data = MULTI.to_vec();
            for _ in 0..(1 + round % 8) {
                let i = (next() as usize) % data.len();
                data[i] = next() as u8;
            }
            if round % 5 == 0 {
                data.truncate((next() as usize) % data.len());
            }
            if let Ok(pdf) = super::super::pdf::open(data) {
                let _ = document(&pdf, "T", |_| {});
                let page = pdf.pages().first().map(|p| {
                    super::super::pdf::render_page(
                        p,
                        &hayro::RenderCache::new(),
                        &InterpreterSettings::default(),
                        0.2,
                    )
                });
                drop(page);
            }
        }
    }
}
