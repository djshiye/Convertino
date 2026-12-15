//! Round trips, hostile input and PDF safety.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::model::{Block, Inline};
use super::*;
use crate::protocol::WorkerError;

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
            Block::PageBreak => "break",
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
    let Block::Table { header, rows, .. } = &d.blocks[5] else {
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
fn links_with_spaces_are_kept() {
    // Word and web pages often leave spaces in addresses. Such links used
    // to be dropped, leaving only their text.
    let html = "<p><a href=\"https://site.example/My Team/a b.docx\">team</a> <a href=\"javascript:x y\">bad</a></p>";
    let d = read(Format::Html, html.as_bytes(), "T").unwrap();
    let want = "https://site.example/My%20Team/a%20b.docx";
    for to in [Format::Markdown, Format::Html, Format::Odt, Format::Docx] {
        let out = write(to, &d).unwrap();
        let text = if to == Format::Markdown || to == Format::Html {
            String::from_utf8(out).unwrap()
        } else {
            let part = if to == Format::Odt {
                "content.xml"
            } else {
                "word/_rels/document.xml.rels"
            };
            unzip_part(&out, part)
        };
        assert!(text.contains(want), "{to:?}: {text}");
        assert!(!text.contains("javascript"), "{to:?}: {text}");
    }
}

#[test]
fn text_becomes_paragraphs() {
    let d = read(Format::Txt, "one\ntwo\n\nthree\n".as_bytes(), "T").unwrap();
    assert_eq!(kinds(&d), ["p", "p"]);
    assert_eq!(text_of(&d), "one\ntwo\nthree");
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
        ")Tj ET Q (",
        "\\\\ \\) ((( )))",
        "] TJ /F0 99 Tf (",
        "<</Type/Catalog>> endobj 1 0 obj",
    ];
    let d = Document {
        title: "#read(\"/etc/passwd\") )(".into(),
        blocks: hostile
            .iter()
            .map(|t| {
                Block::Paragraph(vec![
                    Inline::Text((*t).to_owned()),
                    Inline::Link {
                        text: vec![Inline::Text((*t).to_owned())],
                        url: format!("https://x.org/{t}"),
                    },
                ])
            })
            .chain([Block::CodeBlock(hostile.join("\n"))])
            .collect(),
    };
    let pdf = match write(Format::Pdf, &d) {
        Ok(p) => p,
        Err(e) => {
            assert_eq!(e, WorkerError::NoFonts);
            return;
        }
    };
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(pdf.trim_ascii_end().ends_with(b"%%EOF"));
    crate::worker::pdf_out::assert_text_extracts(&pdf, &hostile);
}

// ---- pictures ----

fn encode(img: ::image::DynamicImage, fmt: ::image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, fmt).unwrap();
    out.into_inner()
}

/// A small PNG; with `alpha` some pixels are see-through.
fn png(w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let img = ::image::RgbaImage::from_fn(w, h, |x, y| {
        ::image::Rgba([
            (x * 4) as u8,
            (y * 4) as u8,
            120,
            if alpha && x < 4 { 40 } else { 255 },
        ])
    });
    encode(img.into(), ::image::ImageFormat::Png)
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = ::image::RgbImage::from_fn(w, h, |x, y| {
        ::image::Rgb([(x * 5) as u8, 90, (y * 5) as u8])
    });
    encode(img.into(), ::image::ImageFormat::Jpeg)
}

fn gif(w: u32, h: u32) -> Vec<u8> {
    let img =
        ::image::RgbaImage::from_fn(w, h, |x, _| ::image::Rgba([(x * 8) as u8, 10, 200, 255]));
    encode(img.into(), ::image::ImageFormat::Gif)
}

fn pictures(doc: &Document) -> Vec<&Picture> {
    doc.blocks
        .iter()
        .filter_map(|b| match b {
            Block::Image(p) => Some(p),
            _ => None,
        })
        .collect()
}

