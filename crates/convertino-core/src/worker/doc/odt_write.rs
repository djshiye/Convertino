//! The document model as a minimal, valid ODT package.

use super::model::{
    Align, Block, Document, Inline, Inlines, Picture, Span, safe_url, table_width, xml_clean,
    xml_escape,
};
use super::picture::{Media, fit_size, pixel_size};
use super::pkg::Pkg;
use super::spans::{Slot, SpanMap};
use crate::protocol::WorkerError;

/// Text width of the page (16.6 cm) and the tallest picture, in points.
const MAX_W_PT: f32 = 470.0;
const MAX_H_PT: f32 = 720.0;
const CM_PER_PT: f32 = 2.54 / 72.0;

const MIMETYPE: &str = "application/vnd.oasis.opendocument.text";

const NS: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\"";

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="application/vnd.oasis.opendocument.text"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;

fn styles() -> String {
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {NS} office:version=\"1.3\"><office:styles>"
    );
    s.push_str("<style:default-style style:family=\"paragraph\"><style:paragraph-properties fo:margin-bottom=\"0.2cm\" fo:line-height=\"125%\"/><style:text-properties fo:font-size=\"11pt\" fo:font-family=\"Calibri\"/></style:default-style>");
    s.push_str(
        "<style:style style:name=\"Standard\" style:family=\"paragraph\" style:class=\"text\"/>",
    );
    for (n, size) in [(1, 20), (2, 16), (3, 14), (4, 13), (5, 12), (6, 11)] {
        s.push_str(&format!("<style:style style:name=\"Heading_20_{n}\" style:display-name=\"Heading {n}\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:next-style-name=\"Standard\" style:default-outline-level=\"{n}\" style:class=\"text\"><style:paragraph-properties fo:margin-top=\"0.45cm\" fo:margin-bottom=\"0.2cm\" fo:keep-with-next=\"always\"/><style:text-properties fo:font-size=\"{size}pt\" fo:font-weight=\"bold\"/></style:style>"));
    }
    s.push_str("<style:style style:name=\"Quotations\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"html\"><style:paragraph-properties fo:margin-left=\"1cm\" fo:border-left=\"1.5pt solid #bbbbbb\" fo:padding-left=\"0.3cm\"/><style:text-properties fo:font-style=\"italic\" fo:color=\"#555555\"/></style:style>");
    s.push_str("<style:style style:name=\"Preformatted_20_Text\" style:display-name=\"Preformatted Text\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"html\"><style:paragraph-properties fo:background-color=\"#f3f3f3\" fo:padding=\"0.1cm\"/><style:text-properties fo:font-family=\"'Courier New'\" fo:font-size=\"10pt\"/></style:style>");
    s.push_str("<style:style style:name=\"Table_20_Contents\" style:display-name=\"Table Contents\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\"/>");
    s.push_str("<style:style style:name=\"Horizontal_20_Line\" style:display-name=\"Horizontal Line\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"html\"><style:paragraph-properties fo:border-bottom=\"0.5pt solid #999999\" fo:margin-bottom=\"0.3cm\"/></style:style>");
    s.push_str("<style:style style:name=\"Internet_20_link\" style:display-name=\"Internet link\" style:family=\"text\"><style:text-properties fo:color=\"#1c5fb5\" style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"/></style:style>");
    s.push_str("</office:styles><office:automatic-styles><style:page-layout style:name=\"pm1\"><style:page-layout-properties fo:page-width=\"21cm\" fo:page-height=\"29.7cm\" fo:margin-top=\"2cm\" fo:margin-bottom=\"2cm\" fo:margin-left=\"2.2cm\" fo:margin-right=\"2.2cm\"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"pm1\"/></office:master-styles></office:document-styles>");
    s
}

