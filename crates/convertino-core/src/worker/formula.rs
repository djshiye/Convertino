//! Values for formula cells that were saved without one.
//!
//! Spreadsheets written by scripts often store formulas with no cached
//! result. Rather than leave those cells blank, simple formulas are worked
//! out here: numbers, cells and ranges on the same sheet, `+ - * / ^`,
//! unary minus, parentheses, `%`, SUM, AVERAGE, MIN, MAX, COUNT, PRODUCT,
//! ROUND, ABS, and SUMIF, COUNTIF and AVERAGEIF with a number or a
//! comparison (`">=10"`). Ranges may be whole columns (`A:A`) or rows
//! (`1:1`). Anything else is shown as the formula itself (`=VLOOKUP(…)`),
//! so nothing silently disappears.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Most formula cells evaluated per sheet, and deepest chain of references.
const MAX_FORMULAS: usize = 200_000;
const MAX_DEPTH: usize = 64;
/// Last row and column a sheet can have (row 1,048,576, column XFD).
const LAST_ROW: u32 = 1_048_575;
const LAST_COL: u32 = 16_383;
/// Last-resort guards: most column reads and cell look-ups the ranges of one
/// formula (with the cells it needs worked out) may make, and all formulas
/// of a sheet together. Each costs nanoseconds and real sheets need a few
/// per formula. Past them a formula shows as text; one heavy formula never
/// uses up the rest of the sheet's share, so cheap formulas still work out.
const MAX_FORMULA_VISITS: u64 = 5_000_000;
const MAX_VISITS: u64 = 400_000_000;

/// A cell position: zero-based row and column.
pub type Pos = (u32, u32);

/// What a sheet's cells hold, for evaluation.
pub struct Sheet<'a> {
    /// Numeric values of the cells that have one.
    pub numbers: &'a HashMap<Pos, f64>,
    /// Formulas (without `=`) of cells with no saved value.
    pub formulas: &'a HashMap<Pos, String>,
    /// Cells among `numbers` that hold TRUE or FALSE. A formula naming one
    /// reads 1 or 0, but ranges skip them, as in every spreadsheet:
    /// `SUM(A1:A9)` ignores a TRUE in A3.
    pub logical: &'a HashSet<Pos>,
}

/// Evaluates every formula; returns the value of each cell it could work
/// out. Cells left out should show their formula.
pub fn evaluate_all(sheet: &Sheet<'_>) -> HashMap<Pos, f64> {
    let mut ev = Eval {
        sheet,
        cols: columns(sheet),
        done: HashMap::new(),
        busy: Vec::new(),
        cut: false,
        visits: 0,
        formula_visits: 0,
        conds: HashMap::new(),
        trees: HashMap::new(),
        no_tree: HashSet::new(),
    };
    // Top to bottom, so a chain that refers upwards (a running balance)
    // resolves one link at a time; then bottom to top for chains that
    // refer downwards. A fixed order also makes the output repeatable.
    let mut order: Vec<Pos> = sheet.formulas.keys().copied().collect();
    order.sort_unstable();
    order.truncate(MAX_FORMULAS);
    for pos in order.iter().chain(order.iter().rev()) {
        ev.formula_visits = 0;
        let _ = ev.cell(*pos);
    }
    ev.done
        .into_iter()
        .filter_map(|(p, v)| v.map(|v| (p, general(v))))
        .collect()
}

/// Rounds to 15 significant digits, as spreadsheets show results, so
/// `C2*D2` gives 349.65 rather than 349.65000000000003.
pub fn general(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    format!("{v:.14e}").parse().unwrap_or(v)
}

struct Eval<'s, 'a> {
    sheet: &'s Sheet<'a>,
    /// The filled cells of each column, so a range reads only the cells it
    /// holds, and each once.
    cols: BTreeMap<u32, Column>,
    /// Results so far; `None` for formulas that could not be worked out.
    done: HashMap<Pos, Option<f64>>,
    /// Cells being worked out, to stop on cycles.
    busy: Vec<Pos>,
    /// Set when the chain being worked out grew past [`MAX_DEPTH`]: its
    /// failures are not final, as the cells may resolve from another start.
    cut: bool,
    /// Column reads and cell look-ups by ranges so far (see [`MAX_VISITS`]).
    visits: u64,
    /// The same, for the formula being worked out from the top.
    formula_visits: u64,
    /// Sorted indexes for SUMIF and friends, by the range's first and last
    /// column and where the sum range sits from its top left.
    conds: HashMap<SpanKey, Vec<SpanIndex>>,
    /// Trees over whole column spans, once all their cells are known.
    trees: HashMap<SpanKey, RowTree>,
    /// Spans too big for a tree, or whose sum cells weren't known.
    no_tree: HashSet<SpanKey>,
}

/// Most cells one [`RowTree`] holds: it keeps each about 20 times.
const MAX_TREE_CELLS: usize = 300_000;

/// Sorted indexes over every run of rows of a column span, one per node of
/// a segment tree, so a SUMIF over any rows is answered from a logarithmic
/// number of them, however the ranges of a sheet move.
struct RowTree {
    rows: Vec<u32>,
    size: usize,
    nodes: Vec<CondIndex>,
}

impl RowTree {
    fn new(mut cells: Vec<(u32, f64, Option<f64>)>) -> RowTree {
        cells.sort_by_key(|c| c.0);
        let size = cells.len().next_power_of_two();
        let mut lists: Vec<Vec<(f64, Option<f64>)>> = vec![Vec::new(); 2 * size];
        for (i, c) in cells.iter().enumerate() {
            if let Some(l) = lists.get_mut(size + i) {
                l.push((c.1, c.2));
            }
        }
        for i in (1..size).rev() {
            let mut both = lists.get(2 * i).cloned().unwrap_or_default();
            both.extend(lists.get(2 * i + 1).cloned().unwrap_or_default());
            if let Some(l) = lists.get_mut(i) {
                *l = both;
            }
        }
        RowTree {
            rows: cells.iter().map(|c| c.0).collect(),
            size,
            nodes: lists.into_iter().map(CondIndex::new).collect(),
        }
    }

    fn query(&self, r0: u32, r1: u32, cond: Cond) -> Option<(f64, usize)> {
        let lo = self.rows.partition_point(|&r| r < r0) + self.size;
        let hi = self.rows.partition_point(|&r| r <= r1) + self.size;
        let (mut l, mut r) = (lo, hi);
        let (mut sum, mut count) = (0.0, 0usize);
        let mut take = |i: usize| -> Option<()> {
            let (s, n) = self.nodes.get(i)?.query(cond)?;
            sum += s;
            count += n;
            Some(())
        };
        while l < r {
            if l % 2 == 1 {
                take(l)?;
                l += 1;
            }
            if r % 2 == 1 {
                r -= 1;
                take(r)?;
            }
            l /= 2;
            r /= 2;
        }
        Some((sum, count))
    }
}

/// A SUMIF range's first and last column, and where its sum range sits
/// from its top left.
type SpanKey = (u32, u32, Option<(i64, i64)>);