fn pic_doc() -> Document {
    Document {
        title: "T".into(),
        blocks: vec![
            Block::Paragraph(vec![Inline::Text("before".into())]),
            Block::Image(Picture::with_data(
                "A red & <blue> card",
                png(30, 20, false),
                None,
            )),
            Block::Image(Picture::with_data(
                "Photo",
                jpeg(40, 24),
                Some((100.0, 60.0)),
            )),
            Block::Image(Picture::with_data("Anim", gif(16, 16), None)),
            Block::Paragraph(vec![Inline::Text("after".into())]),
        ],
    }
}

/// Pictures with bytes, as (kind, bytes, alt).
fn payloads(doc: &Document) -> Vec<(PictureKind, Vec<u8>, String)> {
    pictures(doc)
        .iter()
        .filter_map(|p| {
            p.data
                .as_ref()
                .map(|(k, d)| (*k, d.as_ref().clone(), p.alt.clone()))
        })
        .collect()
}

#[test]
fn pictures_survive_docx_odt_and_html_round_trips() {
    let d = pic_doc();
    let want = payloads(&d);
    assert_eq!(want.len(), 3);
    for via in [Format::Docx, Format::Odt, Format::Html] {
        let back = round(&d, via);
        assert_eq!(payloads(&back), want, "{via:?}");
    }
    // The requested size is kept by the packaged formats.
    let back = round(&d, Format::Docx);
    let (w, h) = pictures(&back)[1].size_pt.unwrap();
    assert!((w - 100.0).abs() < 0.5 && (h - 60.0).abs() < 0.5, "{w}x{h}");
    let back = round(&d, Format::Odt);
    let (w, h) = pictures(&back)[1].size_pt.unwrap();
    assert!((w - 100.0).abs() < 0.5 && (h - 60.0).abs() < 0.5, "{w}x{h}");
}

#[test]
fn docx_package_holds_the_media_parts() {
    let bytes = write(Format::Docx, &pic_doc()).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    for name in [
        "word/media/image1.png",
        "word/media/image2.jpg",
        "word/media/image3.gif",
    ] {
        assert!(zip.by_name(name).is_ok(), "{name}");
    }
    let ct = xml::part(&mut zip, "[Content_Types].xml").unwrap().unwrap();
    for ext in ["png", "jpg", "gif"] {
        assert!(ct.contains(&format!("Extension=\"{ext}\"")), "{ct}");
    }
    let rels = xml::part(&mut zip, "word/_rels/document.xml.rels")
        .unwrap()
        .unwrap();
    assert_eq!(rels.matches("relationships/image").count(), 3);
    let doc = xml::part(&mut zip, "word/document.xml").unwrap().unwrap();
    assert_eq!(doc.matches("<wp:inline").count(), 3);
    assert!(doc.contains("descr=\"A red &amp; &lt;blue&gt; card\""));
    let odt = write(Format::Odt, &pic_doc()).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(odt)).unwrap();
    assert!(zip.by_name("Pictures/image2.jpg").is_ok());
    let manifest = xml::part(&mut zip, "META-INF/manifest.xml")
        .unwrap()
        .unwrap();
    assert!(manifest.contains("Pictures/image1.png") && manifest.contains("image/gif"));
}

#[test]
fn html_pictures_are_data_uris() {
    let html = String::from_utf8(write(Format::Html, &pic_doc()).unwrap()).unwrap();
    assert_eq!(html.matches("<img src=\"data:image/").count(), 3);
    assert!(html.contains("data:image/png;base64,"));
    assert!(html.contains("alt=\"A red &amp; &lt;blue&gt; card\""));
}

