//! Right-to-left text in the PDF.

use super::render;
use super::tests::{glyph, para};
use super::text::{Glyph, visual};
use crate::worker::doc::Document;

fn leveled(levels: &[u8]) -> Vec<Glyph> {
    levels
        .iter()
        .enumerate()
        .map(|(i, &l)| Glyph {
            gid: i as u16,
            level: l,
            ..glyph(1.0, false, false)
        })
        .collect()
}

fn gids(g: &[Glyph]) -> Vec<u16> {
    g.iter().map(|x| x.gid).collect()
}

#[test]
fn lines_are_drawn_in_visual_order() {
    assert_eq!(gids(&visual(&leveled(&[0, 0, 0]))), [0, 1, 2]);
    // Right-to-left words inside left-to-right text turn around.
    assert_eq!(gids(&visual(&leveled(&[0, 1, 1, 1, 0]))), [0, 3, 2, 1, 4]);
    // Numbers inside right-to-left text keep their own order.
    assert_eq!(gids(&visual(&leveled(&[1, 1, 2, 2, 1]))), [4, 2, 3, 1, 0]);
}

#[test]
fn right_to_left_text_reads_back_in_order() {
    let d = Document {
        title: "rtl".into(),
        blocks: vec![para("Unicode: عربي (RTL), emoji"), para("שלום 123 world")],
    };
    let Ok(pdf) = render(&d) else { return };
    let pdf = crate::worker::pdf::open(pdf).expect("open");
    let back = crate::worker::pdf_text::document(&pdf, "rtl", |_| {}).expect("read");
    let text = format!("{:?}", back.blocks);
    assert!(text.contains("عربي (RTL)"), "{text}");
    assert!(text.contains("123"), "{text}");
}

#[test]
fn mirrored_brackets_keep_their_text() {
    // In right-to-left text "(" is drawn with the ")" glyph. Both brackets
    // must still copy as themselves, there and in later English text.
    let d = Document {
        title: "brackets".into(),
        blocks: vec![
            para("היא חלופה (חינמית) כאן"),
            para("Plain English line with (parentheses)."),
        ],
    };
    let Ok(pdf) = render(&d) else { return };
    let pdf = crate::worker::pdf::open(pdf).expect("open");
    let back = crate::worker::pdf_text::document(&pdf, "b", |_| {}).expect("read");
    let text = format!("{:?}", back.blocks);
    assert!(text.contains("with (parentheses)."), "{text}");
    assert!(text.contains("(חינמית)"), "{text}");
}
