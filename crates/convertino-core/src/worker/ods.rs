//! Writes sheets as a minimal, valid ODS (OpenDocument spreadsheet).

use super::doc::Pkg;
use super::doc::{Slot, SpanMap, xml_escape};
use super::table::{Cell, Sheet};
use crate::protocol::WorkerError;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;

/// Longest run of empty cells or rows written out one by one.
const MAX_EMPTY_RUN: usize = 1 << 14;

fn cell_xml(c: &Cell, header: bool, out: &mut String) {
    let style = if header {
        " table:style-name=\"head\""
    } else {
        ""
    };
    match c {
        Cell::Empty => out.push_str("<table:table-cell/>"),
        Cell::Number(n) if n.is_finite() => out.push_str(&format!(
            "<table:table-cell{style} office:value-type=\"float\" office:value=\"{n}\"><text:p>{}</text:p></table:table-cell>",
            super::table::format_number(*n)
        )),
        Cell::Bool(b) => out.push_str(&format!(
            "<table:table-cell{style} office:value-type=\"boolean\" office:boolean-value=\"{b}\"><text:p>{}</text:p></table:table-cell>",
            if *b { "TRUE" } else { "FALSE" }
        )),
        Cell::Date(d) if d.len() >= 10 && d.chars().take(10).all(|c| c.is_ascii_digit() || c == '-') => {
            out.push_str(&format!(
                "<table:table-cell{style} office:value-type=\"date\" office:date-value=\"{}\"><text:p>{}</text:p></table:table-cell>",
                xml_escape(d),
                xml_escape(d)
            ));
        }
        other => {
            let t = other.as_text();
            out.push_str(&format!(
                "<table:table-cell{style} office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>",
                xml_escape(&t)
            ));
        }
    }
}

fn sheet_name(name: &str, used: &mut Vec<String>) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if "[]:*?/\\'".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let base = if clean.trim().is_empty() {
        "Sheet".to_owned()
    } else {
        clean
    };
    let mut candidate = base.clone();
    let mut n = 1;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&candidate)) {
        n += 1;
        candidate = format!("{base} {n}");
    }
    used.push(candidate.clone());
    candidate
}

/// Writes all sheets as an ODS file.
pub fn write(sheets: &[Sheet]) -> Result<Vec<u8>, WorkerError> {
    let mut body = String::new();
    let mut names = Vec::new();
    for s in sheets {
        body.push_str(&format!(
            "<table:table table:name=\"{}\">",
            xml_escape(&sheet_name(&s.name, &mut names))
        ));
        let width = s.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        body.push_str(&format!(
            "<table:table-column table:number-columns-repeated=\"{width}\"/>"
        ));
        let header = super::table::looks_like_header(&s.rows);
        let map = SpanMap::new(&s.spans, s.rows.len(), width);
        let mut empty_rows = 0usize;
        for (r, row) in s.rows.iter().enumerate() {
            let merged = (0..width).any(|c| map.at(r, c) != Slot::Free);
            if !merged && row.iter().all(|c| matches!(c, Cell::Empty)) {
                empty_rows += 1;
                if empty_rows <= MAX_EMPTY_RUN {
                    body.push_str("<table:table-row><table:table-cell/></table:table-row>");
                }
                continue;
            }
            empty_rows = 0;
            body.push_str("<table:table-row>");
            for (i, c) in row.iter().enumerate() {
                match map.at(r, i) {
                    Slot::Covered(..) => body.push_str("<table:covered-table-cell/>"),
                    Slot::Origin(cs, rs) => {
                        let mut cell = String::new();
                        cell_xml(c, header && r == 0, &mut cell);
                        let span = format!(
                            " table:number-columns-spanned=\"{cs}\" table:number-rows-spanned=\"{rs}\""
                        );
                        match cell.strip_prefix("<table:table-cell") {
                            Some(rest) => {
                                body.push_str("<table:table-cell");
                                body.push_str(&span);
                                body.push_str(rest);
                            }
                            None => body.push_str(&cell),
                        }
                    }
                    Slot::Free => cell_xml(c, header && r == 0, &mut body),
                }
            }
            body.push_str("</table:table-row>");
        }
        body.push_str("</table:table>");
    }
    if sheets.is_empty() {
        body.push_str("<table:table table:name=\"Sheet1\"><table:table-column/><table:table-row><table:table-cell/></table:table-row></table:table>");
    }
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" office:version=\"1.3\"><office:automatic-styles><style:style style:name=\"head\" style:family=\"table-cell\"><style:text-properties fo:font-weight=\"bold\"/></style:style></office:automatic-styles><office:body><office:spreadsheet>{body}</office:spreadsheet></office:body></office:document-content>"
    );
    let mut pkg = Pkg::new();
    pkg.add_stored("mimetype", "application/vnd.oasis.opendocument.spreadsheet")?;
    pkg.add("META-INF/manifest.xml", MANIFEST)?;
    pkg.add("content.xml", &content)?;
    pkg.finish()
}