#[test]
fn html_images_other_than_inline_png_jpeg_gif_keep_their_description() {
    let b64 = base64_for(&png(4, 4, false));
    let html = format!(
        "<p>x</p><img alt='remote' src='https://example.org/a.png'><img alt='file' src='file:///etc/passwd'>\
         <img alt='svg' src='data:image/svg+xml;base64,PHN2Zy8+'><img alt='plain' src='data:image/png,abc'>\
         <img alt='fake' src='data:image/png;base64,{}'>\
         <p>text <img alt='inline' src='data:image/png;base64,{b64}'> more</p>",
        base64_for(b"not an image")
    );
    let d = read(Format::Html, html.as_bytes(), "T").unwrap();
    let all = pictures(&d);
    assert_eq!(all.len(), 6, "{d:?}");
    assert_eq!(payloads(&d).len(), 1);
    assert_eq!(all.last().unwrap().alt, "inline");
    assert_eq!(all.first().unwrap().alt, "remote");
    // Neither the address nor the path ends up anywhere.
    assert!(!format!("{d:?}").contains("passwd"));
}

fn base64_for(data: &[u8]) -> String {
    picture::base64_encode(data)
}

/// A DOCX as Pandoc makes it: a relationship id, `media/` target and an
/// inline drawing, with the caption in the next paragraph.
fn pandoc_like_docx(png: &[u8]) -> Vec<u8> {
    let mut p = Pkg::new();
    p.add("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"png\" ContentType=\"image/png\"/></Types>").unwrap();
    p.add("word/_rels/document.xml.rels", "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId22\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/rId22.png\"/><Relationship Id=\"rId30\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"https://example.org/x.png\" TargetMode=\"External\"/></Relationships>").unwrap();
    p.add("word/document.xml", "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><w:body>\
<w:p><w:r><w:t>Lead</w:t></w:r></w:p>\
<w:p><w:r><w:drawing><wp:inline><wp:extent cx=\"2540000\" cy=\"1270000\"/><wp:docPr id=\"1\" name=\"Picture 1\" descr=\"Test card\"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed=\"rId22\"/></pic:blipFill><pic:spPr><a:xfrm><a:ext cx=\"1\" cy=\"1\"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>\
<w:p><w:r><w:t>Caption</w:t></w:r></w:p>\
<w:p><w:r><w:drawing><wp:anchor><wp:extent cx=\"635000\" cy=\"635000\"/><wp:docPr id=\"2\" name=\"Second\"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed=\"rId22\"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>\
<w:p><w:r><w:drawing><wp:inline><wp:extent cx=\"635000\" cy=\"635000\"/><wp:docPr id=\"3\" name=\"Remote\"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:link=\"rId30\" r:embed=\"rId30\"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>\
</w:body></w:document>").unwrap();
    p.add_bytes("word/media/rId22.png", png).unwrap();
    p.finish().unwrap()
}

#[test]
fn pandoc_style_docx_pictures_are_read() {
    let data = png(32, 16, false);
    let d = read(Format::Docx, &pandoc_like_docx(&data), "T").unwrap();
    let all = pictures(&d);
    assert_eq!(all.len(), 2, "{d:?}");
    assert_eq!(kinds(&d), ["p", "img", "p", "img", "p"]);
    let (kind, bytes) = all[0].data.as_ref().unwrap();
    assert_eq!(
        (*kind, bytes.as_slice()),
        (PictureKind::Png, data.as_slice())
    );
    assert_eq!(all[0].alt, "Test card");
    assert_eq!(all[0].size_pt, Some((200.0, 100.0)));
    // The same part used twice is shared; the name stands in for a missing
    // description; an external picture is never fetched.
    assert!(std::sync::Arc::ptr_eq(
        &all[0].data.as_ref().unwrap().1,
        &all[1].data.as_ref().unwrap().1
    ));
    assert_eq!(all[1].alt, "Second");
    assert_eq!(text_of(&d).lines().last(), Some("[Remote]"));
}

#[test]
fn odt_frames_are_read_with_size_and_description() {
    let data = png(8, 8, false);
    let mut p = Pkg::new();
    p.add_stored("mimetype", "application/vnd.oasis.opendocument.text")
        .unwrap();
    p.add("content.xml", "<office:document-content xmlns:office=\"o\" xmlns:text=\"t\" xmlns:draw=\"d\" xmlns:svg=\"s\" xmlns:xlink=\"x\"><office:body><office:text><text:p>Hi<draw:frame draw:name=\"a\" svg:width=\"2in\" svg:height=\"1in\" text:anchor-type=\"as-char\"><draw:image xlink:href=\"Pictures/a.png\" xlink:type=\"simple\"/><svg:title>Ti</svg:title><svg:desc>Described</svg:desc></draw:frame></text:p></office:text></office:body></office:document-content>").unwrap();
    p.add_bytes("Pictures/a.png", &data).unwrap();
    let d = read(Format::Odt, &p.finish().unwrap(), "T").unwrap();
    assert_eq!(kinds(&d), ["p", "img"]);
    let pic = pictures(&d)[0];
    assert_eq!(
        (pic.alt.as_str(), pic.size_pt),
        ("Described", Some((144.0, 72.0)))
    );
    assert_eq!(pic.data.as_ref().unwrap().1.as_slice(), data.as_slice());
}

#[test]
fn markdown_keeps_descriptions_only() {
    let d = read(Format::Markdown, b"![A card](pics/a.png)\n", "T").unwrap();
    assert!(text_of(&d).contains("A card"));
    assert!(payloads(&d).is_empty());
}

#[test]
fn markdown_text_links_pictures_in_a_media_folder() {
    let (text, files) = write_markdown(&pic_doc(), "My doc");
    assert!(
        text.contains("![A red \\& \\<blue\\> card](<My doc media/image01.png>)"),
        "{text}"
    );
    assert!(
        text.contains("(<My doc media/image02.jpg>)")
            && text.contains("(<My doc media/image03.gif>)")
    );
    let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["image01.png", "image02.jpg", "image03.gif"]);
    assert_eq!(markdown_media_dir("My doc"), "My doc media");
    // Without a folder the description stands in.
    let plain = String::from_utf8(write(Format::Markdown, &pic_doc()).unwrap()).unwrap();
    assert!(!plain.contains("](") && plain.contains("*Photo*"));
}

