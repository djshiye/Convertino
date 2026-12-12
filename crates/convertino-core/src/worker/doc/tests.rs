//! Round trips, hostile input and the Typst sandbox.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::model::{Block, Inline};
use super::*;

const MD: &str = "# Title\n\nSome **bold** and *italic* text with a [link](https://example.org/a?b=1&c=2) and `code`.\n\n- one\n- two\n  1. nested a\n  2. nested b\n\n> quoted words\n\n```\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| Zoë | 2 |\n\n---\n";

fn text_of(doc: &Document) -> String {
    model::blocks_text(&doc.blocks)
}

fn round(doc: &Document, via: Format) -> Document {
    let bytes = write(via, doc).unwrap();
    read(via, &bytes, "T").unwrap()
}

fn kinds(doc: &Document) -> Vec<&'static str> {
    doc.blocks
        .iter()
        .map(|b| match b {
            Block::Heading(..) => "h",
            Block::Paragraph(_) => "p",
            Block::List { ordered: true, .. } => "ol",
            Block::List { .. } => "ul",
            Block::CodeBlock(_) => "code",
            Block::Quote(_) => "quote",
            Block::Table { .. } => "table",
            Block::Rule => "rule",
            Block::Image(_) => "img",
        })
        .collect()
}

#[test]
fn markdown_is_understood() {
    let d = read(Format::Markdown, MD.as_bytes(), "T").unwrap();
    assert_eq!(
        kinds(&d),
        ["h", "p", "ul", "quote", "code", "table", "rule"]
    );
    let Block::Paragraph(p) = &d.blocks[1] else {
        panic!()
    };
    assert!(p.iter().any(|i| matches!(i, Inline::Strong(_))));
    assert!(p.iter().any(|i| matches!(i, Inline::Emph(_))));
    assert!(
        p.iter()
            .any(|i| matches!(i, Inline::Code(c) if c == "code"))
    );
    assert!(
        p.iter().any(
            |i| matches!(i, Inline::Link { url, .. } if url == "https://example.org/a?b=1&c=2")
        )
    );
    let Block::List { items, .. } = &d.blocks[2] else {
        panic!()
    };
    assert_eq!(items.len(), 2);
    assert!(matches!(items[1][1], Block::List { ordered: true, .. }));
    let Block::Table { header, rows } = &d.blocks[5] else {
        panic!()
    };
    assert_eq!((header.len(), rows.len()), (2, 1));
}

#[test]
fn every_writer_is_read_back_by_its_reader() {
    let d = read(Format::Markdown, MD.as_bytes(), "T").unwrap();
    for via in [Format::Docx, Format::Odt, Format::Html, Format::Markdown] {
        let back = round(&d, via);
        assert_eq!(
            kinds(&back),
            ["h", "p", "ul", "quote", "code", "table", "rule"],
            "{via:?}: {back:?}"
        );
        assert_eq!(
            text_of(&back).replace(['\n', '\t'], " "),
            text_of(&d).replace(['\n', '\t'], " "),
            "{via:?}"
        );
        let Block::Paragraph(p) = &back.blocks[1] else {
            panic!("{via:?}")
        };
        assert!(
            p.iter().any(|i| matches!(i, Inline::Strong(_))),
            "{via:?} bold"
        );
        assert!(
            p.iter().any(|i| matches!(i, Inline::Emph(_))),
            "{via:?} italic"
        );
        assert!(
            p.iter().any(
                |i| matches!(i, Inline::Link { url, .. } if url == "https://example.org/a?b=1&c=2")
            ),
            "{via:?} link: {p:?}"
        );
    }
}

#[test]
fn numbered_lists_come_back_numbered() {
    let d = read(Format::Markdown, b"1. a\n2. b\n\ntext\n\n1. c\n", "T").unwrap();
    for via in [Format::Docx, Format::Odt, Format::Html] {
        let back = round(&d, via);
        assert_eq!(kinds(&back), ["ol", "p", "ol"], "{via:?}");
    }
}

#[test]
fn odt_package_starts_with_a_stored_mimetype() {
    let d = read(Format::Markdown, MD.as_bytes(), "T").unwrap();
    let bytes = write(Format::Odt, &d).unwrap();
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    assert_eq!(&bytes[30..38], b"mimetype");
    assert_eq!(
        &bytes[38..38 + 39],
        b"application/vnd.oasis.opendocument.text"
    );
}

#[test]
fn html_is_cleaned() {
    let html = "<html><head><title>x</title><style>p{}</style></head><body><script>alert(1)</script><h2>Hi</h2><p>a <b>b</b>\n  c<br>d</p><img src=\"http://x/y.png\" alt=\"pic\"><a href=\"javascript:alert(1)\">bad</a><ul><li>x<li>y</ul></body></html>";
    let d = read(Format::Html, html.as_bytes(), "T").unwrap();
    let t = text_of(&d);
    assert!(!t.contains("alert") && !t.contains("p{}"), "{t}");
    assert!(t.contains("Hi") && t.contains("a b c"), "{t}");
    let out = String::from_utf8(write(Format::Html, &d).unwrap()).unwrap();
    assert!(!out.contains("javascript:"), "{out}");
    assert!(out.contains("<title>T</title>"));
    let md = String::from_utf8(write(Format::Markdown, &d).unwrap()).unwrap();
    assert!(!md.contains("javascript:"));
}

#[test]
fn text_becomes_paragraphs() {
    let d = read(Format::Txt, "one\ntwo\n\nthree\n".as_bytes(), "T").unwrap();
    assert_eq!(kinds(&d), ["p", "p"]);
    assert_eq!(text_of(&d), "one\ntwo\nthree");
}

