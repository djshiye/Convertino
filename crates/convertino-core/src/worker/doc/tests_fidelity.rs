//! List start numbers, strikethrough, task lists and line-break spacing
//! through every reader and writer.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::model::{Block, Inline};
use super::*;

const VIA: [Format; 4] = [Format::Docx, Format::Odt, Format::Html, Format::Markdown];

fn md(text: &str) -> Document {
    read(Format::Markdown, text.as_bytes(), "T").unwrap()
}

fn round(doc: &Document, via: Format) -> Document {
    read(via, &write(via, doc).unwrap(), "T").unwrap()
}

fn md_text(doc: &Document) -> String {
    md_write::write(doc)
}

fn first_list(d: &Document) -> (bool, u32) {
    match d.blocks.iter().find(|b| matches!(b, Block::List { .. })) {
        Some(Block::List { ordered, start, .. }) => (*ordered, *start),
        _ => panic!("no list in {d:?}"),
    }
}

fn strikes(items: &[Inline]) -> bool {
    items.iter().any(|i| match i {
        Inline::Strike(_) => true,
        Inline::Strong(c) | Inline::Emph(c) => strikes(c),
        _ => false,
    })
}

#[test]
fn a_list_start_number_survives_every_format() {
    let d = md("5. a\n6. b\n");
    assert_eq!(first_list(&d), (true, 5));
    for via in VIA {
        let back = round(&d, via);
        assert_eq!(first_list(&back), (true, 5), "{via:?}");
        assert_eq!(md_text(&back).trim(), "5. a\n6. b", "{via:?}");
    }
    // A list that starts at one writes no start at all.
    let one = md("1. a\n2. b\n");
    assert_eq!(first_list(&one), (true, 1));
    let html = String::from_utf8(write(Format::Html, &one).unwrap()).unwrap();
    assert!(!html.contains("start"), "{html}");
    assert!(
        String::from_utf8(write(Format::Html, &d).unwrap())
            .unwrap()
            .contains("<ol start=\"5\">")
    );
    // Bullets stay bullets.
    assert!(!first_list(&round(&md("- a\n- b\n"), Format::Docx)).0);
}

#[test]
fn each_docx_list_gets_its_own_start() {
    let d = md("3. a\n4. b\n\ntext\n\n1. x\n2. y\n\ntext\n\n9. z\n");
    let back = round(&d, Format::Docx);
    let starts: Vec<u32> = back
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::List { start, .. } => Some(*start),
            _ => None,
        })
        .collect();
    assert_eq!(starts, [3, 1, 9]);
}

#[test]
fn a_nested_numbered_list_keeps_its_start() {
    let leaf = |t: &str| vec![Block::Paragraph(vec![Inline::Text(t.into())])];
    let mut top = leaf("top");
    top.push(Block::List {
        ordered: true,
        start: 5,
        items: vec![leaf("deep"), leaf("deeper")],
    });
    let d = Document {
        title: "T".into(),
        blocks: vec![Block::List {
            ordered: false,
            start: 1,
            items: vec![top],
        }],
    };
    for via in VIA {
        let back = round(&d, via);
        assert_eq!(
            md_text(&back).trim(),
            "- top\n\n  5. deep\n  6. deeper",
            "{via:?}"
        );
    }
}

#[test]
fn strikethrough_survives_every_format() {
    let d = md("Text with ~~strike~~ here.\n");
    let Block::Paragraph(p) = &d.blocks[0] else {
        panic!("{d:?}")
    };
    assert!(strikes(p), "{p:?}");
    for via in VIA {
        let back = round(&d, via);
        let Block::Paragraph(p) = &back.blocks[0] else {
            panic!("{via:?}: {back:?}")
        };
        assert!(strikes(p), "{via:?}: {p:?}");
        assert_eq!(
            md_text(&back).trim(),
            "Text with ~~strike~~ here.",
            "{via:?}"
        );
    }
}

#[test]
fn html_strike_tags_all_read_as_strikethrough() {
    for tag in ["s", "del", "strike"] {
        let html = format!("<p>a <{tag}>b</{tag}> c</p>");
        let d = read(Format::Html, html.as_bytes(), "T").unwrap();
        assert_eq!(md_text(&d).trim(), "a ~~b~~ c", "{tag}");
    }
    let out = String::from_utf8(write(Format::Html, &md("~~x~~")).unwrap()).unwrap();
    assert!(out.contains("<s>x</s>"), "{out}");
}

#[test]
fn strikethrough_is_written_as_word_and_odt_expect() {
    let d = md("~~x~~");
    let docx = write(Format::Docx, &d).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
    let xml = xml_part(&mut zip, "word/document.xml").unwrap().unwrap();
    assert!(xml.contains("<w:strike/>"), "{xml}");
    let odt = write(Format::Odt, &d).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(odt)).unwrap();
    let xml = xml_part(&mut zip, "content.xml").unwrap().unwrap();
    assert!(xml.contains("text-line-through-style=\"solid\""), "{xml}");
}

#[test]
fn task_lists_show_a_box_and_come_back_as_markdown() {
    let d = md("- [ ] task open\n- [x] task done\n");
    let Block::List { items, .. } = &d.blocks[0] else {
        panic!("{d:?}")
    };
    assert_eq!(model::blocks_text(&items[0]), "\u{2610} task open");
    assert_eq!(model::blocks_text(&items[1]), "\u{2611} task done");
    for via in VIA {
        let back = round(&d, via);
        assert_eq!(
            md_text(&back).trim(),
            "- [ ] task open\n- [x] task done",
            "{via:?}"
        );
    }
    // Ordinary text is left alone.
    assert_eq!(
        md_text(&md("- [not a task] x\n")).trim(),
        "- \\[not a task\\] x"
    );
}

#[test]
fn a_hard_break_through_html_adds_no_space() {
    let d = md("Line one  \nline two after a hard break.\n");
    let back = round(&d, Format::Html);
    assert_eq!(
        md_text(&back).trim(),
        "Line one  \nline two after a hard break."
    );
    let d = read(Format::Html, b"<p>a<br>\n   <em> b</em><br>c</p>", "T").unwrap();
    assert_eq!(md_text(&d).trim(), "a  \n*b*  \nc");
    // Spaces elsewhere are still kept.
    let d = read(Format::Html, b"<p>a <b>b</b> c</p>", "T").unwrap();
    assert_eq!(md_text(&d).trim(), "a **b** c");
}
