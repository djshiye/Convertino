//! Merged table cells in the PDF.

use std::process::Command;

use super::render;
use super::tests::{pdf_of, text_cell, word_edges};
use crate::protocol::WorkerError;
use crate::worker::doc::{Align, Block, Document, Inline, Span};

fn cell(t: &str) -> Vec<Inline> {
    vec![Inline::Text(t.to_owned())]
}

/// Words with their box (xmin, ymin, xmax, ymax) from `pdftotext -bbox`.
fn boxes(pdf: &[u8]) -> Option<Vec<(String, [f32; 4])>> {
    Command::new("pdftotext").arg("-v").output().ok()?;
    let dir = tempfile::tempdir().ok()?;
    let f = dir.path().join("t.pdf");
    std::fs::write(&f, pdf).ok()?;
    let out = Command::new("pdftotext")
        .arg("-bbox")
        .arg(&f)
        .arg("-")
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut words = Vec::new();
    for l in s.lines().filter(|l| l.contains("<word")) {
        let attr = |k: &str| -> Option<f32> {
            let at = l.find(&format!("{k}=\""))? + k.len() + 2;
            l.get(at..)?.split('"').next()?.parse().ok()
        };
        let text = l.split('>').nth(1)?.split('<').next()?.to_owned();
        words.push((
            text,
            [attr("xMin")?, attr("yMin")?, attr("xMax")?, attr("yMax")?],
        ));
    }
    Some(words)
}

fn render_table(header: Vec<&str>, rows: Vec<Vec<&str>>, spans: Vec<Span>) -> Option<Vec<u8>> {
    let cells = |r: Vec<&str>| r.into_iter().map(cell).collect::<Vec<_>>();
    let doc = Document {
        title: "T".into(),
        blocks: vec![Block::Table {
            header: cells(header),
            rows: rows.into_iter().map(cells).collect(),
            align: Vec::new(),
            spans,
        }],
    };
    match render(&doc) {
        Ok(p) => Some(p),
        Err(e) => {
            assert_eq!(e, WorkerError::NoFonts);
            None
        }
    }
}

fn at<'a>(words: &'a [(String, [f32; 4])], t: &str) -> &'a [f32; 4] {
    &words
        .iter()
        .find(|(w, _)| w == t)
        .unwrap_or_else(|| panic!("{t} missing in {words:?}"))
        .1
}

#[test]
fn a_merged_header_is_not_squeezed_into_one_column() {
    // Narrow columns under a long merged heading: the heading keeps to one
    // line because the columns share its width, and the table ends at the
    // heading's right edge (no stray empty column).
    let span = Span {
        row: 0,
        col: 0,
        cols: 2,
        rows: 1,
    };
    let Some(pdf) = render_table(
        vec!["Quarterly", "", "Total"],
        vec![vec!["a", "b", "7"], vec!["c", "d", "8"]],
        vec![span],
    ) else {
        return;
    };
    let Some(w) = boxes(&pdf) else { return };
    let head = at(&w, "Quarterly");
    let (a, b, total) = (at(&w, "a"), at(&w, "b"), at(&w, "Total"));
    // The heading starts above column one and is wider than it.
    assert!((head[0] - a[0]).abs() < 1.0, "{w:?}");
    assert!(head[2] > a[2] + 10.0, "{w:?}");
    // The second column is under the heading's cell, the third is not.
    assert!(b[0] < head[2] + 30.0 && total[0] > b[2], "{w:?}");
    assert!((total[2] - at(&w, "7")[2]).abs() < 1.0, "{w:?}");
}

#[test]
fn merged_text_uses_the_merged_width() {
    let span = Span {
        row: 1,
        col: 0,
        cols: 3,
        rows: 1,
    };
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let Some(pdf) = render_table(
        vec!["One", "Two", "Three"],
        vec![vec![long, "", ""]],
        vec![span],
    ) else {
        return;
    };
    let Some(w) = boxes(&pdf) else { return };
    // Wide enough to fit on a line far past the first column's width.
    let (first, last) = (at(&w, "alpha"), at(&w, "kappa"));
    assert!((first[1] - last[1]).abs() < 1.0, "one line expected: {w:?}");
    assert!(last[2] > at(&w, "Three")[2], "{w:?}");
}

#[test]
fn stated_alignment_beats_the_guess_in_the_pdf() {
    let doc = Document {
        title: "T".into(),
        blocks: vec![Block::Table {
            header: vec![text_cell("N")],
            rows: vec![vec![text_cell("1,204,500")], vec![text_cell("77")]],
            align: vec![Align::Left],
            spans: Vec::new(),
        }],
    };
    let Some(pdf) = pdf_of(&doc) else { return };
    let Some(words) = word_edges(&pdf) else {
        return;
    };
    let edge = |w: &str| words.iter().find(|(_, t)| t == w).map(|(x, _)| *x).unwrap();
    assert!(edge("1,204,500") - edge("77") > 20.0, "{words:?}");
}
