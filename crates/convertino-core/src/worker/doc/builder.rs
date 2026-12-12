//! Builds a [`Document`] from the events a reader sees, taking care of
//! nesting limits, loose text and whitespace so each reader stays small.

use super::model::{
    Align, Block, Document, Inline, Inlines, MAX_DEPTH, Picture, blocks_to_inlines,
};
use super::picture::Budget;
use super::spans::{CellSpec, MAX_COLS, VMerge, expand_row, resolve};

/// Most footnotes one document keeps.
pub const MAX_NOTES: usize = 10_000;

/// What an open container will become.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// A heading of this level.
    Heading(u8),
    /// A paragraph.
    Paragraph,
    /// A list; `true` when numbered.
    List(bool),
    /// A list item.
    Item,
    /// A block quotation.
    Quote,
    /// A table.
    Table,
    /// A table row.
    Row,
    /// A table cell.
    Cell,
    /// Preformatted text.
    CodeBlock,
    /// Bold text.
    Strong,
    /// Italic text.
    Emph,
    /// A link to this address.
    Link(String),
    /// A footnote; ends as an [`Inline::Note`] in the text around it.
    Note,
}

impl Kind {
    fn is_inline(&self) -> bool {
        matches!(
            self,
            Kind::Heading(_) | Kind::Paragraph | Kind::Strong | Kind::Emph | Kind::Link(_)
        )
    }
}

#[derive(Debug)]
struct Frame {
    kind: Kind,
    blocks: Vec<Block>,
    inlines: Inlines,
    items: Vec<Vec<Block>>,
    rows: Vec<Vec<Inlines>>,
    /// An item opened its own list because none was open.
    implicit_list: bool,
    /// Table: alignment a reader stated outright.
    table_align: Option<Vec<Align>>,
    /// Table: each row's cell alignments, to find a column's usual one.
    row_aligns: Vec<Vec<Align>>,
    /// Row: this row's cell alignments so far. Cell: its own alignment.
    cell_aligns: Vec<Align>,
    /// Cell: its span. Row: the span of each cell so far.
    cell_spec: CellSpec,
    specs: Vec<CellSpec>,
    /// Table: (row, column, span) of each merged cell.
    merged: Vec<(usize, usize, CellSpec)>,
    /// Table: rows still to come that each column is taken for.
    busy: Vec<u16>,
}

impl Frame {
    fn new(kind: Kind) -> Self {
        Frame {
            kind,
            blocks: Vec::new(),
            inlines: Vec::new(),
            items: Vec::new(),
            rows: Vec::new(),
            implicit_list: false,
            table_align: None,
            row_aligns: Vec::new(),
            cell_aligns: Vec::new(),
            cell_spec: CellSpec::default(),
            specs: Vec::new(),
            merged: Vec::new(),
            busy: Vec::new(),
        }
    }
}

/// Collects blocks and inlines into a [`Document`].
#[derive(Debug)]
pub struct Builder {
    root: Frame,
    stack: Vec<Frame>,
    /// Containers refused for being too deep; their content joins the parent.
    overflow: usize,
    pictures: Budget,
    /// Footnotes kept so far.
    notes: usize,
}

impl Default for Builder {
    fn default() -> Self {
        Builder {
            root: Frame::new(Kind::Quote),
            stack: Vec::new(),
            overflow: 0,
            pictures: Budget::default(),
            notes: 0,
        }
    }
}

