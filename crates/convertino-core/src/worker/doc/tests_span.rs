//! Merged table cells through every reader and writer.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::model::{Block, Inline, Span};
use super::*;

fn t(s: &str) -> Vec<Inline> {
    if s.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Text(s.into())]
    }
}

#[allow(clippy::type_complexity)]
fn table_of(d: &Document) -> (&Vec<Vec<Inline>>, &Vec<Vec<Vec<Inline>>>, &Vec<Span>) {
    match d.blocks.iter().find(|b| matches!(b, Block::Table { .. })) {
        Some(Block::Table {
            header,
            rows,
            spans,
            ..
        }) => (header, rows, spans),
        _ => panic!("no table in {d:?}"),
    }
}

fn span(row: usize, col: usize, cols: u16, rows: u16) -> Span {
    Span {
        row,
        col,
        cols,
        rows,
    }
}

/// A 3 by 3 table: a merged header over two columns, and a cell merged over
/// two rows in the last column.
fn sample() -> Document {
    Document {
        title: "T".into(),
        blocks: vec![Block::Table {
            header: vec![t("AB"), t(""), t("C")],
            rows: vec![vec![t("1"), t("2"), t("tall")], vec![t("3"), t("4"), t("")]],
            align: Vec::new(),
            spans: vec![span(0, 0, 2, 1), span(1, 2, 1, 2)],
        }],
    }
}

fn docx(body: &str) -> Vec<u8> {
    let mut p = Pkg::new();
    p.add(
        "word/document.xml",
        &format!(
            "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>"
        ),
    )
    .unwrap();
    p.finish().unwrap()
}

#[test]
fn docx_grid_span_and_vmerge_are_read() {
    let tc = |props: &str, text: &str| {
        format!("<w:tc><w:tcPr>{props}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
    };
    let body = format!(
        "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr></w:tbl>",
        tc("<w:gridSpan w:val=\"2\"/>", "AB"),
        tc("<w:vMerge w:val=\"restart\"/>", "C"),
        tc("", "1"),
        tc("", "2"),
        tc("<w:vMerge/>", ""),
        tc("", "3"),
        tc("", "4"),
        tc("<w:vMerge/>", ""),
    );
    let d = read(Format::Docx, &docx(&body), "T").unwrap();
    let (header, rows, spans) = table_of(&d);
    // The covered cell after the merged one keeps the rows rectangular.
    assert_eq!(header.len(), 3);
    assert!(header[1].is_empty());
    assert_eq!(rows[0].len(), 3);
    assert_eq!(spans, &vec![span(0, 0, 2, 1), span(0, 2, 1, 3)]);
}

#[test]
fn hostile_spans_are_clipped() {
    let body = "<w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val=\"99999999\"/></w:tcPr><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
    let d = read(Format::Docx, &docx(body), "T").unwrap();
    let (header, _, spans) = table_of(&d);
    assert!(header.len() <= 1000);
    assert!(spans.iter().all(|s| usize::from(s.cols) <= header.len()));
    // Writers cope with spans that do not fit.
    let mut d = sample();
    if let Block::Table { spans, .. } = &mut d.blocks[0] {
        spans.push(span(1, 1, 60000, 60000));
        spans.push(span(99, 99, 3, 3));
    }
    for f in [
        Format::Docx,
        Format::Odt,
        Format::Html,
        Format::Markdown,
        Format::Pdf,
    ] {
        let _ = write(f, &d).unwrap();
    }
}

#[test]
fn docx_writer_merges_and_reads_back() {
    let bytes = write(Format::Docx, &sample()).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let xml = xml::part(&mut z, "word/document.xml").unwrap().unwrap();
    assert!(xml.contains("<w:gridSpan w:val=\"2\"/>"), "{xml}");
    assert!(xml.contains("<w:vMerge w:val=\"restart\"/>"), "{xml}");
    assert!(xml.contains("<w:vMerge/>"), "{xml}");
    // The header row has two cells, not three.
    assert_eq!(xml.matches("<w:tc>").count(), 2 + 3 + 3);
    let back = read(Format::Docx, &bytes, "T").unwrap();
    let (header, rows, spans) = table_of(&back);
    assert_eq!((header.len(), rows[1].len()), (3, 3));
    assert_eq!(spans, &sample_spans());
}

fn sample_spans() -> Vec<Span> {
    vec![span(0, 0, 2, 1), span(1, 2, 1, 2)]
}

#[test]
fn odt_spans_round_trip() {
    let bytes = write(Format::Odt, &sample()).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let xml = xml::part(&mut z, "content.xml").unwrap().unwrap();
    assert!(xml.contains("table:number-columns-spanned=\"2\""), "{xml}");
    assert!(xml.contains("table:number-rows-spanned=\"2\""), "{xml}");
    assert!(xml.contains("<table:covered-table-cell/>"), "{xml}");
    let back = read(Format::Odt, &bytes, "T").unwrap();
    let (header, rows, spans) = table_of(&back);
    assert_eq!((header.len(), rows[1].len()), (3, 3));
    assert_eq!(spans, &sample_spans());
}

#[test]
fn odt_covered_cells_with_a_repeat_count_are_counted() {
    let mut p = Pkg::new();
    p.add_stored("mimetype", "application/vnd.oasis.opendocument.text")
        .unwrap();
    p.add("content.xml", "<office:document-content xmlns:office=\"o\" xmlns:text=\"t\" xmlns:table=\"b\"><office:body><office:text><table:table>\
<table:table-row><table:table-cell table:number-columns-spanned=\"3\"><text:p>Wide</text:p></table:table-cell><table:covered-table-cell table:number-columns-repeated=\"2\"/></table:table-row>\
<table:table-row><table:table-cell><text:p>a</text:p></table:table-cell><table:table-cell><text:p>b</text:p></table:table-cell><table:table-cell><text:p>c</text:p></table:table-cell></table:table-row>\
</table:table></office:text></office:body></office:document-content>").unwrap();
    let d = read(Format::Odt, &p.finish().unwrap(), "T").unwrap();
    let (header, rows, spans) = table_of(&d);
    assert_eq!((header.len(), rows[0].len()), (3, 3));
    assert_eq!(spans, &vec![span(0, 0, 3, 1)]);
}

#[test]
fn html_colspan_and_rowspan_round_trip() {
    let html = "<table><tr><th colspan=2>AB</th><th>C</th></tr>\
<tr><td>1</td><td>2</td><td rowspan=\"2\">tall</td></tr><tr><td>3</td><td>4</td></tr></table>";
    let d = read(Format::Html, html.as_bytes(), "T").unwrap();
    let (header, rows, spans) = table_of(&d);
    // A cell covered from above is absent in HTML: the row is filled up.
    assert_eq!((header.len(), rows[0].len(), rows[1].len()), (3, 3, 3));
    assert_eq!(spans, &sample_spans());
    let out = String::from_utf8(write(Format::Html, &sample()).unwrap()).unwrap();
    assert!(out.contains("<th colspan=\"2\">AB</th><th>C</th>"), "{out}");
    assert!(out.contains("<td rowspan=\"2\">tall</td>"), "{out}");
    assert!(!out.contains("<td></td>"), "{out}");
}

#[test]
fn markdown_leaves_covered_cells_empty() {
    let md = String::from_utf8(write(Format::Markdown, &sample()).unwrap()).unwrap();
    assert!(md.contains("| AB |  | C |"), "{md}");
}
