//! Tables: column widths from the content, wrapped cells, a header row
//! repeated on every page, and rows that only split when one is taller
//! than a page.

use super::align::column_aligns;
use super::layout::{Ctx, Layouter};
use super::page::{MARGIN, Op};
use super::text::{Line, Para, break_lines, min_width, natural_width, visual};
use crate::worker::doc::{Align, Inlines, Slot, Span, SpanMap};

/// Horizontal and vertical padding inside a cell.
const HPAD: f32 = 4.0;
const VPAD: f32 = 3.0;
/// Rows read to size the columns.
const SAMPLE_ROWS: usize = 400;
const LINE: [f32; 3] = [0.62, 0.64, 0.68];
const HEAD_BG: [f32; 3] = [0.9, 0.92, 0.95];

/// Widths of columns (including padding) for the measured content.
/// `natural` and `min` hold content widths without padding.
pub fn column_widths(natural: &[f32], min: &[f32], avail: f32) -> Vec<f32> {
    let pad = 2.0 * HPAD;
    let nat: Vec<f32> = natural.iter().map(|w| w.max(12.0) + pad).collect();
    let mn: Vec<f32> = min
        .iter()
        .zip(&nat)
        .map(|(m, n)| (m + pad).min(*n))
        .collect();
    let (sn, sm) = (nat.iter().sum::<f32>(), mn.iter().sum::<f32>());
    if sn <= avail {
        return nat;
    }
    if sm <= avail {
        let extra = avail - sm;
        let weight: f32 = nat.iter().zip(&mn).map(|(n, m)| n - m).sum();
        return nat
            .iter()
            .zip(&mn)
            .map(|(n, m)| m + extra * (n - m) / weight.max(0.001))
            .collect();
    }
    mn.iter().map(|m| m * avail / sm.max(0.001)).collect()
}

/// A laid-out row: each cell's shaped text and lines.
struct Row {
    cells: Vec<(Para, Vec<Line>)>,
    header: bool,
    aligns: Vec<Align>,
    /// Columns each cell covers; 0 for a cell covered by the one before.
    cols: Vec<usize>,
}

impl Row {
    fn height(&self, lh: f32) -> f32 {
        self.lines() as f32 * lh + 2.0 * VPAD
    }

    fn lines(&self) -> usize {
        self.cells
            .iter()
            .map(|c| c.1.len())
            .max()
            .unwrap_or(1)
            .max(1)
    }
}

impl Layouter<'_, '_> {
    fn shape_row(&mut self, cells: &[Inlines], cols: usize, header: bool, size: f32) -> Vec<Para> {
        (0..cols)
            .map(|c| {
                let spans = cells
                    .get(c)
                    .map(|i| self.spans_of(i, header, false))
                    .unwrap_or_default();
                self.shaper.shape(&spans, size)
            })
            .collect()
    }

