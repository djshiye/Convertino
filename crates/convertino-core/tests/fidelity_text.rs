//! Fidelity of the text targets: PDF → text and DOCX keep the
//! page's structure, and Word, ODT and Markdown → text and HTML keep every
//! word. Runs the real worker on the assessor's fixtures.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::docs::{
    convert, fidelity, markdown_words, pdftotext, poppler, recall, xml_text, zip_part,
};
use common::fixture;

/// PDF → text and DOCX rebuild the structure of the page, not
/// just its lines: tables, nested lists, heading levels, footnote markers,
/// pictures in place, and no page numbers.
#[test]
fn pdf_text_keeps_structure() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = convert("docx", "pdf", &fidelity("rich.docx"), dir.path());

    let txt = std::fs::read_to_string(convert("pdf", "txt", &pdf, dir.path())).unwrap();
    for needle in [
        "Quarterly Report — Q4 2026\n==========",
        "Region    Revenue (€)  Growth\n--------  -----------  ------\nEMEA        1,204,500  +12%",
        "1. First item\n   • nested bullet\n   • another with a long line",
        "\n2. Second item\n",
        "a footnote.¹",
        "日本語のテキスト",
        "عربي (RTL)",
        "[Picture]\n\nTest card",
    ] {
        assert!(txt.contains(needle), "{needle:?} missing:\n{txt}");
    }
    assert!(!txt.contains("1 / 1"), "page number kept:\n{txt}");
    if poppler() {
        // The page number is dropped on purpose; the note marker is "¹".
        let source = pdftotext(&pdf).replace("1/1", "").replace("1 / 1", "");
        let r = recall(&source, &txt.replace('¹', " 1"));
        assert!(r >= 0.98, "word recall {r:.3}\n{txt}");
    }

    let docx = convert("pdf", "docx", &pdf, dir.path());
    let xml = zip_part(&docx, "word/document.xml");
    assert_eq!(xml.matches("<w:tbl>").count(), 1, "one table");
    assert!(xml.contains("<w:numPr>"), "lists are Word lists");
    for level in ["Heading1", "Heading2", "Heading3"] {
        assert!(
            xml.contains(&format!("w:val=\"{level}\"")),
            "{level} missing"
        );
    }
}

/// The new text targets of Word, ODT, Markdown and HTML files keep every
/// word, the table, the picture and the footnote.
#[test]
fn text_and_html_targets_keep_words() {
    let dir = tempfile::tempdir().unwrap();
    let src = fidelity("rich.docx");
    let source = xml_text(&zip_part(&src, "word/document.xml"));

    let txt = std::fs::read_to_string(convert("docx", "txt", &src, dir.path())).unwrap();
    let r = recall(&source, &txt);
    assert!(r >= 0.98, "DOCX → text word recall {r:.3}\n{txt}");
    for needle in [
        "Quarterly Report — Q4 2026\n==========================\n",
        "a link (https://example.com)",
        "Region    Revenue (€)  Growth\n--------  -----------  ------\n",
        "1. First item\n   • nested bullet",
        "> A blockquote",
        "    fn main()",
        "[Picture: Test card]",
        "Notes\n-----\n\n[1] The footnote text.",
    ] {
        assert!(txt.contains(needle), "{needle:?} missing:\n{txt}");
    }
    assert!(
        !txt.contains('<') && !txt.contains("**"),
        "no markup:\n{txt}"
    );

    let html = std::fs::read_to_string(convert("docx", "html", &src, dir.path())).unwrap();
    for needle in [
        "<h1>Quarterly Report — Q4 2026</h1>",
        "<table>",
        "<img src=\"data:image/png;base64,",
        "The footnote text.",
    ] {
        assert!(html.contains(needle), "{needle:?} missing");
    }

    let md_src = fidelity("rich.md");
    let md_txt = std::fs::read_to_string(convert("markdown", "txt", &md_src, dir.path())).unwrap();
    let r = recall(
        &markdown_words(&std::fs::read_to_string(&md_src).unwrap()),
        &md_txt,
    );
    assert!(r >= 0.98, "Markdown → text word recall {r:.3}\n{md_txt}");

    for (name, from, part) in [
        ("report.odt", "odt", "content.xml"),
        ("report.docx", "docx", "word/document.xml"),
    ] {
        let src = fixture(name);
        let words_in = xml_text(&zip_part(&src, part));
        let txt = std::fs::read_to_string(convert(from, "txt", &src, dir.path())).unwrap();
        assert!(recall(&words_in, &txt) >= 0.98, "{name} → text\n{txt}");
        let html = std::fs::read_to_string(convert(from, "html", &src, dir.path())).unwrap();
        assert!(recall(&words_in, &html) >= 0.98, "{name} → HTML");
    }
}

/// Right-to-left lines with numbers, Latin words and punctuation in them
/// come back from a PDF in reading order, in plain text and in Word.
#[test]
fn pdf_text_keeps_mixed_direction_order() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = convert("markdown", "pdf", &fidelity("rtl.md"), dir.path());
    let lines = [
        "هذا نص عربي فيه رقم 2026 وكلمة Linux في الوسط.",
        "שלום עולם, זה טקסט בעברית עם המספר 42.",
        "Mixed: the word עברית sits in English.",
        "日本語の文章です。中文句子在这里。",
    ];
    let txt = std::fs::read_to_string(convert("pdf", "txt", &pdf, dir.path())).unwrap();
    let docx = xml_text(&zip_part(
        &convert("pdf", "docx", &pdf, dir.path()),
        "word/document.xml",
    ));
    for line in lines {
        assert!(txt.contains(line), "{line:?} missing from text:\n{txt}");
        assert!(docx.contains(line), "{line:?} missing from Word:\n{docx}");
    }
}
