//! From lines of PDF text to document structure: paragraphs, headings
//! ranked by size, bulleted and numbered lists (nested by indent), tables
//! found from aligned columns, and pictures placed where they sit on the
//! page.
//!
//! All of this is a guess from positions and sizes; every rule errs towards
//! plain paragraphs, which lose nothing.

use super::doc::{Block, Inline, Picture};
use super::pdf_text::{Line, PageText};

/// Most columns a table found on a page may have.
const MAX_COLUMNS: usize = 16;
/// Deepest list nesting kept.
const MAX_LIST_DEPTH: usize = 8;

/// A paragraph, heading or table being built.
#[derive(Debug)]
pub(super) struct Draft {
    pub text: String,
    pub size: f32,
    pub lines: usize,
    /// First and last page its lines come from.
    pub first: usize,
    pub last: usize,
    /// Left edge and baseline of its first line.
    pub left: f32,
    pub y: f32,
    /// Cell texts, header first, when the draft is a table.
    pub table: Option<Vec<Vec<String>>>,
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

/// Bullets that mark a list item even with no space after them.
const BULLETS: &[char] = &[
    '\u{2022}', '\u{25cf}', '\u{25aa}', '\u{25e6}', '\u{25a0}', '\u{2023}', '\u{25cb}', '\u{25ba}',
    '\u{2043}', '\u{00b7}',
];
/// Characters that mark a list item when a space follows.
const DASHES: &[char] = &['-', '*', '\u{2013}'];

/// A list item's marker: whether it is numbered, its number, and the text
/// after it.
pub(super) fn item_marker(s: &str) -> Option<(bool, u32, &str)> {
    let t = s.trim_start();
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits)
        && let (Some(num), Some(rest)) = (t.get(..digits), t.get(digits..))
        && rest.starts_with(['.', ')'])
        && let Some(after) = rest.get(1..)
        && after.starts_with(' ')
    {
        let n = num.parse().ok()?;
        return Some((true, n, after.trim_start()));
    }
    let c = t.chars().next()?;
    let rest = t.get(c.len_utf8()..)?;
    if BULLETS.contains(&c) || (DASHES.contains(&c) && rest.starts_with(' ')) {
        let rest = rest.trim_start();
        return (!rest.is_empty()).then_some((false, 1, rest));
    }
    None
}

/// Whether a line starts a new item, so it never joins the paragraph above.
fn starts_item(s: &str) -> bool {
    item_marker(s).is_some() || s.trim_start().starts_with('\u{2014}')
}

/// Groups the lines of all pages into drafts.
pub(super) fn paragraphs(pages: &[PageText]) -> Vec<Draft> {
    let mut out: Vec<Draft> = Vec::new();
    for (n, page) in pages.iter().enumerate() {
        let (min_left, max_right) = page.lines.iter().fold((f32::MAX, 0.0f32), |(l, r), x| {
            (l.min(x.left), r.max(x.right))
        });
        let width = (max_right - min_left).max(1.0);
        let mut prev: Option<&Line> = None;
        let mut first_on_page = true;
        let mut i = 0;
        while let Some(l) = page.lines.get(i) {
            if let Some((rows, used)) = page.lines.get(i..).and_then(|r| table_at(r, width)) {
                out.push(Draft {
                    text: rows.iter().flatten().cloned().collect::<Vec<_>>().join(" "),
                    size: l.size,
                    lines: used,
                    first: n,
                    last: n,
                    left: l.left,
                    y: l.y,
                    table: Some(rows),
                });
                i += used;
                prev = None;
                first_on_page = false;
                continue;
            }
            let new = match (prev, out.last()) {
                (_, Some(d)) if d.table.is_some() => true,
                (Some(p), Some(d)) => {
                    let step = l.y - p.y;
                    let size = p.size.max(l.size);
                    let bigger = (l.size - p.size).abs() > p.size.max(l.size) * 0.12;
                    let short = p.right - p.left < width * 0.6 && d.lines >= 1;
                    // A list item's wrapped lines hang under its text, right
                    // of the marker; that indent does not start a paragraph.
                    let hanging = item_marker(&d.text).is_some() && l.left > d.left;
                    let indent =
                        l.left > p.left + size * 1.2 && l.left < p.left + size * 6.0 && !hanging;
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
                    left: l.left,
                    y: l.y,
                    table: None,
                });
            } else if let Some(d) = out.last_mut() {
                join(&mut d.text, &l.text);
                d.lines += 1;
                d.last = n;
            }
            prev = Some(l);
            i += 1;
        }
    }
    out
}