    fn wrap_row(
        paras: Vec<Para>,
        widths: &[f32],
        header: bool,
        aligns: &[Align],
        cols: Vec<usize>,
    ) -> Row {
        let cells = paras
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let n = cols.get(i).copied().unwrap_or(1);
                let w: f32 = widths.iter().skip(i).take(n).sum();
                let lines = break_lines(&p.glyphs, (w - 2.0 * HPAD).max(4.0));
                (p, lines)
            })
            .collect();
        Row {
            cells,
            header,
            aligns: aligns.to_vec(),
            cols,
        }
    }

    /// Columns each cell of table row `n` covers (0 when covered).
    fn row_cols(map: &SpanMap, n: usize, cols: usize) -> Vec<usize> {
        (0..cols)
            .map(|c| match map.at(n, c) {
                Slot::Origin(cs, _) => usize::from(cs),
                Slot::Covered(_, dc) if dc > 0 => 0,
                _ => 1,
            })
            .collect()
    }

    pub fn table(
        &mut self,
        header: &[Inlines],
        rows: &[Vec<Inlines>],
        align: &[Align],
        spans: &[Span],
        ctx: Ctx,
        depth: usize,
    ) {
        let cols = rows
            .iter()
            .map(Vec::len)
            .chain([header.len()])
            .max()
            .unwrap_or(0);
        if cols == 0 {
            return;
        }
        let aligns = column_aligns(align, rows, cols);
        let map = SpanMap::new(spans, rows.len() + 1, cols);
        let size = if cols > 7 {
            8.0
        } else if cols > 4 {
            8.8
        } else {
            9.5
        };
        let lh = size * 1.3;
        // Measure the header and the first rows.
        let mut natural = vec![0f32; cols];
        let mut min = vec![0f32; cols];
        let head = self.shape_row(header, cols, true, size);
        let measured: Vec<Vec<Para>> = rows
            .iter()
            .take(SAMPLE_ROWS)
            .map(|r| self.shape_row(r, cols, false, size))
            .collect();
        // Merged cells: what they need beyond their columns is shared out.
        let mut wide: Vec<(usize, usize, f32, f32)> = Vec::new();
        for (r, paras) in std::iter::once(&head).chain(measured.iter()).enumerate() {
            for (i, para) in paras.iter().enumerate() {
                let cs = map.cols_at(r, i);
                if matches!(map.at(r, i), Slot::Covered(..)) {
                    continue;
                }
                let (nw, mw) = (natural_width(&para.glyphs), min_width(&para.glyphs));
                if cs > 1 {
                    wide.push((i, cs, nw, mw));
                } else if let (Some(n), Some(m)) = (natural.get_mut(i), min.get_mut(i)) {
                    *n = n.max(nw);
                    *m = m.max(mw);
                }
            }
        }
        let pad = 2.0 * HPAD;
        for (i, cs, nw, mw) in wide {
            for (target, need) in [(&mut natural, nw), (&mut min, mw)] {
                let have: f32 = target
                    .iter()
                    .skip(i)
                    .take(cs)
                    .map(|w| w.max(12.0) + pad)
                    .sum();
                let more = (need + pad - have).max(0.0) / cs as f32;
                for w in target.iter_mut().skip(i).take(cs) {
                    *w = w.max(12.0) + more;
                }
            }
        }
        let mut avail = ctx.w;
        let want_wide = depth == 0 && cols >= 5 && {
            let total: f32 = natural.iter().map(|w| w.max(12.0) + 2.0 * HPAD).sum();
            total > avail
        };
        if depth == 0 {
            if want_wide && !self.is_landscape() {
                self.new_page(true);
            } else if !want_wide && self.is_landscape() {
                self.new_page(false);
            }
            avail = Self::full_width(self.is_landscape());
        }
        let x0 = if depth == 0 { MARGIN } else { ctx.x };
        let widths = column_widths(&natural, &min, avail.min(self.page_size().0 - x0 - MARGIN));
        let head_row = Self::wrap_row(head, &widths, true, &aligns, Self::row_cols(&map, 0, cols));
        let head_h = head_row.height(lh);
        // Only a short header is repeated on every page. A tall one (a
        // one-cell "box" table holding a long text) is drawn once and splits
        // like any row; repeating it left no room for the rows, so pages
        // were added until the document was refused as too large.
        let repeat = head_h <= (self.bottom() - MARGIN) / 3.0;
        let head = repeat.then_some((&head_row, head_h));
        self.gap(4.0);
        if !repeat {
            self.place_row(&head_row, None, x0, &widths, lh, false);
        }
        let mut measured = measured.into_iter();
        for (n, r) in rows.iter().enumerate() {
            if self.stop.is_some() {
                return;
            }
            let paras = measured
                .next()
                .unwrap_or_else(|| self.shape_row(r, cols, false, size));
            let row = Self::wrap_row(
                paras,
                &widths,
                false,
                &aligns,
                Self::row_cols(&map, n + 1, cols),
            );
            self.place_row(&row, head, x0, &widths, lh, n == 0);
        }
        if rows.is_empty() && repeat {
            self.place_row(&head_row, None, x0, &widths, lh, false);
        }
        self.gap(8.0);
    }

    /// Draws `row`, starting a new page (and repeating the header, if
    /// there is one to repeat) when it does not fit. `first` draws the
    /// header above the row.
    fn place_row(
        &mut self,
        row: &Row,
        head: Option<(&Row, f32)>,
        x0: f32,
        widths: &[f32],
        lh: f32,
        first: bool,
    ) {
        let head_h = head.map_or(0.0, |h| h.1);
        let draw_head = |me: &mut Self| {
            if let Some((h, _)) = head {
                me.draw_row(h, x0, widths, lh, 0, h.lines());
            }
        };
        self.ensure(0.0);
        if first {
            // A table does not start with only its header at a page end.
            self.ensure(head_h + row.height(lh).min(lh * 3.0 + 2.0 * VPAD));
            draw_head(self);
        }
        let total = row.lines();
        let page_room = self.bottom() - MARGIN - head_h;
        let mut from = 0usize;
        while from < total && self.stop.is_none() {
            let room = self.bottom() - self.y - 2.0 * VPAD;
            let fit = (room / lh + 0.001).floor().max(0.0) as usize;
            let remaining = total - from;
            if fit >= remaining {
                self.draw_row(row, x0, widths, lh, from, total);
                return;
            }
            let whole_fits_fresh = from == 0 && row.height(lh) <= page_room;
            if fit == 0 || whole_fits_fresh {
                self.next_page();
                draw_head(self);
                continue;
            }
            self.draw_row(row, x0, widths, lh, from, from + fit);
            from += fit;
            self.next_page();
            draw_head(self);
        }
    }

    fn draw_row(&mut self, row: &Row, x0: f32, widths: &[f32], lh: f32, from: usize, to: usize) {
        let h = (to - from) as f32 * lh + 2.0 * VPAD;
        let top = self.y;
        let mut x = x0;
        for (i, ((para, lines), col_w)) in row.cells.iter().zip(widths).enumerate() {
            let cs = row.cols.get(i).copied().unwrap_or(1);
            if cs == 0 {
                x += col_w;
                continue;
            }
            let w = &widths.iter().skip(i).take(cs).sum::<f32>();
            let align = row.aligns.get(i).copied().unwrap_or_default();
            let page = self.page();
            if row.header {
                page.back.push(Op::Rect {
                    x,
                    y: top,
                    w: *w,
                    h,
                    fill: Some(HEAD_BG),
                    stroke: None,
                });
            }
            page.ops.push(Op::Rect {
                x,
                y: top,
                w: *w,
                h,
                fill: None,
                stroke: Some((LINE, 0.5)),
            });
            for (k, l) in lines.iter().enumerate().skip(from).take(to - from) {
                let size = para.glyphs.get(l.start).map_or(9.0, |g| g.size);
                let base = top + VPAD + (k - from) as f32 * lh + lh * 0.5 + size * 0.33;
                let glyphs = visual(para.glyphs.get(l.start..l.end).unwrap_or_default());
                let free = (w - 2.0 * HPAD - l.width).max(0.0);
                let dx = match align {
                    Align::Right => free,
                    Align::Center => free / 2.0,
                    _ => 0.0,
                };
                self.cell_line(x + HPAD + dx, base, size, glyphs);
            }
            x += col_w;
        }
        self.y += h;
    }
}
