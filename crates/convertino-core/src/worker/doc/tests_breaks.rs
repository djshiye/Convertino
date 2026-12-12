//! Explicit page breaks: read from every format, written to every format.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::model::{Block, Inline};
use super::pkg::Pkg;
use super::*;

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";

fn run(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

fn docx(body: &str, styles: Option<&str>) -> Vec<u8> {
    let doc =
        format!("<?xml version=\"1.0\"?><w:document {W}><w:body>{body}</w:body></w:document>");
    let mut pkg = Pkg::new();
    pkg.add("word/document.xml", &doc).unwrap();
    if let Some(s) = styles {
        let xml = format!("<?xml version=\"1.0\"?><w:styles {W}>{s}</w:styles>");
        pkg.add("word/styles.xml", &xml).unwrap();
    }
    pkg.finish().unwrap()
}

/// A compact picture of the blocks: text, or `|` for a page break.
fn shape(d: &Document) -> Vec<String> {
    d.blocks
        .iter()
        .map(|b| match b {
            Block::PageBreak => "|".to_owned(),
            Block::Heading(l, i) => format!("h{l}:{}", model::inline_text(i)),
            other => model::block_text(other),
        })
        .collect()
}

fn sample() -> Document {
    let p = |t: &str| Block::Paragraph(vec![Inline::Text(t.into())]);
    Document {
        title: "T".into(),
        blocks: vec![p("one"), Block::PageBreak, p("two")],
    }
}

#[test]
fn docx_break_inside_a_paragraph_splits_it() {
    let body = format!(
        "<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>before</w:t><w:br w:type=\"page\"/><w:t>after</w:t></w:r></w:p>\
<w:p><w:r><w:lastRenderedPageBreak/><w:t>kept</w:t></w:r></w:p>\
<w:p>{}<w:r><w:br w:type=\"page\"/></w:r></w:p>{}",
        run("last"),
        "<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"
    );
    let d = read(Format::Docx, &docx(&body, None), "T").unwrap();
    assert_eq!(
        shape(&d),
        ["h1:before", "|", "h1:after", "kept", "last", "|", "|"],
        "{d:?}"
    );
}

#[test]
fn docx_page_break_before_direct_and_by_style() {
    let styles = "<w:style w:type=\"paragraph\" w:styleId=\"Chapter\"><w:name w:val=\"Chapter\"/><w:pPr><w:pageBreakBefore/></w:pPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Plain\"><w:name w:val=\"Plain\"/></w:style>";
    let body = format!(
        "<w:p>{}</w:p><w:p><w:pPr><w:pStyle w:val=\"Chapter\"/></w:pPr>{}</w:p><w:p><w:pPr><w:pStyle w:val=\"Chapter\"/><w:pageBreakBefore w:val=\"0\"/></w:pPr>{}</w:p><w:p><w:pPr><w:pStyle w:val=\"Plain\"/><w:pageBreakBefore/></w:pPr>{}</w:p>",
        run("a"),
        run("b"),
        run("c"),
        run("d")
    );
    let d = read(Format::Docx, &docx(&body, Some(styles)), "T").unwrap();
    assert_eq!(shape(&d), ["a", "|", "b", "c", "|", "d"], "{d:?}");
}

#[test]
fn page_breaks_survive_docx_odt_and_html() {
    for via in [Format::Docx, Format::Odt, Format::Html] {
        let bytes = write(via, &sample()).unwrap();
        let back = read(via, &bytes, "T").unwrap();
        assert_eq!(shape(&back), ["one", "|", "two"], "{via:?}: {back:?}");
    }
    let docx = String::from_utf8_lossy(&write(Format::Docx, &sample()).unwrap()).into_owned();
    assert!(!docx.is_empty());
}

#[test]
fn markdown_writes_nothing_for_a_break() {
    let md = String::from_utf8(write(Format::Markdown, &sample()).unwrap()).unwrap();
    assert_eq!(md.trim(), "one\n\ntwo");
}

#[test]
fn odt_automatic_styles_break_before_and_after() {
    let content = "<?xml version=\"1.0\"?><office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\">\
<office:automatic-styles>\
<style:style style:name=\"P1\" style:family=\"paragraph\"><style:paragraph-properties fo:break-before=\"page\"/></style:style>\
<style:style style:name=\"P2\" style:family=\"paragraph\" style:parent-style-name=\"P1\"/>\
<style:style style:name=\"P3\" style:family=\"paragraph\"><style:paragraph-properties fo:break-after=\"page\"/></style:style>\
<style:style style:name=\"T1\" style:family=\"table\"><style:table-properties fo:break-before=\"page\"/></style:style>\
</office:automatic-styles><office:body><office:text>\
<text:p>a</text:p><text:p text:style-name=\"P1\">b</text:p><text:p text:style-name=\"P2\">c</text:p>\
<text:p text:style-name=\"P3\">d</text:p><text:p>e</text:p>\
<table:table table:style-name=\"T1\"><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell></table:table-row></table:table>\
</office:text></office:body></office:document-content>";
    let mut pkg = Pkg::new();
    pkg.add("content.xml", content).unwrap();
    let d = read(Format::Odt, &pkg.finish().unwrap(), "T").unwrap();
    assert_eq!(
        shape(&d),
        ["a", "|", "b", "|", "c", "d", "|", "e", "|", "x"],
        "{d:?}"
    );
}

#[test]
fn html_style_breaks_before_and_after() {
    let html = "<p>a</p><p style='page-break-before: always'>b</p><div style='break-after:page'>c</div><p style='break-before:auto'>d</p>";
    let d = read(Format::Html, html.as_bytes(), "T").unwrap();
    assert_eq!(shape(&d), ["a", "|", "b", "c", "|", "d"], "{d:?}");
}

fn page_count(pdf: &[u8]) -> usize {
    let s = String::from_utf8_lossy(pdf);
    let at = s
        .find("/Type /Pages")
        .or_else(|| s.find("/Type/Pages"))
        .unwrap_or(0);
    let tail = s.get(at..).unwrap_or_default();
    let c = tail.find("/Count ").map_or(0, |i| i + 7);
    tail.get(c..)
        .unwrap_or_default()
        .split(|ch: char| !ch.is_ascii_digit())
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[test]
fn pdf_starts_a_page_per_break_without_blank_pages() {
    let p = |t: &str| Block::Paragraph(vec![Inline::Text(t.into())]);
    let blocks = |v: Vec<Block>| Document {
        title: "T".into(),
        blocks: v,
    };
    let cases = [
        (vec![p("a"), Block::PageBreak, p("b")], 2),
        // Breaks collapse, and none at the start or the end adds a page.
        (
            vec![
                Block::PageBreak,
                p("a"),
                Block::PageBreak,
                Block::PageBreak,
                Block::PageBreak,
                p("b"),
                Block::PageBreak,
            ],
            2,
        ),
        (
            vec![p("a"), Block::PageBreak, p("b"), Block::PageBreak, p("c")],
            3,
        ),
    ];
    for (v, pages) in cases {
        match write(Format::Pdf, &blocks(v)) {
            Ok(pdf) => assert_eq!(page_count(&pdf), pages),
            Err(e) => assert_eq!(e, crate::protocol::WorkerError::NoFonts),
        }
    }
}