/// Columns: the union of the cells' horizontal extents.
fn columns(lines: &[&Line]) -> Vec<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = lines
        .iter()
        .flat_map(|l| l.cells.iter().map(|c| (c.left, c.right)))
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cols: Vec<(f32, f32)> = Vec::new();
    for (l, r) in spans {
        match cols.last_mut() {
            Some(c) if l <= c.1 => c.1 = c.1.max(r),
            _ => cols.push((l, r)),
        }
    }
    cols
}

fn column_of(cols: &[(f32, f32)], left: f32, right: f32) -> Option<usize> {
    let hits: Vec<usize> = cols
        .iter()
        .enumerate()
        .filter(|(_, c)| left <= c.1 && right >= c.0)
        .map(|(i, _)| i)
        .collect();
    match hits.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// A table starting at the first line: two or more rows of two or more
/// cells whose columns line up. Returns its rows and how many lines it used.
fn table_at(lines: &[Line], page_width: f32) -> Option<(Vec<Vec<String>>, usize)> {
    let first = lines.first()?;
    if first.cells.len() < 2 {
        return None;
    }
    // The run: rows of several cells, and wrapped cell text just below one.
    let mut run: Vec<&Line> = vec![first];
    for pair in lines.windows(2) {
        let [p, l] = pair else { break };
        let size = p.size.max(l.size);
        let step = l.y - p.y;
        let fits = if l.cells.len() >= 2 {
            step > 0.0 && step <= size * 3.0
        } else {
            step > 0.0 && step <= size * 1.5
        };
        if !fits {
            break;
        }
        run.push(l);
    }
    while run.last().is_some_and(|l| l.cells.len() < 2) {
        run.pop();
    }
    let multi: Vec<&Line> = run.iter().copied().filter(|l| l.cells.len() >= 2).collect();
    if multi.len() < 2 {
        return None;
    }
    let cols = columns(&multi);
    if !(2..=MAX_COLUMNS).contains(&cols.len()) {
        return None;
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut used = 0;
    for l in &run {
        let placed: Option<Vec<(usize, &str)>> = l
            .cells
            .iter()
            .map(|c| column_of(&cols, c.left, c.right).map(|k| (k, c.text.as_str())))
            .collect();
        let Some(placed) = placed else { break };
        if l.cells.len() >= 2 {
            let mut row = vec![String::new(); cols.len()];
            for (k, t) in placed {
                let cell = row.get_mut(k)?;
                if !cell.is_empty() {
                    // Two cells of one line in one column: not a grid.
                    return None;
                }
                cell.push_str(t);
            }
            rows.push(row);
        } else if let Some(row) = rows.last_mut() {
            for (k, t) in placed {
                let cell = row.get_mut(k)?;
                join(cell, t);
            }
        }
        used += 1;
    }
    merge_complementary(&mut rows);
    let full = rows
        .iter()
        .filter(|r| r.iter().filter(|c| !c.is_empty()).count() >= 2);
    if full.count() < 2 {
        return None;
    }
    // Prose set in columns is not a table: its cells are long and wide.
    let long = (0..cols.len())
        .filter(|&k| {
            let (n, chars) = rows
                .iter()
                .filter_map(|r| r.get(k))
                .filter(|c| !c.is_empty())
                .fold((0usize, 0usize), |(n, s), c| (n + 1, s + c.chars().count()));
            n > 0 && chars / n > 25
        })
        .count();
    let wide = cols
        .iter()
        .filter(|c| c.1 - c.0 > page_width * 0.42)
        .count();
    if long >= 2 || wide >= 2 {
        return None;
    }
    // Markers set apart from their text (a tab after "1.") make a list.
    if rows.iter().all(|r| {
        r.first()
            .is_some_and(|c| c.is_empty() || item_marker(&format!("{c} x")).is_some())
    }) {
        return None;
    }
    Some((rows, used))
}

/// Joins neighbouring columns that never both hold text in one row: a
/// left-aligned header over right-aligned numbers does not overlap them,
/// so the two look like separate columns until they are joined.
fn merge_complementary(rows: &mut [Vec<String>]) {
    let mut k = 0;
    while rows.first().is_some_and(|r| k + 1 < r.len()) {
        let apart = rows.iter().all(|r| {
            r.get(k).is_none_or(String::is_empty) || r.get(k + 1).is_none_or(String::is_empty)
        });
        if apart {
            for r in rows.iter_mut() {
                if k + 1 < r.len() {
                    let next = r.remove(k + 1);
                    if let Some(c) = r.get_mut(k) {
                        c.push_str(&next);
                    }
                }
            }
        } else {
            k += 1;
        }
    }
}

/// One list level being built.
struct Level {
    left: f32,
    ordered: bool,
    start: u32,
    items: Vec<Vec<Block>>,
}

impl Level {
    fn into_block(self) -> Block {
        Block::List {
            ordered: self.ordered,
            start: self.start,
            items: self.items,
        }
    }
}

/// Builds blocks from drafts and pictures, in reading order.
pub(super) struct Builder {
    blocks: Vec<Block>,
    stack: Vec<Level>,
    /// Heading font sizes, largest first; a heading's level is its place.
    heading_sizes: Vec<f32>,
    body: f32,
}

fn is_heading(d: &Draft, body: f32) -> bool {
    d.table.is_none() && d.size / body >= 1.15 && d.lines <= 3 && d.text.chars().count() <= 160
}

/// Rounded to half a point, so sizes that differ by rounding are one tier.
fn tier(size: f32) -> f32 {
    (size * 2.0).round() / 2.0
}

impl Builder {
    pub(super) fn new(drafts: &[Draft], body: f32) -> Self {
        let mut heading_sizes: Vec<f32> = drafts
            .iter()
            .filter(|d| is_heading(d, body))
            .map(|d| tier(d.size))
            .collect();
        heading_sizes.sort_by(|a, b| b.total_cmp(a));
        heading_sizes.dedup();
        Self {
            blocks: Vec::new(),
            stack: Vec::new(),
            heading_sizes,
            body,
        }
    }

    pub(super) fn picture(&mut self, p: Picture) {
        self.close_lists();
        self.blocks.push(Block::Image(p));
    }

    pub(super) fn draft(&mut self, d: &Draft) {
        let tol = self.body * 0.8;
        if let Some(rows) = &d.table {
            self.close_lists();
            self.blocks.push(table(rows));
            return;
        }
        if is_heading(d, self.body) {
            self.close_lists();
            let level = self
                .heading_sizes
                .iter()
                .position(|s| *s <= tier(d.size))
                .map_or(6, |i| (i + 1).min(6)) as u8;
            self.blocks
                .push(Block::Heading(level, vec![Inline::Text(d.text.clone())]));
            return;
        }
        let para = |t: &str| Block::Paragraph(vec![Inline::Text(t.to_owned())]);
        if let Some((ordered, number, rest)) = item_marker(&d.text) {
            // Out to the level this item belongs to.
            while self.stack.len() > 1 && self.stack.last().is_some_and(|l| d.left < l.left - tol) {
                self.pop_level();
            }
            let deeper = self.stack.last().is_some_and(|l| d.left > l.left + tol);
            let same_kind = self
                .stack
                .last()
                .is_some_and(|l| l.ordered == ordered && !deeper);
            if !same_kind && !deeper {
                if self.stack.len() > 1 {
                    self.pop_level();
                } else {
                    self.close_lists();
                }
            }
            if self
                .stack
                .last()
                .is_none_or(|l| d.left > l.left + tol || l.ordered != ordered)
                && self.stack.len() < MAX_LIST_DEPTH
            {
                self.stack.push(Level {
                    left: d.left,
                    ordered,
                    start: number,
                    items: Vec::new(),
                });
            }
            if let Some(l) = self.stack.last_mut() {
                l.items.push(vec![para(rest)]);
            }
            return;
        }
        // Indented text right after an item continues it.
        if let Some(l) = self.stack.last_mut()
            && d.left > l.left + tol
            && let Some(item) = l.items.last_mut()
        {
            item.push(para(&d.text));
            return;
        }
        self.close_lists();
        self.blocks.push(para(&d.text));
    }

    /// Ends the innermost list, putting it inside its parent's last item.
    fn pop_level(&mut self) {
        let Some(done) = self.stack.pop() else { return };
        let block = done.into_block();
        match self.stack.last_mut().and_then(|p| p.items.last_mut()) {
            Some(item) => item.push(block),
            None => self.blocks.push(block),
        }
    }

    fn close_lists(&mut self) {
        while !self.stack.is_empty() {
            self.pop_level();
        }
    }

    pub(super) fn finish(mut self) -> Vec<Block> {
        self.close_lists();
        self.blocks
    }
}

fn table(rows: &[Vec<String>]) -> Block {
    let cells = |r: &Vec<String>| -> Vec<Vec<Inline>> {
        r.iter()
            .map(|c| {
                if c.is_empty() {
                    Vec::new()
                } else {
                    vec![Inline::Text(c.clone())]
                }
            })
            .collect()
    };
    let mut it = rows.iter();
    let header = it.next().map(cells).unwrap_or_default();
    Block::Table {
        header,
        rows: it.map(cells).collect(),
        align: Vec::new(),
        spans: Vec::new(),
    }
}

#[cfg(test)]
#[path = "pdf_structure_tests.rs"]
mod tests;