#[test]
fn hostile_pictures_fall_back_to_their_description() {
    // A PNG header that claims 100000 x 100000 pixels, and a cut-off PNG.
    let mut huge = png(4, 4, false);
    huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    huge[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let whole = png(60, 60, false);
    let cut = whole[..whole.len() / 2].to_vec();
    let d = Document {
        title: "T".into(),
        blocks: vec![
            Block::Image(Picture::with_data("Huge one", huge, None)),
            Block::Image(Picture::with_data("Cut one", cut, None)),
            Block::Image(Picture::with_data("Not an image", b"hello".to_vec(), None)),
        ],
    };
    for to in [Format::Docx, Format::Odt, Format::Html, Format::Markdown] {
        let bytes = write(to, &d).unwrap();
        assert!(!bytes.is_empty());
    }
    let docx = write(Format::Docx, &d).unwrap();
    let back = read(Format::Docx, &docx, "T").unwrap();
    assert!(text_of(&back).contains("Huge one"));
    assert!(payloads(&back).len() <= 1);
    match write(Format::Pdf, &d) {
        Ok(pdf) => {
            let s = String::from_utf8_lossy(&pdf);
            assert_eq!(s.matches("/Subtype /Image").count(), 0);
        }
        Err(e) => assert_eq!(e, WorkerError::NoFonts),
    }
}

#[test]
fn a_document_keeps_at_most_max_pictures_with_bytes() {
    let b64 = base64_for(&png(2, 2, false));
    let n = model::MAX_PICTURES + 7;
    let html: String = (0..n)
        .map(|i| format!("<p>n{i}</p><img alt='p{i}' src='data:image/png;base64,{b64}'>"))
        .collect();
    let d = read(Format::Html, html.as_bytes(), "T").unwrap();
    assert_eq!(pictures(&d).len(), n);
    assert_eq!(payloads(&d).len(), model::MAX_PICTURES);
    assert!(text_of(&d).contains(&format!("p{}", n - 1)));
}

fn unzip_part(bytes: &[u8], name: &str) -> String {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}
