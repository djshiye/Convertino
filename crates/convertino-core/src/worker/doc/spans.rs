//! Merged table cells: the pieces readers fill in and writers look up.

use super::model::{Align, Inlines, Span};

/// Widest table (in columns) a reader builds when cells span columns.
pub const MAX_COLS: usize = 1000;

/// Whether a cell continues a vertical merge from the row above.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VMerge {
    #[default]
    None,
    /// The cell starts a vertical merge.
    Restart,
    /// The cell continues the merge above it.
    Continue,
}

/// What a reader said about one cell's span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSpec {
    pub cols: u16,
    pub rows: u16,
    pub vmerge: VMerge,
    /// The covered cells still have to be added after this one.
    pub pad: bool,
}

impl Default for CellSpec {
    fn default() -> Self {
        CellSpec {
            cols: 1,
            rows: 1,
            vmerge: VMerge::None,
            pad: true,
        }
    }
}

impl CellSpec {
    pub fn is_plain(&self) -> bool {
        self.cols <= 1 && self.rows <= 1 && self.vmerge == VMerge::None
    }
}

/// Turns the cells' specs (row, column, spec) into spans clipped to the
/// table of `nrows` by `ncols`.
pub fn resolve(meta: &[(usize, usize, CellSpec)], nrows: usize, ncols: usize) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for &(row, col, s) in meta {
        if row >= nrows || col >= ncols {
            continue;
        }
        if s.vmerge == VMerge::Continue {
            if let Some(sp) = out
                .iter_mut()
                .rev()
                .find(|sp| sp.col == col && sp.row + usize::from(sp.rows) == row)
            {
                sp.rows = sp.rows.saturating_add(1);
            }
            continue;
        }
        let cols = usize::from(s.cols.max(1)).min(ncols - col);
        let rows = usize::from(s.rows.max(1)).min(nrows - row);
        out.push(Span {
            row,
            col,
            cols: u16::try_from(cols).unwrap_or(1),
            rows: u16::try_from(rows).unwrap_or(1),
        });
    }
    out.retain(|s| s.cols > 1 || s.rows > 1);
    out
}

/// What sits at a table position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// A cell of its own.
    Free,
    /// The top left of a merged cell (columns, rows).
    Origin(u16, u16),
    /// Covered by a merged cell; how many rows and columns the top left
    /// one is above and to the left.
    Covered(u16, u16),
}

/// A lookup of spans for a table of `nrows` (header included) by `ncols`.
/// Spans outside the table or overlapping an earlier one are dropped, so
/// every cell is covered at most once.
pub struct SpanMap {
    ncols: usize,
    slots: Vec<Slot>,
}

impl SpanMap {
    pub fn new(spans: &[Span], nrows: usize, ncols: usize) -> Self {
        let mut slots = vec![Slot::Free; nrows.saturating_mul(ncols)];
        if !spans.is_empty() {
            for s in spans {
                let rows = usize::from(s.rows).min(nrows.saturating_sub(s.row));
                let cols = usize::from(s.cols).min(ncols.saturating_sub(s.col));
                if s.row >= nrows || s.col >= ncols || (rows <= 1 && cols <= 1) {
                    continue;
                }
                let free = (s.row..s.row + rows).all(|r| {
                    (s.col..s.col + cols).all(|c| slots.get(r * ncols + c) == Some(&Slot::Free))
                });
                if !free {
                    continue;
                }
                for r in s.row..s.row + rows {
                    for c in s.col..s.col + cols {
                        if let Some(slot) = slots.get_mut(r * ncols + c) {
                            *slot = Slot::Covered((r - s.row) as u16, (c - s.col) as u16);
                        }
                    }
                }
                if let Some(slot) = slots.get_mut(s.row * ncols + s.col) {
                    *slot = Slot::Origin(cols as u16, rows as u16);
                }
            }
        }
        SpanMap { ncols, slots }
    }

    /// The slot at `row` (0 is the header) and `col`.
    pub fn at(&self, row: usize, col: usize) -> Slot {
        if col >= self.ncols {
            return Slot::Free;
        }
        self.slots
            .get(row * self.ncols + col)
            .copied()
            .unwrap_or(Slot::Free)
    }

    /// Columns a merged cell starting here covers (1 for an ordinary cell).
    pub fn cols_at(&self, row: usize, col: usize) -> usize {
        match self.at(row, col) {
            Slot::Origin(c, _) => usize::from(c),
            _ => 1,
        }
    }
}

/// Adds the empty cells for merged cells: those after a cell spanning
/// columns, and those a cell spanning rows left in this row (`busy` holds
/// how many rows below each column is still taken). Notes each merged cell
/// in `merged`.
pub fn expand_row(
    cells: Vec<Inlines>,
    aligns: Vec<Align>,
    specs: &[CellSpec],
    row: usize,
    merged: &mut Vec<(usize, usize, CellSpec)>,
    busy: &mut Vec<u16>,
) -> (Vec<Inlines>, Vec<Align>) {
    if specs.iter().all(CellSpec::is_plain) && busy.iter().all(|b| *b == 0) {
        return (cells, aligns);
    }
    let mut out: Vec<Inlines> = Vec::with_capacity(cells.len());
    let mut out_aligns = Vec::with_capacity(cells.len());
    // Columns taken from above are filled before the cell that lands there.
    let skip_busy = |out: &mut Vec<Inlines>, out_aligns: &mut Vec<Align>, busy: &mut Vec<u16>| {
        while let Some(b) = busy.get_mut(out.len()).filter(|b| **b > 0) {
            *b -= 1;
            out.push(Vec::new());
            out_aligns.push(Align::Default);
        }
    };
    for (i, cell) in cells.into_iter().enumerate() {
        let spec = specs.get(i).copied().unwrap_or_default();
        let align = aligns.get(i).copied().unwrap_or_default();
        if spec.pad {
            skip_busy(&mut out, &mut out_aligns, busy);
        }
        let col = out.len();
        if !spec.is_plain() {
            merged.push((row, col, spec));
        }
        out.push(cell);
        out_aligns.push(align);
        if spec.pad {
            let extra = usize::from(spec.cols)
                .min(MAX_COLS.saturating_sub(col))
                .max(1);
            if spec.rows > 1 {
                if busy.len() < col + extra {
                    busy.resize(col + extra, 0);
                }
                for b in busy.iter_mut().skip(col).take(extra) {
                    *b = spec.rows - 1;
                }
            }
            for _ in 1..extra {
                out.push(Vec::new());
                out_aligns.push(align);
            }
        }
    }
    // Trailing columns still taken from above.
    while busy.iter().skip(out.len()).any(|b| *b > 0) {
        if busy.get(out.len()).is_none_or(|b| *b == 0) {
            out.push(Vec::new());
            out_aligns.push(Align::Default);
        } else {
            skip_busy(&mut out, &mut out_aligns, busy);
        }
    }
    (out, out_aligns)
}

/// Each column's most common stated alignment; `Default` when the unstated
/// cells outnumber every stated kind.
pub fn usual_aligns(rows: &[Vec<Align>]) -> Vec<Align> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut out: Vec<Align> = (0..width)
        .map(|c| {
            let count = |a: Align| rows.iter().filter(|r| r.get(c) == Some(&a)).count();
            let mut best = (Align::Default, count(Align::Default));
            for a in [Align::Left, Align::Center, Align::Right] {
                let n = count(a);
                if n > 0 && n >= best.1 {
                    best = (a, n);
                }
            }
            best.0
        })
        .collect();
    while out.last() == Some(&Align::Default) {
        out.pop();
    }
    out
}