/// The sorted index of one column span, over rows `a0..=b0`.
struct SpanIndex {
    a0: u32,
    b0: u32,
    base: CondIndex,
}

/// The cells of a SUMIF range sorted by value, with running totals of what
/// each adds, so every numeric condition is answered by binary search. A
/// sheet with a SUMIF on each of its 20 000 rows reads the range once.
struct CondIndex {
    keys: Vec<f64>,
    /// Running totals of the added values; `bad` counts the ones that could
    /// not be worked out, which make a sum over them unknown.
    sums: Vec<f64>,
    bad: Vec<usize>,
}

impl CondIndex {
    fn new(mut cells: Vec<(f64, Option<f64>)>) -> CondIndex {
        cells.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sums = Vec::with_capacity(cells.len() + 1);
        let mut bad = Vec::with_capacity(cells.len() + 1);
        let (mut s, mut n) = (0.0, 0usize);
        sums.push(s);
        bad.push(n);
        for (_, v) in &cells {
            match v {
                Some(v) => s += v,
                None => n += 1,
            }
            sums.push(s);
            bad.push(n);
        }
        CondIndex {
            keys: cells.into_iter().map(|c| c.0).collect(),
            sums,
            bad,
        }
    }

    /// The sum and count of the cells meeting `cond`.
    fn query(&self, cond: Cond) -> Option<(f64, usize)> {
        let below = |n: f64| self.keys.partition_point(|k| *k < n);
        let upto = |n: f64| self.keys.partition_point(|k| *k <= n);
        let (lo, hi) = match cond {
            Cond::Eq(n) => (below(n), upto(n)),
            Cond::Lt(n) => (0, below(n)),
            Cond::Le(n) => (0, upto(n)),
            Cond::Gt(n) => (upto(n), self.keys.len()),
            Cond::Ge(n) => (below(n), self.keys.len()),
        };
        if self.bad.get(hi)? != self.bad.get(lo)? {
            return None;
        }
        Some((self.sums.get(hi)? - self.sums.get(lo)?, hi - lo))
    }
}

/// What one function argument needs from a run of cells.
#[derive(Debug, Clone, Copy)]
struct Node {
    sum: f64,
    count: usize,
    min: f64,
    max: f64,
    /// Product of the values other than zero, and how many were zero, so
    /// a zero wins over an overflow (0 × 1e308 × 1e308 is 0, not NaN).
    product: f64,
    zeros: usize,
}

const EMPTY: Node = Node {
    sum: 0.0,
    count: 0,
    min: f64::INFINITY,
    max: f64::NEG_INFINITY,
    product: 1.0,
    zeros: 0,
};

impl Node {
    fn of(v: f64) -> Node {
        Node {
            sum: v,
            count: 1,
            min: v,
            max: v,
            product: if v == 0.0 { 1.0 } else { v },
            zeros: usize::from(v == 0.0),
        }
    }

    fn join(a: Node, b: Node) -> Node {
        Node {
            sum: a.sum + b.sum,
            count: a.count + b.count,
            min: a.min.min(b.min),
            max: a.max.max(b.max),
            product: a.product * b.product,
            zeros: a.zeros + b.zeros,
        }
    }
}

/// The filled cells of one column, top to bottom, with a segment tree over
/// their values, so any run of rows is summed (or its minimum found) in
/// logarithmic time, whichever way the ranges of a sheet grow. Formula
/// cells join the tree once worked out.
struct Column {
    rows: Vec<u32>,
    /// Places in `rows` of formula cells not worked out yet.
    unknown: BTreeSet<usize>,
    size: usize,
    tree: Vec<Node>,
}

impl Column {
    fn new(cells: Vec<(u32, Option<f64>)>) -> Column {
        let size = cells.len().next_power_of_two();
        let mut tree = vec![EMPTY; 2 * size];
        let mut unknown = BTreeSet::new();
        let mut rows = Vec::with_capacity(cells.len());
        for (i, (r, v)) in cells.into_iter().enumerate() {
            rows.push(r);
            match (v, tree.get_mut(size + i)) {
                (Some(v), Some(leaf)) => *leaf = Node::of(v),
                _ => {
                    unknown.insert(i);
                }
            }
        }
        for i in (1..size).rev() {
            let n = Node::join(
                tree.get(2 * i).copied().unwrap_or(EMPTY),
                tree.get(2 * i + 1).copied().unwrap_or(EMPTY),
            );
            if let Some(t) = tree.get_mut(i) {
                *t = n;
            }
        }
        Column {
            rows,
            unknown,
            size,
            tree,
        }
    }

    /// Places in `rows` of rows `r0..=r1`, as a half-open range.
    fn span(&self, r0: u32, r1: u32) -> (usize, usize) {
        (
            self.rows.partition_point(|&r| r < r0),
            self.rows.partition_point(|&r| r <= r1),
        )
    }

    fn set(&mut self, i: usize, v: f64) {
        self.unknown.remove(&i);
        let mut at = self.size + i;
        if let Some(leaf) = self.tree.get_mut(at) {
            *leaf = Node::of(v);
        }
        while at > 1 {
            at /= 2;
            let n = Node::join(
                self.tree.get(2 * at).copied().unwrap_or(EMPTY),
                self.tree.get(2 * at + 1).copied().unwrap_or(EMPTY),
            );
            if let Some(t) = self.tree.get_mut(at) {
                *t = n;
            }
        }
    }

    /// The values at places `lo..hi`, all known.
    fn query(&self, lo: usize, hi: usize) -> Node {
        let (mut l, mut r) = (lo + self.size, hi + self.size);
        let mut acc = EMPTY;
        while l < r {
            if l % 2 == 1 {
                acc = Node::join(acc, self.tree.get(l).copied().unwrap_or(EMPTY));
                l += 1;
            }
            if r % 2 == 1 {
                r -= 1;
                acc = Node::join(acc, self.tree.get(r).copied().unwrap_or(EMPTY));
            }
            l /= 2;
            r /= 2;
        }
        acc
    }

    fn value(&self, i: usize) -> Option<f64> {
        self.tree.get(self.size + i).map(|n| n.sum)
    }
}

/// Every filled cell of the sheet, by column.
fn columns(sheet: &Sheet<'_>) -> BTreeMap<u32, Column> {
    let mut by_col: BTreeMap<u32, Vec<(u32, Option<f64>)>> = BTreeMap::new();
    for (&(r, c), &v) in sheet.numbers {
        if !sheet.logical.contains(&(r, c)) {
            by_col.entry(c).or_default().push((r, Some(v)));
        }
    }
    for &(r, c) in sheet.formulas.keys() {
        if !sheet.numbers.contains_key(&(r, c)) {
            by_col.entry(c).or_default().push((r, None));
        }
    }
    by_col
        .into_iter()
        .map(|(c, mut cells)| {
            cells.sort_unstable_by_key(|x| x.0);
            (c, Column::new(cells))
        })
        .collect()
}