/// Each column's most common stated alignment; `Default` when the unstated
/// cells outnumber every stated kind.
fn usual_aligns(rows: &[Vec<Align>]) -> Vec<Align> {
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

/// Trims whitespace and line breaks from both ends of inline content.
fn trim(mut v: Inlines) -> Inlines {
    while matches!(v.last(), Some(Inline::LineBreak)) {
        v.pop();
    }
    while matches!(v.first(), Some(Inline::LineBreak)) {
        v.remove(0);
    }
    if let Some(Inline::Text(t)) = v.first_mut() {
        *t = t.trim_start().to_owned();
    }
    if let Some(Inline::Text(t)) = v.last_mut() {
        *t = t.trim_end().to_owned();
    }
    v.retain(|i| !matches!(i, Inline::Text(t) if t.is_empty()));
    v
}

impl Builder {
    /// A fresh builder.
    pub fn new() -> Self {
        Self::default()
    }

    fn top(&mut self) -> &mut Frame {
        match self.stack.last_mut() {
            Some(f) => f,
            None => &mut self.root,
        }
    }

    /// Opens a container.
    pub fn begin(&mut self, kind: Kind) {
        let needs_list = kind == Kind::Item && !matches!(self.top().kind, Kind::List(_));
        let room = MAX_DEPTH.saturating_sub(self.stack.len() + 1);
        if room < usize::from(needs_list) + 1 {
            self.overflow += 1;
            return;
        }
        let mut frame = Frame::new(kind);
        if needs_list {
            self.stack.push(Frame::new(Kind::List(false)));
            frame.implicit_list = true;
        }
        self.stack.push(frame);
    }

    /// Whether the innermost open container is of this kind.
    pub fn in_kind(&self, f: impl Fn(&Kind) -> bool) -> bool {
        self.overflow == 0 && f(&self.stack.last().map_or(&self.root, |x| x).kind)
    }

    /// Closes the innermost container.
    pub fn end(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        let Some(mut f) = self.stack.pop() else {
            return;
        };
        let implicit = f.implicit_list;
        match f.kind.clone() {
            Kind::Heading(l) => {
                let i = trim(std::mem::take(&mut f.inlines));
                if !i.is_empty() {
                    self.push_block(Block::Heading(l.clamp(1, 6), i));
                }
            }
            Kind::Paragraph => {
                // Pictures found inside the paragraph come out before the
                // text that follows them.
                for b in std::mem::take(&mut f.blocks) {
                    self.push_block(b);
                }
                let i = trim(std::mem::take(&mut f.inlines));
                if !i.is_empty() {
                    self.push_block(Block::Paragraph(i));
                }
            }
            Kind::List(ordered) => {
                if !f.items.is_empty() {
                    self.push_block(Block::List {
                        ordered,
                        items: f.items,
                    });
                }
            }
            Kind::Item => {
                let blocks = self.take_blocks(&mut f);
                self.top().items.push(blocks);
                if implicit {
                    // The list was opened for this item only.
                    self.end();
                }
            }
            Kind::Quote => {
                let blocks = self.take_blocks(&mut f);
                if !blocks.is_empty() {
                    self.push_block(Block::Quote(blocks));
                }
            }
            Kind::Cell => {
                let mut cell = Vec::new();
                let blocks = self.take_blocks(&mut f);
                blocks_to_inlines(blocks, &mut cell);
                let cell = trim(cell);
                let align = f.cell_aligns.first().copied().unwrap_or_default();
                let spec = f.cell_spec;
                let top = self.top();
                if let Some(row) = top.rows.last_mut() {
                    row.push(cell);
                } else {
                    top.rows.push(vec![cell]);
                }
                top.cell_aligns.push(align);
                top.specs.push(spec);
            }
            Kind::Row => {
                let cells = f.rows.pop().unwrap_or_default();
                let aligns = std::mem::take(&mut f.cell_aligns);
                let specs = std::mem::take(&mut f.specs);
                let top = self.top();
                let row = top.rows.len();
                let (cells, aligns) =
                    expand_row(cells, aligns, &specs, row, &mut top.merged, &mut top.busy);
                top.rows.push(cells);
                top.row_aligns.push(aligns);
            }
            Kind::Table => {
                let mut rows: Vec<Vec<Inlines>> = f.rows;
                let aligns = std::mem::take(&mut f.row_aligns);
                let align = f
                    .table_align
                    .take()
                    .unwrap_or_else(|| usual_aligns(&aligns));
                let mut merged = std::mem::take(&mut f.merged);
                // Rows dropped for being empty shift the ones after them.
                let mut kept = 0;
                let mut at = Vec::with_capacity(rows.len());
                for r in &rows {
                    at.push(kept);
                    kept += usize::from(!r.is_empty());
                }
                for m in &mut merged {
                    m.0 = at.get(m.0).copied().unwrap_or(usize::MAX);
                }
                rows.retain(|r| !r.is_empty());
                if !rows.is_empty() {
                    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
                    let spans = resolve(&merged, rows.len(), ncols);
                    let header = rows.remove(0);
                    self.push_block(Block::Table {
                        header,
                        rows,
                        align,
                        spans,
                    });
                }
            }
            Kind::CodeBlock => {
                let text = super::model::inline_text(&f.inlines);
                let text = text.trim_end_matches('\n').to_owned();
                if !text.trim().is_empty() {
                    self.push_block(Block::CodeBlock(text));
                }
            }
            Kind::Note => {
                let blocks = self.take_blocks(&mut f);
                // Notes inside notes are dropped, and so are those past the cap.
                self.note(blocks);
            }
            Kind::Strong | Kind::Emph | Kind::Link(_) => {
                let i = std::mem::take(&mut f.inlines);
                if i.is_empty() {
                    return;
                }
                let node = match f.kind {
                    Kind::Strong => Inline::Strong(i),
                    Kind::Emph => Inline::Emph(i),
                    Kind::Link(url) => Inline::Link { text: i, url },
                    _ => return,
                };
                self.top().inlines.push(node);
            }
        }
    }

    /// Takes a frame's blocks, with loose inline text made a paragraph.
    fn take_blocks(&mut self, f: &mut Frame) -> Vec<Block> {
        let loose = trim(std::mem::take(&mut f.inlines));
        let mut blocks = std::mem::take(&mut f.blocks);
        if !loose.is_empty() {
            blocks.push(Block::Paragraph(loose));
        }
        blocks
    }

    /// Adds a finished block to the open container.
    pub fn push_block(&mut self, b: Block) {
        let top = self.top();
        if top.kind.is_inline() {
            let mut flat = Vec::new();
            blocks_to_inlines(vec![b], &mut flat);
            if !top.inlines.is_empty() && !flat.is_empty() {
                top.inlines.push(Inline::LineBreak);
            }
            top.inlines.extend(flat);
            return;
        }
        if matches!(
            top.kind,
            Kind::Table | Kind::Row | Kind::List(_) | Kind::CodeBlock
        ) {
            // Content that does not belong here is dropped; text is kept as a
            // paragraph in the nearest cell or item when one exists.
            return;
        }
        let loose = trim(std::mem::take(&mut top.inlines));
        if !loose.is_empty() {
            top.blocks.push(Block::Paragraph(loose));
        }
        top.blocks.push(b);
    }

    /// Ends the current run of loose text, as a block boundary does.
    pub fn break_flow(&mut self) {
        let top = self.top();
        if top.kind.is_inline() || matches!(top.kind, Kind::Table | Kind::Row | Kind::List(_)) {
            return;
        }
        let loose = trim(std::mem::take(&mut top.inlines));
        if !loose.is_empty() {
            top.blocks.push(Block::Paragraph(loose));
        }
    }

    /// Adds text to the open container.
    pub fn text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let top = self.top();
        if matches!(top.kind, Kind::Table | Kind::Row | Kind::List(_)) {
            if !s.trim().is_empty() && self.stack.len() + 1 < MAX_DEPTH {
                // Stray text between rows or items: keep it as a paragraph.
                self.begin(Kind::Paragraph);
                self.text(s);
                self.end();
            }
            return;
        }
        match top.inlines.last_mut() {
            Some(Inline::Text(t)) => t.push_str(s),
            _ => top.inlines.push(Inline::Text(s.to_owned())),
        }
    }

    /// Adds code in a line of text.
    pub fn code(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let top = self.top();
        if top.kind == Kind::CodeBlock {
            self.text(s);
        } else if !matches!(top.kind, Kind::Table | Kind::Row | Kind::List(_)) {
            top.inlines.push(Inline::Code(s.to_owned()));
        }
    }

    /// Adds a finished footnote to the text being built. Ignored inside
    /// notes, beyond [`MAX_NOTES`] and where no text can go.
    pub fn note(&mut self, blocks: Vec<Block>) {
        let top = self.top();
        if matches!(
            top.kind,
            Kind::Table | Kind::Row | Kind::List(_) | Kind::CodeBlock
        ) || self.stack.iter().any(|x| x.kind == Kind::Note)
        {
            return;
        }
        self.push_note(blocks);
    }

    fn push_note(&mut self, blocks: Vec<Block>) {
        if self.notes >= MAX_NOTES || blocks.is_empty() {
            return;
        }
        self.notes += 1;
        self.top().inlines.push(Inline::Note(blocks));
    }

    /// States the alignment of the open cell (the first one said counts).
    pub fn cell_align(&mut self, a: Align) {
        if let Some(f) = self.stack.iter_mut().rev().find(|f| f.kind == Kind::Cell)
            && f.cell_aligns.is_empty()
        {
            f.cell_aligns.push(a);
        }
    }

    /// States how many columns and rows the open cell covers. With `pad`
    /// the covered cells are added after it; readers whose format lists
    /// them (ODT) leave it off.
    pub fn cell_span(&mut self, cols: usize, rows: usize, pad: bool) {
        if let Some(f) = self.stack.iter_mut().rev().find(|f| f.kind == Kind::Cell) {
            f.cell_spec.cols = cols.clamp(1, MAX_COLS) as u16;
            f.cell_spec.rows = rows.clamp(1, MAX_COLS) as u16;
            f.cell_spec.pad = pad;
        }
    }

    /// States that the open cell starts or continues a vertical merge.
    pub fn cell_vmerge(&mut self, restart: bool) {
        if let Some(f) = self.stack.iter_mut().rev().find(|f| f.kind == Kind::Cell) {
            f.cell_spec.vmerge = if restart {
                VMerge::Restart
            } else {
                VMerge::Continue
            };
        }
    }

    /// States the column alignment of the open table outright.
    pub fn table_align(&mut self, a: Vec<Align>) {
        if let Some(f) = self.stack.iter_mut().rev().find(|f| f.kind == Kind::Table) {
            f.table_align = Some(a);
        }
    }

    /// Adds a forced line break.
    pub fn line_break(&mut self) {
        let top = self.top();
        if top.kind == Kind::CodeBlock {
            self.text("\n");
        } else if !matches!(top.kind, Kind::Table | Kind::Row | Kind::List(_)) {
            top.inlines.push(Inline::LineBreak);
        }
    }

    /// Adds a horizontal rule.
    pub fn rule(&mut self) {
        self.push_block(Block::Rule);
    }

    /// Adds a picture's description.
    pub fn image(&mut self, alt: &str) {
        let alt = alt.trim();
        if self.top().kind.is_inline() {
            if !alt.is_empty() {
                self.text(&format!("[{alt}]"));
            }
        } else if !alt.is_empty() {
            self.push_block(Block::Image(super::Picture::alt_only(alt)));
        }
    }

    /// Whether the document may still keep another picture's bytes.
    pub fn picture_room(&self) -> bool {
        self.pictures.has_room()
    }

    /// Whether a picture of `bytes` still fits the document's budget.
    pub fn picture_allows(&self, bytes: usize) -> bool {
        self.pictures.allows(bytes)
    }

    /// Adds a picture. One that is over the document's budget keeps only
    /// its description. Inside a paragraph the picture ends up before the
    /// paragraph's remaining text.
    pub fn picture(&mut self, mut pic: Picture) {
        if let Some((_, d)) = &pic.data {
            if self.pictures.allows(d.len()) {
                self.pictures.take(d.len());
            } else {
                pic.data = None;
            }
        }
        if pic.data.is_none() {
            return self.image(&pic.alt);
        }
        // Look through emphasis and links for the paragraph they sit in.
        let mut idx = self.stack.len();
        while idx > 0
            && self
                .stack
                .get(idx - 1)
                .is_some_and(|f| matches!(f.kind, Kind::Strong | Kind::Emph | Kind::Link(_)))
        {
            idx -= 1;
        }
        let top_level = idx == self.stack.len();
        let at = idx.checked_sub(1).and_then(|i| self.stack.get_mut(i));
        match at {
            Some(f) if f.kind == Kind::Paragraph => {
                let loose = trim(std::mem::take(&mut f.inlines));
                if !loose.is_empty() {
                    f.blocks.push(Block::Paragraph(loose));
                }
                f.blocks.push(Block::Image(pic));
            }
            Some(f) if f.kind.is_inline() => self.image(&pic.alt),
            _ if top_level => self.push_block(Block::Image(pic)),
            _ => self.image(&pic.alt),
        }
    }

    /// Closes everything and returns the blocks.
    pub fn finish(mut self, title: &str) -> Document {
        while !self.stack.is_empty() || self.overflow > 0 {
            self.end();
        }
        let mut root = std::mem::replace(&mut self.root, Frame::new(Kind::Quote));
        let blocks = self.take_blocks(&mut root);
        Document {
            title: title.to_owned(),
            blocks,
        }
    }
}

/// Joins neighbouring quotation paragraphs into one quotation and
/// neighbouring code paragraphs into one code block.
pub fn merge_runs(blocks: Vec<Block>, depth: usize) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    for b in blocks {
        match (out.last_mut(), b) {
            (Some(Block::Quote(prev)), Block::Quote(more)) => prev.extend(more),
            (Some(Block::CodeBlock(prev)), Block::CodeBlock(more)) => {
                prev.push('\n');
                prev.push_str(&more);
            }
            (_, b) => out.push(b),
        }
    }
    if depth >= MAX_DEPTH {
        return out;
    }
    out.into_iter()
        .map(|b| match b {
            Block::Quote(c) => Block::Quote(merge_runs(c, depth + 1)),
            Block::List { ordered, items } => Block::List {
                ordered,
                items: items
                    .into_iter()
                    .map(|i| merge_runs(i, depth + 1))
                    .collect(),
            },
            other => other,
        })
        .collect()
}