#[test]
fn pdf_text_is_regrouped() {
    let d = from_pdf_text(
        "Hello wor-\nld again\nsecond line\n\nNext para\u{c}Page two\n",
        "T",
    );
    assert_eq!(
        text_of(&d),
        "Hello world again second line\nNext para\nPage two"
    );
}

#[test]
fn deep_markdown_quotes() {
    let deep_quote = ">".repeat(200_000) + " x";
    let d = read(Format::Markdown, deep_quote.as_bytes(), "T").unwrap();
    for to in [Format::Docx, Format::Odt, Format::Html, Format::Markdown] {
        write(to, &d).unwrap();
    }
}

#[test]
fn deep_html_nesting() {
    let hostile = "<div><blockquote><ul><li>".repeat(30_000) + "deep";
    assert_eq!(
        read(Format::Html, hostile.as_bytes(), "T"),
        Err(WorkerError::TooLarge)
    );
    let deep_html = "<div><blockquote><ul><li>".repeat(300) + "deep";
    let d = read(Format::Html, deep_html.as_bytes(), "T").unwrap();
    // Content beyond the nesting cap may be dropped, never a crash.
    for to in [Format::Docx, Format::Odt, Format::Html, Format::Markdown] {
        write(to, &d).unwrap();
    }
}

#[test]
fn deep_markdown_lists_and_junk_zips() {
    let deep_list = "- a\n".to_owned()
        + &"  - a\n".repeat(0)
        + &(0..500)
            .map(|i| format!("{}- x\n", "  ".repeat(i)))
            .collect::<String>();
    read(Format::Markdown, deep_list.as_bytes(), "T").unwrap();
    for junk in [&b""[..], b"not a zip", b"PK\x03\x04", &[0xff; 200][..]] {
        for f in [Format::Docx, Format::Odt] {
            assert!(read(f, junk, "T").is_err());
        }
    }
    // A zip with the right part names but broken XML.
    for (f, name) in [
        (Format::Docx, "word/document.xml"),
        (Format::Odt, "content.xml"),
    ] {
        let mut p = pkg::Pkg::new();
        p.add(name, "<a><b></a>").unwrap();
        assert_eq!(
            read(f, &p.finish().unwrap(), "T"),
            Err(WorkerError::Damaged)
        );
        let mut p = pkg::Pkg::new();
        p.add(
            name,
            "<!DOCTYPE x [<!ENTITY e \"&e;&e;\">]><w:p>&e;&e;</w:p>",
        )
        .unwrap();
        // Unknown entities are dropped, never expanded.
        let _ = read(f, &p.finish().unwrap(), "T");
    }
}

#[test]
fn control_characters_never_reach_xml() {
    let d = Document {
        title: "T\u{0}".into(),
        blocks: vec![Block::Paragraph(vec![Inline::Text(
            "a\u{0}b\u{8}c\u{1f}d".into(),
        )])],
    };
    for to in [Format::Docx, Format::Odt] {
        let back = round(&d, to);
        assert_eq!(text_of(&back), "abcd");
    }
}

#[test]
fn pdf_is_made_from_hostile_text_without_running_it() {
    let hostile = [
        "#import \"x\"",
        "#read(\"/etc/passwd\")",
        "#let x = 1 #panic()",
        "\"; #read(\"/etc/hostname\") \"",
        "]#image(\"/etc/passwd\")[",
        "\\ $ * _ ` @ < > = - + /",
    ];
    let d = Document {
        title: "#read(\"/etc/passwd\")".into(),
        blocks: hostile
            .iter()
            .map(|t| {
                Block::Paragraph(vec![
                    Inline::Text((*t).to_owned()),
                    Inline::Code((*t).to_owned()),
                    Inline::Link {
                        text: vec![Inline::Text((*t).to_owned())],
                        url: format!("https://x.org/{t}"),
                    },
                ])
            })
            .chain([
                Block::Heading(1, vec![Inline::Text(hostile[0].into())]),
                Block::CodeBlock(hostile.join("\n")),
            ])
            .collect(),
    };
    let src = typst_markup::markup(&d, &["A".into()], &["B".into()]);
    for line in src.lines().skip(14) {
        // Outside string literals only generated calls may appear.
        let mut in_str = false;
        let mut esc = false;
        let mut outside = String::new();
        for c in line.chars() {
            if in_str {
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    in_str = false;
                }
            } else if c == '"' {
                in_str = true;
            } else {
                outside.push(c);
            }
        }
        for bad in ["import", "read(", "panic", "image(", "let "] {
            assert!(!outside.contains(bad), "{bad} outside a string: {line}");
        }
    }
    match write(Format::Pdf, &d) {
        Ok(pdf) => assert!(pdf.starts_with(b"%PDF")),
        Err(e) => assert_eq!(e, WorkerError::NoFonts),
    }
}

#[test]
fn typst_cannot_read_files() {
    for src in [
        "#read(\"/etc/passwd\")",
        "#image(\"/etc/passwd\")",
        "#import \"/etc/passwd\": x",
        "#include \"other.typ\"",
        "#csv(\"/etc/passwd\")",
        "#import \"@preview/cetz:0.3.0\": canvas",
    ] {
        match pdf_write::compile_raw(src) {
            Err(WorkerError::NoFonts) => return,
            Err(_) => {}
            Ok(_) => panic!("{src} compiled"),
        }
    }
    assert!(pdf_write::compile_raw("Hello").is_ok());
}
