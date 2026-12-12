//! Footnotes, inline code, quotations and table alignment across formats.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::model::{Align, Block, Inline};
use super::pkg::Pkg;
use super::*;

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";

fn run(text: &str) -> String {
    format!("<w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
}

fn cell(text: &str, jc: &str) -> String {
    format!(
        "<w:tc><w:p><w:pPr><w:jc w:val=\"{jc}\"/></w:pPr>{}</w:p></w:tc>",
        run(text)
    )
}

/// A DOCX in the shape Pandoc makes: footnote, code run, block text, table.
fn pandoc_like_docx() -> Vec<u8> {
    let body = format!(
        "<w:p>{}<w:r><w:rPr><w:rStyle w:val=\"VerbatimChar\"/></w:rPr><w:t>inline code</w:t></w:r>{}<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"21\"/></w:r></w:p>\
<w:p><w:pPr><w:pStyle w:val=\"BlockText\"/></w:pPr>{}</w:p>\
<w:p><w:pPr><w:pStyle w:val=\"BlockText\"/></w:pPr>{}</w:p>\
<w:p><w:pPr><w:pStyle w:val=\"SourceCode\"/></w:pPr><w:r><w:rPr><w:rStyle w:val=\"VerbatimChar\"/></w:rPr><w:t>let a = 1;</w:t></w:r></w:p>\
<w:p><w:pPr><w:pStyle w:val=\"SourceCode\"/></w:pPr><w:r><w:rPr><w:rStyle w:val=\"VerbatimChar\"/></w:rPr><w:t>let b = 2;</w:t></w:r></w:p>\
<w:tbl><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr></w:tbl>",
        run("Text with "),
        run(" and a note."),
        run("A blockquote"),
        run("second line"),
        cell("Name", "left"),
        cell("Amount", "right"),
        cell("Flag", "center"),
        cell("EMEA", "left"),
        cell("1,204", "right"),
        cell("x", "center"),
        cell("APAC", "left"),
        cell("980", "right"),
        cell("y", "center"),
    );
    let doc =
        format!("<?xml version=\"1.0\"?><w:document {W}><w:body>{body}</w:body></w:document>");
    let notes = format!(
        "<?xml version=\"1.0\"?><w:footnotes {W}>\
<w:footnote w:type=\"separator\" w:id=\"-1\"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>\
<w:footnote w:type=\"continuationSeparator\" w:id=\"0\"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>\
<w:footnote w:id=\"21\"><w:p><w:pPr><w:pStyle w:val=\"FootnoteText\"/></w:pPr><w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r>{}</w:p></w:footnote></w:footnotes>",
        run(" The footnote text.")
    );
    let mut pkg = Pkg::new();
    pkg.add("word/document.xml", &doc).unwrap();
    pkg.add("word/footnotes.xml", &notes).unwrap();
    pkg.finish().unwrap()
}

fn md_of(doc: &Document) -> String {
    String::from_utf8(write(Format::Markdown, doc).unwrap()).unwrap()
}

#[test]
fn docx_reads_notes_code_quotes_and_alignment() {
    let d = read(Format::Docx, &pandoc_like_docx(), "T").unwrap();
    let kinds: Vec<&str> = d
        .blocks
        .iter()
        .map(|b| match b {
            Block::Paragraph(_) => "p",
            Block::Quote(_) => "quote",
            Block::CodeBlock(_) => "code",
            Block::Table { .. } => "table",
            _ => "?",
        })
        .collect();
    assert_eq!(kinds, ["p", "quote", "code", "table"], "{d:?}");
    let Block::Quote(q) = &d.blocks[1] else {
        panic!()
    };
    assert_eq!(q.len(), 2);
    assert!(matches!(&d.blocks[2], Block::CodeBlock(c) if c == "let a = 1;\nlet b = 2;"));
    let Block::Table { align, .. } = &d.blocks[3] else {
        panic!()
    };
    assert_eq!(align, &[Align::Left, Align::Right, Align::Center]);
    let Block::Paragraph(p) = &d.blocks[0] else {
        panic!()
    };
    assert!(
        p.iter()
            .any(|i| matches!(i, Inline::Code(c) if c == "inline code"))
    );
    let note = p.iter().find_map(|i| match i {
        Inline::Note(b) => Some(model::blocks_text(b)),
        _ => None,
    });
    assert_eq!(note.as_deref(), Some("The footnote text."));
}

#[test]
fn docx_to_markdown_keeps_everything() {
    let d = read(Format::Docx, &pandoc_like_docx(), "T").unwrap();
    let md = md_of(&d);
    assert!(md.contains("`inline code`"), "{md}");
    assert!(md.contains("> A blockquote"), "{md}");
    assert!(
        md.contains("|:---|---:|:---:|") || md.contains("| :--- | ---: | :---: |"),
        "{md}"
    );
    assert!(md.contains("and a note.[^1]"), "{md}");
    assert!(md.contains("[^1]: The footnote text."), "{md}");
}

#[test]
fn markdown_round_trip_keeps_notes_and_alignment() {
    let src = "Hello[^a] and `x`.\n\n| L | R | C |\n|:--|--:|:-:|\n| 1 | 2 | 3 |\n\n[^a]: First para.\n\n    Second para.\n";
    let d = read(Format::Markdown, src.as_bytes(), "T").unwrap();
    let Block::Paragraph(p) = &d.blocks[0] else {
        panic!("{d:?}")
    };
    let Some(Inline::Note(n)) = p.iter().find(|i| matches!(i, Inline::Note(_))) else {
        panic!("{p:?}")
    };
    assert_eq!(n.len(), 2);
    let Block::Table { align, .. } = &d.blocks[1] else {
        panic!()
    };
    assert_eq!(align, &[Align::Left, Align::Right, Align::Center]);
    let out = md_of(&d);
    assert!(out.contains("Hello[^1]"), "{out}");
    assert!(
        out.contains("[^1]: First para.\n\n    Second para."),
        "{out}"
    );
    let back = read(Format::Markdown, out.as_bytes(), "T").unwrap();
    assert_eq!(back.blocks, d.blocks);
}

#[test]
fn code_with_backticks_gets_a_longer_fence() {
    let d = Document {
        title: "T".into(),
        blocks: vec![Block::Paragraph(vec![Inline::Code("a``b".into())])],
    };
    assert!(md_of(&d).starts_with("```a``b```"), "{}", md_of(&d));
}

#[test]
fn docx_round_trip_has_real_footnotes() {
    let d = read(Format::Docx, &pandoc_like_docx(), "T").unwrap();
    let bytes = write(Format::Docx, &d).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let notes = super::xml::part(&mut zip, "word/footnotes.xml")
        .unwrap()
        .expect("footnotes.xml");
    assert!(notes.contains("The footnote text."), "{notes}");
    assert!(notes.contains("w:id=\"-1\"") && notes.contains("w:id=\"0\""));
    let types = super::xml::part(&mut zip, "[Content_Types].xml")
        .unwrap()
        .unwrap();
    assert!(types.contains("wordprocessingml.footnotes+xml"));
    let main = super::xml::part(&mut zip, "word/document.xml")
        .unwrap()
        .unwrap();
    assert!(main.contains("<w:footnoteReference w:id=\"1\"/>"));
    assert!(main.contains("<w:jc w:val=\"right\"/>"));
    let back = read(Format::Docx, &bytes, "T").unwrap();
    assert_eq!(back.blocks[..3], d.blocks[..3]);
}

#[test]
fn odt_round_trip_keeps_notes_alignment_and_code() {
    let d = read(Format::Docx, &pandoc_like_docx(), "T").unwrap();
    let back = read(Format::Odt, &write(Format::Odt, &d).unwrap(), "T").unwrap();
    assert_eq!(back.blocks[0], d.blocks[0]);
    assert!(matches!(back.blocks[1], Block::Quote(_)), "{back:?}");
    let (Block::Table { align: a, .. }, Block::Table { align: b, .. }) =
        (&back.blocks[3], &d.blocks[3])
    else {
        panic!("{back:?}")
    };
    assert_eq!(a, b);
}

#[test]
fn html_writes_notes_and_alignment_and_reads_alignment() {
    let d = read(Format::Docx, &pandoc_like_docx(), "T").unwrap();
    let html = String::from_utf8(write(Format::Html, &d).unwrap()).unwrap();
    assert!(
        html.contains("<sup><a href=\"#fn1\" id=\"fnref1\">1</a></sup>"),
        "{html}"
    );
    assert!(
        html.contains("<li id=\"fn1\"><p>The footnote text."),
        "{html}"
    );
    assert!(
        html.contains("<td style=\"text-align:right\">1,204</td>"),
        "{html}"
    );
    let back = read(Format::Html, html.as_bytes(), "T").unwrap();
    let Block::Table { align, .. } = &back
        .blocks
        .iter()
        .find(|b| matches!(b, Block::Table { .. }))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(align, &[Align::Left, Align::Right, Align::Center]);
}

#[test]
fn notes_are_capped_and_never_nest() {
    let mut src = String::new();
    for i in 0..10_050 {
        src.push_str(&format!("x[^{i}] "));
    }
    src.push('\n');
    for i in 0..10_050 {
        src.push_str(&format!("\n[^{i}]: n{i}\n"));
    }
    let d = read(Format::Markdown, src.as_bytes(), "T").unwrap();
    let Block::Paragraph(p) = &d.blocks[0] else {
        panic!()
    };
    assert_eq!(
        p.iter().filter(|i| matches!(i, Inline::Note(_))).count(),
        10_000
    );
    let nested = "a[^1]\n\n[^1]: inner[^2]\n\n[^2]: deep\n";
    let d = read(Format::Markdown, nested.as_bytes(), "T").unwrap();
    let Block::Paragraph(p) = &d.blocks[0] else {
        panic!()
    };
    let Some(Inline::Note(n)) = p.iter().find(|i| matches!(i, Inline::Note(_))) else {
        panic!()
    };
    assert!(!format!("{n:?}").contains("Note("));
}

#[test]
fn docx_to_pdf_shows_the_footnote() {
    let d = read(Format::Docx, &pandoc_like_docx(), "T").unwrap();
    match write(Format::Pdf, &d) {
        Ok(pdf) => crate::worker::pdf_out::assert_text_extracts(
            &pdf,
            &["The footnote text.", "Notes", "inline code"],
        ),
        Err(e) => assert_eq!(e, crate::protocol::WorkerError::NoFonts),
    }
}
