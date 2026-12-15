//! Tests of [`super`].

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::worker::pdf_text::Cell;

fn line(y: f32, cells: &[(f32, f32, &str)]) -> Line {
    let cells: Vec<Cell> = cells
        .iter()
        .map(|(l, r, t)| Cell {
            text: (*t).to_owned(),
            left: *l,
            right: *r,
        })
        .collect();
    Line {
        text: cells
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        left: cells.first().map_or(0.0, |c| c.left),
        right: cells.last().map_or(0.0, |c| c.right),
        y,
        size: 10.0,
        cells,
    }
}

fn page(lines: Vec<Line>) -> PageText {
    PageText {
        lines,
        height: 800.0,
        pics: Vec::new(),
    }
}

fn build(pages: &[PageText]) -> Vec<Block> {
    let drafts = paragraphs(pages);
    let mut b = Builder::new(&drafts, 10.0);
    for d in &drafts {
        b.draft(d);
    }
    b.finish()
}

fn text(b: &Block) -> String {
    crate::worker::doc::blocks_text_for_tests(std::slice::from_ref(b))
}

#[test]
fn markers() {
    assert_eq!(item_marker("1. First"), Some((true, 1, "First")));
    assert_eq!(item_marker("12) Twelve"), Some((true, 12, "Twelve")));
    assert_eq!(item_marker("\u{2022}Tight"), Some((false, 1, "Tight")));
    assert_eq!(item_marker("\u{25e6} Hollow"), Some((false, 1, "Hollow")));
    assert_eq!(item_marker("- dash"), Some((false, 1, "dash")));
    assert_eq!(item_marker("-5 degrees"), None);
    assert_eq!(item_marker("2026. A year"), None);
    assert_eq!(item_marker("1.5 litres"), None);
    assert_eq!(item_marker("Plain"), None);
}

#[test]
fn aligned_rows_become_a_table() {
    let blocks = build(&[page(vec![
        line(100.0, &[(72.0, 100.0, "Intro text that is a paragraph.")]),
        line(130.0, &[(72.0, 110.0, "Region"), (200.0, 260.0, "Revenue")]),
        line(150.0, &[(72.0, 100.0, "EMEA"), (220.0, 260.0, "1,204")]),
        // Wrapped text of the first cell.
        line(162.0, &[(72.0, 98.0, "and UK")]),
        line(182.0, &[(72.0, 120.0, "Americas"), (210.0, 260.0, "2,330")]),
        line(220.0, &[(72.0, 300.0, "After the table.")]),
    ])]);
    assert_eq!(blocks.len(), 3, "{blocks:#?}");
    let Block::Table { header, rows, .. } = &blocks[1] else {
        panic!("{blocks:#?}")
    };
    assert_eq!(header.len(), 2);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        text(&blocks[1]),
        "Region\tRevenue\nEMEA and UK\t1,204\nAmericas\t2,330"
    );
    assert_eq!(text(&blocks[2]), "After the table.");
}

#[test]
fn headers_join_the_numbers_below_them() {
    // "Qty" is left-aligned, its numbers right-aligned: no overlap.
    let blocks = build(&[page(vec![
        line(100.0, &[(72.0, 100.0, "Item"), (150.0, 170.0, "Qty")]),
        line(114.0, &[(72.0, 100.0, "Pens"), (190.0, 200.0, "12")]),
        line(128.0, &[(72.0, 100.0, "Ink"), (195.0, 200.0, "3")]),
    ])]);
    assert_eq!(text(&blocks[0]), "Item\tQty\nPens\t12\nInk\t3");
}

#[test]
fn prose_in_two_columns_is_not_a_table() {
    let long = "words that run on like the text of an article does";
    let blocks = build(&[page(vec![
        line(100.0, &[(72.0, 290.0, long), (310.0, 530.0, long)]),
        line(112.0, &[(72.0, 290.0, long), (310.0, 530.0, long)]),
        line(124.0, &[(72.0, 290.0, long), (310.0, 530.0, long)]),
    ])]);
    assert!(
        blocks.iter().all(|b| matches!(b, Block::Paragraph(_))),
        "{blocks:#?}"
    );
}

#[test]
fn tabbed_list_markers_are_a_list_not_a_table() {
    let blocks = build(&[page(vec![
        line(100.0, &[(72.0, 80.0, "1."), (100.0, 200.0, "First")]),
        line(114.0, &[(72.0, 80.0, "2."), (100.0, 200.0, "Second")]),
    ])]);
    assert!(
        matches!(&blocks[..], [Block::List { ordered: true, items, .. }] if items.len() == 2),
        "{blocks:#?}"
    );
}

#[test]
fn nested_lists_follow_the_indent() {
    let blocks = build(&[page(vec![
        line(100.0, &[(72.0, 200.0, "3. First")]),
        line(114.0, &[(90.0, 200.0, "\u{25e6} inner one")]),
        line(128.0, &[(90.0, 200.0, "\u{25e6} inner two")]),
        line(142.0, &[(72.0, 200.0, "4. Second")]),
        line(170.0, &[(72.0, 400.0, "Back to normal text.")]),
    ])]);
    let [
        Block::List {
            ordered: true,
            start: 3,
            items,
        },
        Block::Paragraph(_),
    ] = &blocks[..]
    else {
        panic!("{blocks:#?}")
    };
    assert_eq!(items.len(), 2);
    assert!(
        matches!(&items[0][..], [Block::Paragraph(_), Block::List { ordered: false, items, .. }] if items.len() == 2),
        "{items:#?}"
    );
    assert_eq!(text(&blocks[1]), "Back to normal text.");
}

#[test]
fn heading_levels_rank_by_size() {
    let mut big = line(100.0, &[(72.0, 300.0, "Title")]);
    big.size = 22.0;
    let mut mid = line(140.0, &[(72.0, 300.0, "Section")]);
    mid.size = 16.0;
    let body = line(170.0, &[(72.0, 300.0, "Body text.")]);
    let mut mid2 = line(200.0, &[(72.0, 300.0, "Next section")]);
    mid2.size = 16.2;
    let blocks = build(&[page(vec![big, mid, body, mid2])]);
    let levels: Vec<u8> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading(l, _) => Some(*l),
            _ => None,
        })
        .collect();
    assert_eq!(levels, [1, 2, 2]);
}