impl Eval<'_, '_> {
    fn cell(&mut self, pos: Pos) -> Option<f64> {
        if let Some(v) = self.sheet.numbers.get(&pos) {
            return Some(*v);
        }
        let Some(f) = self.sheet.formulas.get(&pos) else {
            // An empty cell counts as 0, as in every spreadsheet.
            return Some(0.0);
        };
        if let Some(v) = self.done.get(&pos) {
            return *v;
        }
        if self.busy.len() >= MAX_DEPTH {
            self.cut = true;
            return None;
        }
        if self.busy.contains(&pos) {
            return None;
        }
        self.busy.push(pos);
        let toks = lex(f);
        let v = toks.and_then(|t| {
            let mut p = Parser {
                toks: &t,
                at: 0,
                ev: self,
            };
            let v = p.expr()?;
            (p.at == t.len()).then_some(v)
        });
        self.busy.pop();
        let v = v.filter(|v| v.is_finite());
        if v.is_some() || !self.cut {
            self.done.insert(pos, v);
        }
        if self.busy.is_empty() {
            self.cut = false;
        }
        v
    }

    /// The numbers in a range; empty and text cells are skipped.
    ///
    /// Each formula cell in it is worked out once for the whole sheet, and
    /// each column is then read from its tree, so columns of running totals
    /// take near-linear time whether they grow down (`SUM($A$1:An)`) or up
    /// (`SUM(An:A$9999)`).
    fn range(&mut self, a: Pos, b: Pos) -> Option<Agg> {
        let (r0, r1) = (a.0.min(b.0), a.0.max(b.0));
        let (c0, c1) = (a.1.min(b.1), a.1.max(b.1));
        // Only filled cells cost anything, so a whole column is as cheap as
        // the cells it holds.
        let keys: Vec<u32> = self.cols.range(c0..=c1).map(|(c, _)| *c).collect();
        let mut agg = Agg::default();
        let mut spans = Vec::with_capacity(keys.len());
        for c in keys {
            let (lo, hi) = self.resolve(c, r0, r1)?;
            self.visit()?;
            agg.join(self.cols.get(&c)?.query(lo, hi));
            spans.push((c, lo, hi));
        }
        if agg.count <= 2 {
            // ABS and ROUND take single values, in reading order.
            let mut few: Vec<(u32, u32, f64)> = Vec::new();
            for (c, lo, hi) in spans {
                let col = self.cols.get(&c)?;
                for i in lo..hi {
                    few.push((col.rows.get(i).copied()?, c, col.value(i)?));
                }
            }
            few.sort_by_key(|x| (x.0, x.1));
            agg.first = few.into_iter().map(|x| x.2).collect();
        }
        Some(agg)
    }

    /// Works out the formula cells of column `c` in rows `r0..=r1` not yet
    /// known, and returns their places in the column. Working one out may
    /// read other ranges, so the column is looked up afresh each time.
    fn resolve(&mut self, c: u32, r0: u32, r1: u32) -> Option<(usize, usize)> {
        let (lo, hi) = self.cols.get(&c)?.span(r0, r1);
        loop {
            let col = self.cols.get(&c)?;
            let Some(&i) = col.unknown.range(lo..hi).next() else {
                return Some((lo, hi));
            };
            let row = col.rows.get(i).copied()?;
            self.visit()?;
            let v = self.cell((row, c))?;
            self.cols.get_mut(&c)?.set(i, v);
        }
    }

    /// Every filled cell of a range with its value, for SUMIF and friends.
    fn cells_in(&mut self, a: Pos, b: Pos) -> Option<Vec<(Pos, f64)>> {
        let (r0, r1) = (a.0.min(b.0), a.0.max(b.0));
        let (c0, c1) = (a.1.min(b.1), a.1.max(b.1));
        let keys: Vec<u32> = self.cols.range(c0..=c1).map(|(c, _)| *c).collect();
        let mut out = Vec::new();
        for c in keys {
            let (lo, hi) = self.resolve(c, r0, r1)?;
            for i in lo..hi {
                self.visit()?;
                let col = self.cols.get(&c)?;
                out.push(((col.rows.get(i).copied()?, c), col.value(i)?));
            }
        }
        Some(out)
    }

    /// Sum and count of the cells of range `a:b` meeting `cond`, adding the
    /// cells of the range starting at `other` that line up with them, or
    /// the cells themselves.
    /// Sum and count of the cells of range `a:b` meeting `cond`, adding the
    /// cells of the range starting at `other` that line up with them, or
    /// the cells themselves.
    ///
    /// Each column span keeps one sorted index of a run of rows. A range
    /// near it (one that grows or shrinks by a few rows, as `B$1:Bn` does
    /// from row to row) is answered from that index plus the rows that
    /// differ; one far from it rebuilds the index. So both a SUMIF on each
    /// row over a fixed range and one over a growing range take
    /// near-linear time.
    fn conditional(
        &mut self,
        a: Pos,
        b: Pos,
        other: Option<Pos>,
        cond: Cond,
    ) -> Option<(f64, usize)> {
        let tl = (a.0.min(b.0), a.1.min(b.1));
        let br = (a.0.max(b.0), a.1.max(b.1));
        let delta = other.map(|o| {
            (
                i64::from(o.0) - i64::from(tl.0),
                i64::from(o.1) - i64::from(tl.1),
            )
        });
        let key = (tl.1, br.1, delta);
        let (r0, r1) = (tl.0, br.0);
        if let Some(tree) = self.row_tree(key) {
            return tree.query(r0, r1, cond);
        }
        // The index of this span whose rows differ from these by the fewest
        // filled cells.
        let mut best: Option<(usize, usize)> = None;
        for (i, ix) in self.conds.get(&key).into_iter().flatten().enumerate() {
            if r0 > ix.b0 || ix.a0 > r1 {
                continue;
            }
            let union = self.filled_in(r0.min(ix.a0), r1.max(ix.b0), tl.1, br.1);
            let both = self.filled_in(r0.max(ix.a0), r1.min(ix.b0), tl.1, br.1);
            let differ = union - both;
            let limit = 64 + 2 * (ix.base.keys.len() as f64).sqrt() as usize;
            if differ <= limit && best.is_none_or(|b| differ < b.1) {
                best = Some((i, differ));
            }
        }
        if let Some((i, _)) = best {
            let ix = self.conds.get(&key)?.get(i)?;
            let (a0, b0) = (ix.a0, ix.b0);
            {
                let (mut sum, mut count) = ix.base.query(cond)?;
                // Rows to add to the indexed run, and rows to take away.
                let mut strips = Vec::new();
                if r0 < a0 {
                    strips.push((r0, a0 - 1, true));
                } else if r0 > a0 {
                    strips.push((a0, r0 - 1, false));
                }
                if r1 > b0 {
                    strips.push((b0 + 1, r1, true));
                } else if r1 < b0 {
                    strips.push((r1 + 1, b0, false));
                }
                for (from, to, add) in strips {
                    let (s, n) = self.strip((from, tl.1), (to, br.1), delta, cond)?;
                    if add {
                        sum += s;
                        count += n;
                    } else {
                        sum -= s;
                        count = count.saturating_sub(n);
                    }
                }
                return Some((sum, count));
            }
        }
        let mut cells = Vec::new();
        for (pos, v) in self.cells_in(tl, br)? {
            cells.push((v, self.add_of(pos, delta)?));
        }
        let base = CondIndex::new(cells);
        let answer = base.query(cond);
        // A few runs per span, so formulas that mix ranges (A:A and
        // A1:A99) don't rebuild each other's index in turn.
        let list = self.conds.entry(key).or_default();
        if list.len() >= 4 {
            list.remove(0);
        }
        list.push(SpanIndex {
            a0: r0,
            b0: r1,
            base,
        });
        answer
    }