/// Automatic styles: spans by (bold, italic, code, strike), lists, tables.
fn auto_styles() -> String {
    let mut s = String::from("<office:automatic-styles>");
    for bits in 1..16u8 {
        let mut props = String::new();
        if bits & 1 != 0 {
            props.push_str(" fo:font-weight=\"bold\"");
        }
        if bits & 2 != 0 {
            props.push_str(" fo:font-style=\"italic\"");
        }
        if bits & 4 != 0 {
            props.push_str(" fo:font-family=\"'Courier New'\"");
        }
        if bits & 8 != 0 {
            props.push_str(" style:text-line-through-style=\"solid\"");
        }
        s.push_str(&format!("<style:style style:name=\"S{bits}\" style:family=\"text\"><style:text-properties{props}/></style:style>"));
    }
    for (name, bullet) in [("LB", true), ("LN", false)] {
        s.push_str(&format!("<text:list-style style:name=\"{name}\">"));
        for l in 1..=9 {
            let left = 0.8 * f64::from(l);
            let props = format!(
                "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\"><style:list-level-label-alignment text:label-followed-by=\"listtab\" text:list-tab-stop-position=\"{left:.2}cm\" fo:text-indent=\"-0.6cm\" fo:margin-left=\"{left:.2}cm\"/></style:list-level-properties>"
            );
            if bullet {
                s.push_str(&format!("<text:list-level-style-bullet text:level=\"{l}\" text:bullet-char=\"\u{2022}\">{props}</text:list-level-style-bullet>"));
            } else {
                s.push_str(&format!("<text:list-level-style-number text:level=\"{l}\" style:num-suffix=\".\" style:num-format=\"1\">{props}</text:list-level-style-number>"));
            }
        }
        s.push_str("</text:list-style>");
    }
    s.push_str("<style:style style:name=\"Tbl\" style:family=\"table\"><style:table-properties style:width=\"16.6cm\" table:align=\"margins\" fo:margin-bottom=\"0.3cm\"/></style:style>");
    s.push_str("<style:style style:name=\"Cell\" style:family=\"table-cell\"><style:table-cell-properties fo:padding=\"0.1cm\" fo:border=\"0.5pt solid #999999\"/></style:style>");
    s.push_str("<style:style style:name=\"CellH\" style:family=\"table-cell\"><style:table-cell-properties fo:padding=\"0.1cm\" fo:border=\"0.5pt solid #999999\" fo:background-color=\"#f3f3f3\"/></style:style>");
    for (name, a) in [("TL", "start"), ("TC", "center"), ("TR", "end")] {
        s.push_str(&format!("<style:style style:name=\"{name}\" style:family=\"paragraph\" style:parent-style-name=\"Table_20_Contents\"><style:paragraph-properties fo:text-align=\"{a}\"/></style:style>"));
    }
    s.push_str("<style:style style:name=\"PB\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"><style:paragraph-properties fo:break-before=\"page\"/></style:style>");
    s.push_str("</office:automatic-styles>");
    s
}

/// Text with ODF's rules for spaces, tabs and line ends.
fn text(s: &str, out: &mut String) {
    let mut spaces = 0usize;
    let flush = |n: &mut usize, out: &mut String| {
        if *n > 0 {
            if *n == 1 {
                out.push(' ');
            } else {
                out.push_str(&format!("<text:s text:c=\"{n}\"/>"));
            }
            *n = 0;
        }
    };
    for c in xml_clean(s).chars() {
        match c {
            ' ' => spaces += 1,
            '\t' => {
                flush(&mut spaces, out);
                out.push_str("<text:tab/>");
            }
            '\n' | '\r' => {
                flush(&mut spaces, out);
                if c == '\n' {
                    out.push_str("<text:line-break/>");
                }
            }
            c => {
                flush(&mut spaces, out);
                match c {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    c => out.push(c),
                }
            }
        }
    }
    flush(&mut spaces, out);
}

struct W {
    out: String,
    tables: usize,
    media: Media,
    /// Footnotes written so far.
    notes: usize,
    /// Writing a footnote body, where notes cannot nest.
    in_note: bool,
}

impl W {
    /// Writes `f`'s output inside a span for `bits`, if any.
    fn span(&mut self, bits: u8, f: impl FnOnce(&mut String)) {
        if bits == 0 {
            f(&mut self.out);
        } else {
            self.out
                .push_str(&format!("<text:span text:style-name=\"S{bits}\">"));
            f(&mut self.out);
            self.out.push_str("</text:span>");
        }
    }

