//! Tidying of finished blocks after a reader is done.

use super::model::{Block, MAX_DEPTH};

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
            Block::List {
                ordered,
                start,
                items,
            } => Block::List {
                ordered,
                start,
                items: items
                    .into_iter()
                    .map(|i| merge_runs(i, depth + 1))
                    .collect(),
            },
            other => other,
        })
        .collect()
}