    /// A tree answering any run of rows of this span, built once every
    /// cell it needs is known (always so for columns of plain numbers).
    /// Until then, and for spans too big for it, ranges use the nearby
    /// indexes above.
    fn row_tree(&mut self, key: SpanKey) -> Option<&RowTree> {
        let (c0, c1, delta) = key;
        if !self.trees.contains_key(&key) {
            if self.no_tree.contains(&key)
                || self
                    .cols
                    .range(c0..=c1)
                    .any(|(_, col)| !col.unknown.is_empty())
            {
                return None;
            }
            let mut entries = Vec::new();
            for (&c, col) in self.cols.range(c0..=c1) {
                for (i, &r) in col.rows.iter().enumerate() {
                    entries.push((r, c, col.value(i)?));
                }
            }
            let mut cells = Vec::with_capacity(entries.len());
            let mut ok = entries.len() <= MAX_TREE_CELLS;
            for &(r, c, v) in &entries {
                if !ok {
                    break;
                }
                let add = match delta {
                    None => Some(v),
                    // Only values already known: working one out here could
                    // run into the formula being worked out and look like
                    // a cycle.
                    Some(d) => match self.known((r, c), d) {
                        Some(add) => add,
                        None => {
                            ok = false;
                            continue;
                        }
                    },
                };
                cells.push((r, v, add));
            }
            if !ok {
                self.no_tree.insert(key);
                return None;
            }
            for _ in 0..cells.len() {
                self.visit()?;
            }
            self.trees.insert(key, RowTree::new(cells));
        }
        self.trees.get(&key)
    }

    /// The value the cell `d` away from `pos` adds, if known without
    /// working anything out.
    fn known(&self, pos: Pos, d: (i64, i64)) -> Option<Option<f64>> {
        let at = (
            u32::try_from(i64::from(pos.0) + d.0).ok()?,
            u32::try_from(i64::from(pos.1) + d.1).ok()?,
        );
        if self.sheet.logical.contains(&at) {
            return Some(Some(0.0));
        }
        if let Some(v) = self.sheet.numbers.get(&at) {
            return Some(Some(*v));
        }
        if self.sheet.formulas.contains_key(&at) {
            return self.done.get(&at).copied();
        }
        Some(Some(0.0))
    }

    /// How many filled cells rows `r0..=r1` of columns `c0..=c1` hold.
    fn filled_in(&self, r0: u32, r1: u32, c0: u32, c1: u32) -> usize {
        self.cols
            .range(c0..=c1)
            .map(|(_, col)| {
                let (lo, hi) = col.span(r0, r1);
                hi - lo
            })
            .sum()
    }

    /// What the cell at `pos` adds: itself, or the cell `delta` away in the
    /// sum range. The outer `None` is the read budget running out.
    fn add_of(&mut self, pos: Pos, delta: Option<(i64, i64)>) -> Option<Option<f64>> {
        let Some((dr, dc)) = delta else {
            return Some(self.cell(pos));
        };
        let at = (
            u32::try_from(i64::from(pos.0) + dr).ok()?,
            u32::try_from(i64::from(pos.1) + dc).ok()?,
        );
        self.visit()?;
        // TRUE and FALSE add nothing, as text doesn't.
        Some(if self.sheet.logical.contains(&at) {
            Some(0.0)
        } else {
            self.cell(at)
        })
    }

    /// Sum and count of the cells of `a:b` meeting `cond`.
    fn strip(
        &mut self,
        a: Pos,
        b: Pos,
        delta: Option<(i64, i64)>,
        cond: Cond,
    ) -> Option<(f64, usize)> {
        let (mut sum, mut count) = (0.0, 0usize);
        for (pos, v) in self.cells_in(a, b)? {
            if cond.holds(v) {
                sum += self.add_of(pos, delta)??;
                count += 1;
            }
        }
        Some((sum, count))
    }

    fn visit(&mut self) -> Option<()> {
        self.visits += 1;
        self.formula_visits += 1;
        let ok = self.visits <= MAX_VISITS && self.formula_visits <= MAX_FORMULA_VISITS;
        // Cells cut short here are not final: another formula, with its
        // own share, may still work them out.
        self.cut |= !ok;
        ok.then_some(())
    }
}

/// The arguments of a function: what SUM, AVERAGE, MIN, MAX, COUNT and
/// PRODUCT need, plus the first few values for ABS and ROUND.
#[derive(Debug, Clone)]
struct Agg {
    sum: f64,
    count: usize,
    min: f64,
    max: f64,
    product: f64,
    zeros: usize,
    first: Vec<f64>,
}

impl Default for Agg {
    fn default() -> Self {
        Agg {
            sum: 0.0,
            count: 0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            product: 1.0,
            zeros: 0,
            first: Vec::new(),
        }
    }
}

impl Agg {
    fn push(&mut self, v: f64) {
        self.join(Node::of(v));
        if self.first.len() < 3 {
            self.first.push(v);
        }
    }

    fn join(&mut self, n: Node) {
        self.sum += n.sum;
        self.count += n.count;
        self.min = self.min.min(n.min);
        self.max = self.max.max(n.max);
        self.product *= n.product;
        self.zeros += n.zeros;
    }

    fn merge(&mut self, o: &Agg) {
        self.sum += o.sum;
        self.count += o.count;
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        self.product *= o.product;
        self.zeros += o.zeros;
        for v in o.first.iter().take(3 - self.first.len().min(3)) {
            self.first.push(*v);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Cell(Pos),
    Name(String),
    Str(String),
    Op(char),
}

fn lex(s: &str) -> Option<Vec<Tok>> {
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while let Some(&c) = b.get(i) {
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                i += 1;
            }
            if b.get(i).is_some_and(|c| *c == 'e' || *c == 'E') {
                i += 1;
                if b.get(i).is_some_and(|c| *c == '+' || *c == '-') {
                    i += 1;
                }
                while b.get(i).is_some_and(char::is_ascii_digit) {
                    i += 1;
                }
            }
            let t: String = b.get(start..i)?.iter().collect();
            out.push(Tok::Num(t.parse().ok()?));
        } else if c.is_ascii_alphabetic() || c == '$' {
            let start = i;
            while b
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '$' || *c == '.')
            {
                i += 1;
            }
            let t: String = b.get(start..i)?.iter().collect();
            match cell_ref(&t) {
                Some(p) => out.push(Tok::Cell(p)),
                None => out.push(Tok::Name(t.to_ascii_uppercase())),
            }
        } else if c == '"' {
            // A text argument, such as the condition of SUMIF; `""` is a
            // quote inside it.
            let mut t = String::new();
            i += 1;
            loop {
                match (b.get(i), b.get(i + 1)) {
                    (Some('"'), Some('"')) => {
                        t.push('"');
                        i += 2;
                    }
                    (Some('"'), _) => {
                        i += 1;
                        break;
                    }
                    (Some(&ch), _) => {
                        t.push(ch);
                        i += 1;
                    }
                    (None, _) => return None,
                }
            }
            out.push(Tok::Str(t));
        } else if "+-*/^(),:%".contains(c) {
            out.push(Tok::Op(c));
            i += 1;
        } else {
            // Strings, sheet references, comparisons: not worked out here.
            return None;
        }
    }
    Some(out)
}