    fn inlines(&mut self, items: &[Inline], bits: u8) {
        for i in items {
            match i {
                Inline::Text(t) => self.span(bits, |o| text(t, o)),
                Inline::Strong(c) => self.inlines(c, bits | 1),
                Inline::Emph(c) => self.inlines(c, bits | 2),
                Inline::Strike(c) => self.inlines(c, bits | 8),
                Inline::Code(t) => self.span(bits | 4, |o| text(t, o)),
                Inline::LineBreak => self.out.push_str("<text:line-break/>"),
                Inline::Note(b) => {
                    if self.in_note || self.notes >= 10_000 {
                        continue;
                    }
                    self.notes += 1;
                    let n = self.notes;
                    self.out.push_str(&format!(
                        "<text:note text:id=\"ftn{n}\" text:note-class=\"footnote\"><text:note-citation>{n}</text:note-citation><text:note-body>"
                    ));
                    self.in_note = true;
                    if b.is_empty() {
                        self.out.push_str("<text:p text:style-name=\"Standard\"/>");
                    }
                    self.blocks(b, false);
                    self.in_note = false;
                    self.out.push_str("</text:note-body></text:note>");
                }
                Inline::Link { text: t, url } => match safe_url(url) {
                    Some(u) => {
                        self.out.push_str(&format!(
                            "<text:a xlink:type=\"simple\" xlink:href=\"{}\" text:style-name=\"Internet_20_link\">",
                            xml_escape(&u)
                        ));
                        self.inlines(t, bits);
                        self.out.push_str("</text:a>");
                    }
                    None => self.inlines(t, bits),
                },
            }
        }
    }

    fn para(&mut self, style: &str, items: &[Inline], bits: u8) {
        self.out
            .push_str(&format!("<text:p text:style-name=\"{style}\">"));
        self.inlines(items, bits);
        self.out.push_str("</text:p>");
    }

    fn blocks(&mut self, bs: &[Block], quote: bool) {
        let para_style = if quote { "Quotations" } else { "Standard" };
        for b in bs {
            match b {
                Block::Heading(l, i) => {
                    let n = (*l).clamp(1, 6);
                    self.out.push_str(&format!(
                        "<text:h text:style-name=\"Heading_20_{n}\" text:outline-level=\"{n}\">"
                    ));
                    self.inlines(i, 0);
                    self.out.push_str("</text:h>");
                }
                Block::Paragraph(i) => self.para(para_style, i, 0),
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    let style = if *ordered { "LN" } else { "LB" };
                    self.out
                        .push_str(&format!("<text:list text:style-name=\"{style}\">"));
                    for (n, item) in items.iter().enumerate() {
                        // A list that starts past 1 says so on its first item.
                        if n == 0 && *ordered && *start != 1 {
                            self.out.push_str(&format!(
                                "<text:list-item text:start-value=\"{start}\">"
                            ));
                        } else {
                            self.out.push_str("<text:list-item>");
                        }
                        if item.is_empty() {
                            self.out.push_str("<text:p text:style-name=\"Standard\"/>");
                        }
                        self.blocks(item, quote);
                        self.out.push_str("</text:list-item>");
                    }
                    self.out.push_str("</text:list>");
                }
                Block::CodeBlock(t) => {
                    self.para("Preformatted_20_Text", &[Inline::Text(t.clone())], 0);
                }
                Block::Quote(c) => self.blocks(c, true),
                Block::Table {
                    header,
                    rows,
                    align,
                    spans,
                } => self.table(header, rows, align, spans),
                Block::PageBreak => self.out.push_str("<text:p text:style-name=\"PB\"/>"),
                Block::Rule => self
                    .out
                    .push_str("<text:p text:style-name=\"Horizontal_20_Line\"/>"),
                Block::Image(p) => {
                    if !self.picture(p, para_style) {
                        self.para(para_style, &[Inline::Text(p.alt.clone())], 2);
                    }
                }
            }
        }
    }

    /// Writes a picture in its own paragraph; false when it has no usable
    /// bytes.
    fn picture(&mut self, p: &Picture, style: &str) -> bool {
        let Some((kind, data)) = &p.data else {
            return false;
        };
        let Some(px) = pixel_size(*kind, data) else {
            return false;
        };
        let (w, h) = fit_size(p.size_pt, px, MAX_W_PT, MAX_H_PT);
        let n = self.media.add(*kind, data);
        let name = Media::name(n, *kind);
        let title = if p.alt.is_empty() {
            String::new()
        } else {
            format!("<svg:title>{}</svg:title>", xml_escape(&p.alt))
        };
        self.out.push_str(&format!(
            "<text:p text:style-name=\"{style}\"><draw:frame draw:name=\"Picture {n}\" text:anchor-type=\"as-char\" svg:width=\"{:.3}cm\" svg:height=\"{:.3}cm\"><draw:image xlink:href=\"Pictures/{name}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>{title}</draw:frame></text:p>",
            w * CM_PER_PT,
            h * CM_PER_PT
        ));
        true
    }

    fn table(
        &mut self,
        header: &[Inlines],
        rows: &[Vec<Inlines>],
        align: &[Align],
        spans: &[Span],
    ) {
        self.tables += 1;
        let width = table_width(header, rows).max(1);
        let map = SpanMap::new(spans, rows.len() + 1, width);
        self.out.push_str(&format!(
            "<table:table table:name=\"Table{}\" table:style-name=\"Tbl\"><table:table-column table:number-columns-repeated=\"{width}\"/>",
            self.tables
        ));
        for (n, row) in std::iter::once(header)
            .chain(rows.iter().map(Vec::as_slice))
            .enumerate()
        {
            if n == 0 {
                self.out.push_str("<table:table-header-rows>");
            }
            self.out.push_str("<table:table-row>");
            for c in 0..width {
                let empty = Vec::new();
                let cell = row.get(c).unwrap_or(&empty);
                let style = if n == 0 { "CellH" } else { "Cell" };
                let extra = match map.at(n, c) {
                    Slot::Covered(..) => {
                        self.out.push_str("<table:covered-table-cell/>");
                        continue;
                    }
                    Slot::Origin(cs, rs) => format!(
                        " table:number-columns-spanned=\"{cs}\" table:number-rows-spanned=\"{rs}\""
                    ),
                    Slot::Free => String::new(),
                };
                self.out.push_str(&format!(
                    "<table:table-cell table:style-name=\"{style}\" office:value-type=\"string\"{extra}>"
                ));
                let para = match align.get(c) {
                    Some(Align::Left) => "TL",
                    Some(Align::Center) => "TC",
                    Some(Align::Right) => "TR",
                    _ => "Table_20_Contents",
                };
                self.para(para, cell, u8::from(n == 0));
                self.out.push_str("</table:table-cell>");
            }
            self.out.push_str("</table:table-row>");
            if n == 0 {
                self.out.push_str("</table:table-header-rows>");
            }
        }
        self.out.push_str("</table:table>");
    }
}

/// Writes the document as an ODT file.
pub fn write(doc: &Document) -> Result<Vec<u8>, WorkerError> {
    let mut w = W {
        out: String::new(),
        tables: 0,
        media: Media::default(),
        notes: 0,
        in_note: false,
    };
    w.blocks(&doc.blocks, false);
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NS} office:version=\"1.3\">{}<office:body><office:text>{}</office:text></office:body></office:document-content>",
        auto_styles(),
        w.out
    );
    let meta = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-meta {NS} office:version=\"1.3\"><office:meta><dc:title>{}</dc:title></office:meta></office:document-meta>",
        xml_escape(&doc.title)
    );
    let mut pkg = Pkg::new();
    pkg.add_stored("mimetype", MIMETYPE)?;
    let mut manifest = MANIFEST.to_owned();
    let entries: String = w
        .media
        .files()
        .map(|(n, k, _)| {
            format!(
                "<manifest:file-entry manifest:full-path=\"Pictures/{}\" manifest:media-type=\"{}\"/>",
                Media::name(n, k),
                k.mime()
            )
        })
        .collect();
    manifest = manifest.replacen(
        "</manifest:manifest>",
        &format!("{entries}</manifest:manifest>"),
        1,
    );
    pkg.add("META-INF/manifest.xml", &manifest)?;
    pkg.add("content.xml", &content)?;
    pkg.add("styles.xml", &styles())?;
    pkg.add("meta.xml", &meta)?;
    for (n, kind, bytes) in w.media.files() {
        pkg.add_bytes(&format!("Pictures/{}", Media::name(n, kind)), bytes)?;
    }
    pkg.finish()
}