/// `B` or `$XFD` → its zero-based column.
fn col_ref(t: &str) -> Option<u32> {
    let t = t.strip_prefix('$').unwrap_or(t);
    if t.is_empty() || t.len() > 3 || !t.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut col: u32 = 0;
    for c in t.chars() {
        col = col * 26 + (c.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    (col - 1 <= LAST_COL).then(|| col - 1)
}

/// A whole-row number, `3` → row 2.
fn row_ref(n: f64) -> Option<u32> {
    (n.fract() == 0.0 && (1.0..=f64::from(LAST_ROW + 1)).contains(&n)).then(|| n as u32 - 1)
}

/// `B12` or `$B$12` → (11, 1).
fn cell_ref(t: &str) -> Option<Pos> {
    let t: String = t.chars().filter(|c| *c != '$').collect();
    let split = t.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = t.split_at(split);
    if letters.is_empty() || letters.len() > 3 || !letters.chars().all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let mut col: u32 = 0;
    for c in letters.chars() {
        col = col * 26 + (c.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    let row: u32 = digits.parse().ok()?;
    (row >= 1 && col >= 1).then(|| (row - 1, col - 1))
}

struct Parser<'t, 'e, 's, 'a> {
    toks: &'t [Tok],
    at: usize,
    ev: &'e mut Eval<'s, 'a>,
}

impl Parser<'_, '_, '_, '_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn eat(&mut self, op: char) -> bool {
        if self.peek() == Some(&Tok::Op(op)) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        loop {
            if self.eat('*') {
                v *= self.power()?;
            } else if self.eat('/') {
                let d = self.power()?;
                if d == 0.0 {
                    return None;
                }
                v /= d;
            } else {
                return Some(v);
            }
        }
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.eat('^') {
            return Some(base.powf(self.power()?));
        }
        Some(base)
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return Some(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        let mut v = self.atom()?;
        while self.eat('%') {
            v /= 100.0;
        }
        Some(v)
    }

    fn atom(&mut self) -> Option<f64> {
        match self.peek()?.clone() {
            Tok::Num(n) => {
                self.at += 1;
                Some(n)
            }
            Tok::Cell(p) => {
                self.at += 1;
                self.ev.cell(p)
            }
            Tok::Op('(') => {
                self.at += 1;
                let v = self.expr()?;
                self.eat(')').then_some(v)
            }
            Tok::Name(name) => {
                self.at += 1;
                if !self.eat('(') {
                    return None;
                }
                if matches!(name.as_str(), "SUMIF" | "COUNTIF" | "AVERAGEIF") {
                    return self.conditional(&name);
                }
                let args = self.args()?;
                call(&name, &args)
            }
            Tok::Op(_) | Tok::Str(_) => None,
        }
    }

    /// A range at the current token: `A1:B9`, a whole column `A:C` or a
    /// whole row `2:5`, as its two corners.
    fn range_ref(&mut self) -> Option<(Pos, Pos)> {
        let (a, op, b) = (
            self.toks.get(self.at)?,
            self.toks.get(self.at + 1)?,
            self.toks.get(self.at + 2)?,
        );
        if *op != Tok::Op(':') {
            return None;
        }
        let corners = match (a, b) {
            (Tok::Cell(a), Tok::Cell(b)) => (*a, *b),
            (Tok::Name(a), Tok::Name(b)) => ((0, col_ref(a)?), (LAST_ROW, col_ref(b)?)),
            (Tok::Num(a), Tok::Num(b)) => ((row_ref(*a)?, 0), (row_ref(*b)?, LAST_COL)),
            _ => return None,
        };
        self.at += 3;
        Some(corners)
    }

    /// A range or a single cell, as a function argument.
    fn area(&mut self) -> Option<(Pos, Pos)> {
        if let Some(r) = self.range_ref() {
            return Some(r);
        }
        match self.peek()? {
            Tok::Cell(p) => {
                let p = *p;
                self.at += 1;
                Some((p, p))
            }
            _ => None,
        }
    }

    /// `SUMIF(range, condition[, sum range])`, `COUNTIF(range, condition)`
    /// and `AVERAGEIF(range, condition[, average range])`, after the `(`.
    fn conditional(&mut self, name: &str) -> Option<f64> {
        let (a, b) = self.area()?;
        if !self.eat(',') {
            return None;
        }
        let cond = match self.peek()? {
            Tok::Str(t) => {
                let c = Cond::parse(t)?;
                self.at += 1;
                c
            }
            _ => Cond::Eq(self.expr()?),
        };
        let other = if name != "COUNTIF" && self.eat(',') {
            Some(self.area()?)
        } else {
            None
        };
        if !self.eat(')') {
            return None;
        }
        // The other range lines up with this one from its top left.
        let other = other.map(|(oa, ob)| (oa.0.min(ob.0), oa.1.min(ob.1)));
        let (sum, count) = self.ev.conditional(a, b, other, cond)?;
        match name {
            "COUNTIF" => Some(count as f64),
            "AVERAGEIF" => (count > 0).then(|| sum / count as f64),
            _ => Some(sum),
        }
    }

    /// Function arguments up to `)`: ranges give all their numbers.
    fn args(&mut self) -> Option<Agg> {
        let mut out = Agg::default();
        if self.eat(')') {
            return Some(out);
        }
        loop {
            if let Some((a, b)) = self.range_ref() {
                out.merge(&self.ev.range(a, b)?);
            } else {
                out.push(self.expr()?);
            }
            if self.eat(')') {
                return Some(out);
            }
            if !self.eat(',') {
                return None;
            }
        }
    }
}

/// The condition of SUMIF, COUNTIF and AVERAGEIF. Only numbers are
/// compared: text conditions, wildcards and `<>` (which also matches
/// empty and text cells) are left as formula text.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cond {
    Eq(f64),
    Lt(f64),
    Le(f64),
    Gt(f64),
    Ge(f64),
}

impl Cond {
    fn parse(t: &str) -> Option<Cond> {
        let t = t.trim();
        let (make, rest): (fn(f64) -> Cond, &str) = if let Some(r) = t.strip_prefix(">=") {
            (Cond::Ge, r)
        } else if let Some(r) = t.strip_prefix("<=") {
            (Cond::Le, r)
        } else if t.starts_with("<>") {
            return None;
        } else if let Some(r) = t.strip_prefix('>') {
            (Cond::Gt, r)
        } else if let Some(r) = t.strip_prefix('<') {
            (Cond::Lt, r)
        } else if let Some(r) = t.strip_prefix('=') {
            (Cond::Eq, r)
        } else {
            (Cond::Eq, t)
        };
        let n: f64 = rest.trim().parse().ok()?;
        n.is_finite().then(|| make(n))
    }

    fn holds(self, v: f64) -> bool {
        match self {
            Cond::Eq(n) => v == n,
            Cond::Lt(n) => v < n,
            Cond::Le(n) => v <= n,
            Cond::Gt(n) => v > n,
            Cond::Ge(n) => v >= n,
        }
    }
}

fn call(name: &str, a: &Agg) -> Option<f64> {
    // Only the single-value functions look at the values one by one.
    let few = (a.count <= 2).then_some(a.first.as_slice());
    match name {
        "SUM" => Some(a.sum),
        "AVERAGE" => (a.count > 0).then(|| a.sum / a.count as f64),
        "MIN" => Some(a.min).filter(|v| v.is_finite()),
        "MAX" => Some(a.max).filter(|v| v.is_finite()),
        "COUNT" => Some(a.count as f64),
        "PRODUCT" => Some(if a.zeros > 0 { 0.0 } else { a.product }),
        "ABS" => match few? {
            [x] => Some(x.abs()),
            _ => None,
        },
        "ROUND" => match few? {
            [x, d] if (-15.0..=15.0).contains(d) => {
                let m = 10f64.powi(*d as i32);
                Some((x * m).round() / m)
            }
            [x] => Some(x.round()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cells: &[(&str, f64)], formulas: &[(&str, &str)]) -> HashMap<Pos, f64> {
        let numbers = cells
            .iter()
            .filter_map(|(r, v)| Some((cell_ref(r)?, *v)))
            .collect();
        let formulas = formulas
            .iter()
            .filter_map(|(r, f)| Some((cell_ref(r)?, (*f).to_owned())))
            .collect();
        evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        })
    }

    fn at(m: &HashMap<Pos, f64>, r: &str) -> Option<f64> {
        m.get(&cell_ref(r)?).copied()
    }

    #[test]
    fn simple_formulas_are_worked_out() {
        let m = run(
            &[("C2", 3.0), ("D2", 9.99), ("C3", 2.0)],
            &[
                ("E2", "C2*D2"),
                ("E3", "SUM(C2:C3) + $C$2^2"),
                ("E4", "ROUND(E2, 1)"),
                ("E5", "-(C2+C3)*50%"),
                ("E6", "AVERAGE(C2:C3)"),
            ],
        );
        assert!((at(&m, "E2").unwrap_or(0.0) - 29.97).abs() < 1e-9);
        assert_eq!(at(&m, "E3"), Some(14.0));
        assert_eq!(at(&m, "E4"), Some(30.0));
        assert_eq!(at(&m, "E5"), Some(-2.5));
        assert_eq!(at(&m, "E6"), Some(2.5));
    }

    #[test]
    fn unknown_and_broken_formulas_are_left_out() {
        let m = run(
            &[("A1", 1.0)],
            &[
                ("B1", "VLOOKUP(A1, C1:D9, 2)"),
                ("B2", "A1/0"),
                ("B3", "B4+1"),
                ("B4", "B3+1"),
                ("B5", "\"text\""),
                ("B6", "Sheet2!A1"),
                ("B7", "(A1"),
                ("B8", "SUMIF(A1:A9, \"<>1\")"),
            ],
        );
        for r in ["B1", "B2", "B3", "B4", "B5", "B6", "B7", "B8"] {
            assert_eq!(at(&m, r), None, "{r}");
        }
    }

    #[test]
    fn results_have_no_float_noise() {
        let m = run(
            &[("A1", 35.0), ("B1", 9.99), ("A2", 0.1)],
            &[("C1", "A1*B1"), ("C2", "A2+0.2")],
        );
        assert_eq!(at(&m, "C1"), Some(349.65));
        assert_eq!(at(&m, "C2"), Some(0.3));
        assert_eq!(general(1e-300), 1e-300);
    }

    fn column(n: u32, f: impl Fn(u32) -> String) -> HashMap<Pos, f64> {
        let numbers = (0..n).map(|r| ((r, 0), 1.0)).collect();
        let formulas = (0..n).map(|r| ((r, 1), f(r + 1))).collect();
        evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        })
    }

    #[test]
    fn long_chains_resolve_every_cell_every_time() {
        // A running balance: B1 = A1, Bn = B(n-1) + An. Longer than the
        // depth limit, it used to leave a different random set of cells as
        // formula text on every run.
        let up = |r: u32| {
            if r == 1 {
                "A1".to_owned()
            } else {
                format!("B{}+A{r}", r - 1)
            }
        };
        for _ in 0..3 {
            let m = column(500, up);
            assert_eq!(m.len(), 500);
            assert_eq!(at(&m, "B500"), Some(500.0));
            assert_eq!(at(&m, "B137"), Some(137.0));
        }
        // The same chain pointing downwards: B500 = A500, Bn = B(n+1) + An.
        let down = |r: u32| {
            if r == 500 {
                "A500".to_owned()
            } else {
                format!("B{}+A{r}", r + 1)
            }
        };
        let m = column(500, down);
        assert_eq!(m.len(), 500);
        assert_eq!(at(&m, "B1"), Some(500.0));
    }

    #[test]
    fn a_column_of_running_totals_is_quick() {
        // Bn = SUM($A$1:An) over 30 000 rows used to read 450 million cells.
        let started = std::time::Instant::now();
        let m = column(30_000, |r| format!("SUM($A$1:A{r})"));
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(m.len(), 30_000);
        assert_eq!(at(&m, "B30000"), Some(30_000.0));
        assert_eq!(at(&m, "B12345"), Some(12_345.0));
    }

    #[test]
    fn totals_that_run_upwards_are_quick_too() {
        // A remaining balance: Bn = SUM(An:A$30000). Each range starts on a
        // new row, so only reading columns from a tree keeps this fast.
        let started = std::time::Instant::now();
        let m = column(30_000, |r| format!("SUM(A{r}:A$30000)"));
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(m.len(), 30_000);
        assert_eq!(at(&m, "B1"), Some(30_000.0));
        assert_eq!(at(&m, "B29001"), Some(1_000.0));
    }

    #[test]
    fn ranges_over_formula_cells_in_either_direction() {
        // A column that reads its own cells above, and one that reads its
        // own cells below: every cell is worked out, at any length.
        let n = 5_000u32;
        let numbers = HashMap::new();
        let mut formulas = HashMap::new();
        formulas.insert((0, 0), "1".to_owned());
        formulas.insert((n - 1, 1), "1".to_owned());
        for r in 1..n {
            formulas.insert((r, 0), format!("MAX(A$1:A{r})+1"));
            formulas.insert((r - 1, 1), format!("MAX(B{}:B${n})+1", r + 1));
        }
        let m = evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        });
        assert_eq!(m.len(), 2 * n as usize);
        assert_eq!(m.get(&(n - 1, 0)).copied(), Some(f64::from(n)));
        assert_eq!(m.get(&(0, 1)).copied(), Some(f64::from(n)));
        // Two-column ranges add both columns.
        let m = run(
            &[("A1", 1.0), ("B1", 2.0), ("A2", 3.0), ("B2", 4.0)],
            &[
                ("C1", "SUM(A1:B2)"),
                ("C2", "COUNT(A2:B9)"),
                ("C3", "AVERAGE(A1:B1)"),
            ],
        );
        assert_eq!(at(&m, "C1"), Some(10.0));
        assert_eq!(at(&m, "C2"), Some(2.0));
        assert_eq!(at(&m, "C3"), Some(1.5));
    }

    #[test]
    fn ranges_feed_every_function() {
        let m = run(
            &[("A1", -2.5), ("A2", 4.0), ("A3", 0.5)],
            &[
                ("B1", "MIN(A1:A3)"),
                ("B2", "MAX(A1:A3, 9)"),
                ("B3", "COUNT(A1:A3, C1:C9)"),
                ("B4", "PRODUCT(A1:A3)"),
                ("B5", "ABS(A1:A1)"),
                ("B6", "ROUND(A1:A1, 0)"),
                ("B7", "MIN(C1:C9)"),
                ("B8", "ABS(A1:A2)"),
                ("B9", "SUM(A1:A2)+SUM(A1:A3)"),
            ],
        );
        assert_eq!(at(&m, "B1"), Some(-2.5));
        assert_eq!(at(&m, "B2"), Some(9.0));
        assert_eq!(at(&m, "B3"), Some(3.0));
        assert_eq!(at(&m, "B4"), Some(-5.0));
        assert_eq!(at(&m, "B5"), Some(2.5));
        assert_eq!(at(&m, "B6"), Some(-3.0));
        assert_eq!(at(&m, "B7"), None);
        assert_eq!(at(&m, "B8"), None);
        assert_eq!(at(&m, "B9"), Some(3.5));
    }

    #[test]
    fn a_zero_wins_over_an_overflowing_product() {
        let m = run(
            &[("A1", 0.0), ("A2", 1e200), ("A3", 1e200), ("A4", 2.0)],
            &[
                ("B1", "PRODUCT(A1:A3)"),
                ("B2", "PRODUCT(A2:A3, A1)"),
                ("B3", "PRODUCT(A4:A4, 3)"),
            ],
        );
        assert_eq!(at(&m, "B1"), Some(0.0));
        assert_eq!(at(&m, "B2"), Some(0.0));
        assert_eq!(at(&m, "B3"), Some(6.0));
    }

    #[test]
    fn whole_columns_and_rows_are_read() {
        // Among the most common formulas in real sheets; they used to be
        // left as text because a whole column passed the range size cap.
        let m = run(
            &[
                ("A1", 2.0),
                ("A5", 3.0),
                ("A100000", 5.0),
                ("C2", 7.0),
                ("D2", 1.0),
            ],
            &[
                ("B1", "SUM(A:A)"),
                ("B2", "SUM($A:$A)*2"),
                ("B3", "SUM(A1:A1048576)"),
                ("B4", "COUNT(A:A, C:D)"),
                ("B5", "SUM(2:2)"),
                ("B6", "MAX(A:A)"),
                ("B7", "SUM(A1:A1048576, C:D)"),
                ("E1", "SUM(B:B)+SUM(E:E)"),
            ],
        );
        assert_eq!(at(&m, "B1"), Some(10.0));
        assert_eq!(at(&m, "B2"), Some(20.0));
        assert_eq!(at(&m, "B3"), Some(10.0));
        assert_eq!(at(&m, "B4"), Some(5.0));
        // Row 2 holds C2, D2 and the formula B2.
        assert_eq!(at(&m, "B5"), Some(28.0));
        assert_eq!(at(&m, "B6"), Some(5.0));
        // Columns A, C and D: 10 + 7 + 1.
        assert_eq!(at(&m, "B7"), Some(18.0));
        // A range holding its own cell is a cycle, as in any spreadsheet.
        assert_eq!(at(&m, "E1"), None);
    }

    #[test]
    fn conditional_sums_and_counts_are_worked_out() {
        let m = run(
            &[
                ("A1", 1.0),
                ("A2", 2.0),
                ("A3", 2.0),
                ("A4", 10.0),
                ("B1", 100.0),
                ("B2", 200.0),
                ("B3", 300.0),
                ("B4", 400.0),
                ("D1", 2.0),
            ],
            &[
                ("C1", "SUMIF(A:A, 2, B:B)"),
                ("C2", "SUMIF(A1:A4, \">=2\")"),
                ("C3", "COUNTIF(A:A, D1)"),
                ("C4", "AVERAGEIF(A:A, \"<10\", B:B)"),
                ("C5", "COUNTIF(A:A, \">99\")"),
                ("C6", "AVERAGEIF(A:A, \">99\")"),
                ("C7", "SUMIF(A:A, \"x*\")"),
                ("C8", "COUNTIF(A1:A4, \"=2\") + 1"),
            ],
        );
        assert_eq!(at(&m, "C1"), Some(500.0));
        assert_eq!(at(&m, "C2"), Some(14.0));
        assert_eq!(at(&m, "C3"), Some(2.0));
        assert_eq!(at(&m, "C4"), Some(200.0));
        assert_eq!(at(&m, "C5"), Some(0.0));
        // Nothing to average and text conditions: left as formula text.
        assert_eq!(at(&m, "C6"), None);
        assert_eq!(at(&m, "C7"), None);
        assert_eq!(at(&m, "C8"), Some(3.0));
    }

    #[test]
    fn whole_column_totals_on_a_big_sheet_are_quick() {
        let started = std::time::Instant::now();
        let mut numbers = HashMap::new();
        let mut formulas = HashMap::new();
        for r in 0..50_000u32 {
            numbers.insert((r, 0), f64::from(r % 7));
        }
        for r in 0..200u32 {
            formulas.insert((r, 2), format!("SUMIF(A:A, {})+SUM(A:A)", r % 7));
        }
        let m = evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        });
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(m.len(), 200);
        let total: f64 = (0..50_000u32).map(|r| f64::from(r % 7)).sum();
        // 50 000 = 7 × 7142 + 6: rows 0..=5 of the last week add one more.
        assert_eq!(m.get(&(3, 2)).copied(), Some(3.0 * 7143.0 + total));
    }

    #[test]
    fn a_conditional_sum_on_every_row_is_quick() {
        // Bn = SUMIF(A:A, ">k") on all 20 000 rows used to read the whole
        // column each time, so the read budget left most rows as text.
        let n = 20_000u32;
        let numbers: HashMap<Pos, f64> = (0..n).map(|r| ((r, 0), f64::from(r % 50))).collect();
        let formulas = (0..n)
            .map(|r| {
                (
                    (r, 1),
                    format!(
                        "SUMIF(A:A, \">{}\") + COUNTIF($A$1:$A${n}, {})",
                        r % 50,
                        r % 50
                    ),
                )
            })
            .collect();
        let started = std::time::Instant::now();
        let m = evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        });
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(m.len(), n as usize);
        // Each value 0..49 appears 400 times.
        for r in [0u32, 1, 2_500, 19_999] {
            let k = r % 50;
            let want: u32 = ((k + 1)..50).map(|v| v * 400).sum::<u32>() + 400;
            assert_eq!(m.get(&(r, 1)).copied(), Some(f64::from(want)), "row {r}");
        }
    }

    #[test]
    fn conditions_over_growing_and_shrinking_ranges_are_quick() {
        // Cn = COUNTIF(B$1:Bn, "<=500") + SUMIF(B$1:Bn, ">k", A$1:An), and
        // Dn = COUNTIF(Bn:B$20000, k): each range differs from the one above
        // by a row. Building an index for each used to be quadratic, so the
        // read budget left rows past 10 000 as formula text.
        let n = 20_000u32;
        let mut numbers = HashMap::new();
        let mut formulas = HashMap::new();
        for r in 0..n {
            numbers.insert((r, 0), 1.0);
            numbers.insert((r, 1), f64::from(r % 1000));
            let row = r + 1;
            formulas.insert(
                (r, 2),
                format!(
                    "COUNTIF(B$1:B{row}, \"<=500\") + SUMIF(B$1:B{row}, \">{}\", A$1:A{row})",
                    r % 7
                ),
            );
            formulas.insert((r, 3), format!("COUNTIF(B{row}:B${n}, {})", r % 1000));
        }
        let started = std::time::Instant::now();
        let m = evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        });
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(m.len(), 2 * n as usize);
        let b = |r: u32| f64::from(r % 1000);
        for r in [0u32, 1, 9_993, 9_994, 15_000, 19_999] {
            let rows = 0..=r;
            let le = rows.clone().filter(|&x| b(x) <= 500.0).count();
            let gt = rows.filter(|&x| b(x) > f64::from(r % 7)).count();
            assert_eq!(
                m.get(&(r, 2)).copied(),
                Some((le + gt) as f64),
                "C{}",
                r + 1
            );
            let eq = (r..n).filter(|&x| b(x) == b(r)).count();
            assert_eq!(m.get(&(r, 3)).copied(), Some(eq as f64), "D{}", r + 1);
        }
    }

    #[test]
    fn conditions_over_unrelated_ranges_are_quick() {
        // Cn = AVERAGEIF over a random range of B, averaging A, and
        // Dn = COUNTIF over another random range: no two ranges are alike.
        // One read budget for the whole sheet used to run out near row
        // 2 000, leaving the rest of C and the cheap column E as text.
        let n = 20_000u32;
        let mut seed = 0x2545_f491_u64;
        let mut next = |m: u32| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            u32::try_from((seed >> 33) % u64::from(m)).unwrap_or(0)
        };
        let mut numbers = HashMap::new();
        let mut formulas = HashMap::new();
        let mut spans = Vec::new();
        for r in 0..n {
            numbers.insert((r, 0), f64::from(r % 13));
            numbers.insert((r, 1), f64::from(r % 1000));
        }
        for r in 0..n {
            let (a, b) = (next(n), next(n));
            let (lo, hi) = (a.min(b), a.max(b));
            let (c, d) = (next(n), next(n));
            let (lo2, hi2) = (c.min(d), c.max(d));
            let k = next(1000);
            spans.push((lo, hi, lo2, hi2, k));
            formulas.insert(
                (r, 2),
                format!(
                    "AVERAGEIF(B{}:B{}, \">{k}\", A{}:A{})",
                    lo + 1,
                    hi + 1,
                    lo + 1,
                    hi + 1
                ),
            );
            formulas.insert(
                (r, 3),
                format!("COUNTIF(B{}:B{}, \"<{k}\")", lo2 + 1, hi2 + 1),
            );
            formulas.insert((r, 4), format!("A{}*2", r + 1));
        }
        let started = std::time::Instant::now();
        let m = evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &HashSet::new(),
        });
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        let b = |r: u32| r % 1000;
        for r in [0u32, 1, 2_033, 2_034, 9_999, 19_999] {
            let Some(&(lo, hi, lo2, hi2, k)) = spans.get(r as usize) else {
                continue;
            };
            let hits: Vec<u32> = (lo..=hi).filter(|&x| b(x) > k).collect();
            let want = (!hits.is_empty())
                .then(|| hits.iter().map(|&x| f64::from(x % 13)).sum::<f64>() / hits.len() as f64);
            let got = m.get(&(r, 2)).copied();
            match want {
                Some(w) => assert!(got.is_some_and(|g| (g - w).abs() < 1e-9), "C{}", r + 1),
                None => assert_eq!(got, None, "C{}", r + 1),
            }
            let lt = (lo2..=hi2).filter(|&x| b(x) < k).count();
            assert_eq!(m.get(&(r, 3)).copied(), Some(lt as f64), "D{}", r + 1);
        }
        for r in 0..n {
            assert_eq!(
                m.get(&(r, 4)).copied(),
                Some(f64::from(r % 13 * 2)),
                "E{}",
                r + 1
            );
        }
    }

    #[test]
    fn true_and_false_are_skipped_by_ranges() {
        // A1 = 5, A2 = TRUE, A3 = FALSE: spreadsheets give SUM 5, COUNT 1,
        // AVERAGE 5, while a formula naming A2 reads 1.
        let numbers = HashMap::from([
            ((0, 0), 5.0),
            ((1, 0), 1.0),
            ((2, 0), 0.0),
            ((0, 2), 1.0),
            ((1, 2), 1.0),
        ]);
        let logical = HashSet::from([(1, 0), (2, 0), (1, 2)]);
        let formulas = HashMap::from([
            ((0, 1), "SUM(A1:A3)".to_owned()),
            ((1, 1), "COUNT(A:A)".to_owned()),
            ((2, 1), "AVERAGE(A1:A3)".to_owned()),
            ((3, 1), "A2+1".to_owned()),
            ((4, 1), "COUNTIF(A:A, 1)".to_owned()),
            ((5, 1), "SUMIF(C1:C2, 1, A1:A2)".to_owned()),
        ]);
        let m = evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
            logical: &logical,
        });
        let b = |r: u32| m.get(&(r, 1)).copied();
        assert_eq!(b(0), Some(5.0));
        assert_eq!(b(1), Some(1.0));
        assert_eq!(b(2), Some(5.0));
        assert_eq!(b(3), Some(2.0));
        assert_eq!(b(4), Some(0.0));
        // C1 = 1 matches and adds A1; C2 is TRUE, so it doesn't match.
        assert_eq!(b(5), Some(5.0));
    }

    #[test]
    fn references_are_read() {
        assert_eq!(cell_ref("A1"), Some((0, 0)));
        assert_eq!(cell_ref("$AB$10"), Some((9, 27)));
        assert_eq!(cell_ref("A0"), None);
        assert_eq!(cell_ref("ABCD1"), None);
        assert_eq!(cell_ref("SUM"), None);
    }
}
