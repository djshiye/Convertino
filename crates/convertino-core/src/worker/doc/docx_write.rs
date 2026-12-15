//! The document model as a minimal, valid DOCX package.

use super::model::{
    Align, Block, Document, Inline, Inlines, Picture, PictureKind, Span, safe_url, table_width,
    xml_escape,
};
use super::picture::{Media, fit_size, pixel_size};
use super::pkg::Pkg;
use super::spans::{Slot, SpanMap};
use crate::protocol::WorkerError;

const NS: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

const DOC_NS: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"";

/// Text width of the page in points (6 inches) and the tallest picture.
const MAX_W_PT: f32 = 432.0;
const MAX_H_PT: f32 = 648.0;
const EMU_PER_PT: f32 = 12700.0;

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#;

fn heading_style(n: u8) -> String {
    let size = [40, 32, 28, 26, 24, 22]
        .get(usize::from(n) - 1)
        .copied()
        .unwrap_or(22);
    format!(
        "<w:style w:type=\"paragraph\" w:styleId=\"Heading{n}\"><w:name w:val=\"heading {n}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"280\" w:after=\"100\"/><w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"{size}\"/></w:rPr></w:style>",
        n - 1
    )
}

fn styles() -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    s.push_str(&format!("<w:styles {NS}>"));
    s.push_str("<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"en-US\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"140\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>");
    s.push_str("<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>");
    for n in 1..=6 {
        s.push_str(&heading_style(n));
    }
    s.push_str("<w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"8\" w:color=\"BBBBBB\"/></w:pBdr></w:pPr><w:rPr><w:i/><w:color w:val=\"555555\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"paragraph\" w:styleId=\"Code\"><w:name w:val=\"Code\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F3F3F3\"/><w:spacing w:after=\"140\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\" w:cs=\"Courier New\"/><w:sz w:val=\"20\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"CodeChar\"><w:name w:val=\"Code Char\"/><w:rPr><w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\" w:cs=\"Courier New\"/><w:sz w:val=\"20\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"paragraph\" w:styleId=\"FootnoteText\"><w:name w:val=\"footnote text\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"60\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:sz w:val=\"20\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"FootnoteReference\"><w:name w:val=\"footnote reference\"/><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"1C5FB5\"/><w:u w:val=\"single\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TableNormal\"/><w:tblPr><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"999999\"/></w:tblBorders><w:tblCellMar><w:left w:w=\"100\" w:type=\"dxa\"/><w:right w:w=\"100\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>");
    s.push_str("<w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/><w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>");
    s.push_str("</w:styles>");
    s
}

/// Bullet and numbered level definitions, plus one number instance per
/// numbered list, each with the number its list starts at: the entry is the
/// list's first number and the depth it sits at.
fn numbering(ordered_lists: &[(u32, usize)]) -> String {
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:numbering {NS}>"
    );
    for (id, bullet) in [(0, true), (1, false)] {
        s.push_str(&format!(
            "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>"
        ));
        for l in 0..9 {
            let left = 720 * (l + 1);
            let (fmt, text) = if bullet {
                ("bullet".to_owned(), "\u{2022}".to_owned())
            } else {
                ("decimal".to_owned(), format!("%{}.", l + 1))
            };
            s.push_str(&format!("<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr></w:lvl>"));
        }
        s.push_str("</w:abstractNum>");
    }
    s.push_str("<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>");
    for (n, (start, at)) in ordered_lists.iter().enumerate() {
        s.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/>",
            n + 2
        ));
        for l in 0..9 {
            let v = if l == *at { *start } else { 1 };
            s.push_str(&format!(
                "<w:lvlOverride w:ilvl=\"{l}\"><w:startOverride w:val=\"{v}\"/></w:lvlOverride>"
            ));
        }
        s.push_str("</w:num>");
    }
    s.push_str("</w:numbering>");
    s
}

#[derive(Clone, Copy, Default)]
struct Fmt {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
}

#[derive(Default)]
struct W {
    out: String,
    links: Vec<String>,
    /// First number and depth of each numbered list written so far.
    ordered_lists: Vec<(u32, usize)>,
    media: Media,
    /// Pictures written, for unique drawing ids.
    drawings: usize,
    /// Footnote bodies, numbered from 1 in order of appearance.
    notes: Vec<Vec<Block>>,
    /// Writing a footnote body: links and inner notes are plain text.
    in_note: bool,
}

impl W {
    fn run(&mut self, text: &str, f: Fmt) {
        let mut props = String::new();
        if f.link {
            props.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
        } else if f.code {
            props.push_str("<w:rStyle w:val=\"CodeChar\"/>");
        }
        if f.bold {
            props.push_str("<w:b/>");
        }
        if f.italic {
            props.push_str("<w:i/>");
        }
        if f.strike {
            props.push_str("<w:strike/>");
        }
        let rpr = if props.is_empty() {
            String::new()
        } else {
            format!("<w:rPr>{props}</w:rPr>")
        };
        // Tabs and line ends become Word's own elements.
        for (n, line) in xml_escape(text).split('\n').enumerate() {
            if n > 0 {
                self.out.push_str(&format!("<w:r>{rpr}<w:br/></w:r>"));
            }
            for (m, part) in line.split('\t').enumerate() {
                if m > 0 {
                    self.out.push_str(&format!("<w:r>{rpr}<w:tab/></w:r>"));
                }
                if !part.is_empty() {
                    self.out.push_str(&format!(
                        "<w:r>{rpr}<w:t xml:space=\"preserve\">{part}</w:t></w:r>"
                    ));
                }
            }
        }
    }

    fn inlines(&mut self, items: &[Inline], f: Fmt) {
        for i in items {
            match i {
                Inline::Text(t) => self.run(t, f),
                Inline::Strong(c) => self.inlines(c, Fmt { bold: true, ..f }),
                Inline::Emph(c) => self.inlines(c, Fmt { italic: true, ..f }),
                Inline::Strike(c) => self.inlines(c, Fmt { strike: true, ..f }),
                Inline::Code(t) => self.run(t, Fmt { code: true, ..f }),
                Inline::LineBreak => self.out.push_str("<w:r><w:br/></w:r>"),
                Inline::Note(b) => {
                    if !self.in_note && self.notes.len() < 10_000 {
                        self.notes.push(b.clone());
                        self.out.push_str(&format!(
                            "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"{}\"/></w:r>",
                            self.notes.len()
                        ));
                    }
                }
                Inline::Link { text, url } => match safe_url(url) {
                    Some(u) if !self.in_note => {
                        self.links.push(u.into_owned());
                        let id = self.links.len() + 2;
                        self.out
                            .push_str(&format!("<w:hyperlink r:id=\"rId{id}\" w:history=\"1\">"));
                        self.inlines(text, Fmt { link: true, ..f });
                        self.out.push_str("</w:hyperlink>");
                    }
                    _ => self.inlines(text, f),
                },
            }
        }
    }

    fn para(&mut self, ppr: &str, items: &[Inline], f: Fmt) {
        self.out.push_str("<w:p>");
        if !ppr.is_empty() {
            self.out.push_str(&format!("<w:pPr>{ppr}</w:pPr>"));
        }
        self.inlines(items, f);
        self.out.push_str("</w:p>");
    }

    fn blocks(&mut self, bs: &[Block], indent: usize) {
        let ind = if indent > 0 {
            format!("<w:ind w:left=\"{}\"/>", 720 * indent)
        } else {
            String::new()
        };
        for b in bs {
            match b {
                Block::Heading(l, i) => {
                    let n = (*l).clamp(1, 6);
                    self.para(&format!("<w:pStyle w:val=\"Heading{n}\"/>{ind}"), i, Fmt::default());
                }
                Block::Paragraph(i) => self.para(&ind, i, Fmt::default()),
                Block::List {
                    ordered,
                    start,
                    items,
                } => self.list(ordered.then_some(*start), items, indent),
                Block::CodeBlock(t) => {
                    let items = [Inline::Text(t.clone())];
                    self.para(&format!("<w:pStyle w:val=\"Code\"/>{ind}"), &items, Fmt::default());
                }
                Block::Quote(c) => self.quote(c, indent),
                Block::Table {
                    header,
                    rows,
                    align,
                    spans,
                } => self.table(header, rows, align, spans),
                Block::PageBreak => self.out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"),
                Block::Rule => self.out.push_str("<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"999999\"/></w:pBdr></w:pPr></w:p>"),
                Block::Image(p) => {
                    if !self.picture(p, &ind, indent) {
                        let items = [Inline::Text(p.alt.clone())];
                        self.para(&ind, &items, Fmt { italic: true, ..Fmt::default() });
                    }
                }
            }
        }
    }

    /// Writes a picture as an inline drawing; false when it has no usable
    /// bytes.
    fn picture(&mut self, p: &Picture, ppr: &str, indent: usize) -> bool {
        let Some((kind, data)) = &p.data else {
            return false;
        };
        let Some(px) = pixel_size(*kind, data) else {
            return false;
        };
        let max_w = (MAX_W_PT - 36.0 * indent as f32).max(72.0);
        let (w, h) = fit_size(p.size_pt, px, max_w, MAX_H_PT);
        let (cx, cy) = ((w * EMU_PER_PT) as u64, (h * EMU_PER_PT) as u64);
        let n = self.media.add(*kind, data);
        self.drawings += 1;
        let (id, alt) = (self.drawings, xml_escape(&p.alt));
        let file = Media::name(n, *kind);
        let rid = format!("rIdImg{n}");
        let ppr = if ppr.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{ppr}</w:pPr>")
        };
        self.out.push_str(&format!(
            "<w:p>{ppr}<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{id}\" name=\"Picture {id}\" descr=\"{alt}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"{file}\" descr=\"{alt}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"
        ));
        true
    }

    fn quote(&mut self, bs: &[Block], indent: usize) {
        let ppr = format!(
            "<w:pStyle w:val=\"Quote\"/><w:ind w:left=\"{}\"/>",
            720 * (indent + 1)
        );
        for b in bs {
            match b {
                Block::Paragraph(i) | Block::Heading(_, i) => self.para(&ppr, i, Fmt::default()),
                Block::Quote(c) => self.quote(c, indent + 1),
                other => self.blocks(std::slice::from_ref(other), indent + 1),
            }
        }
    }

    /// Writes a list; `start` is the first number when it is numbered.
    fn list(&mut self, start: Option<u32>, items: &[Vec<Block>], depth: usize) {
        let ilvl = depth.min(8);
        let num_id = if let Some(start) = start {
            self.ordered_lists.push((start, ilvl));
            self.ordered_lists.len() + 1
        } else {
            1
        };
        let numpr =
            format!("<w:numPr><w:ilvl w:val=\"{ilvl}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>");
        for item in items {
            let mut rest = item.as_slice();
            match rest.split_first() {
                Some((Block::Paragraph(i) | Block::Heading(_, i), tail)) => {
                    self.para(&numpr, i, Fmt::default());
                    rest = tail;
                }
                _ => self.para(&numpr, &[], Fmt::default()),
            }
            for b in rest {
                match b {
                    Block::List {
                        ordered,
                        start,
                        items,
                    } => self.list(ordered.then_some(*start), items, depth + 1),
                    other => self.blocks(std::slice::from_ref(other), depth + 1),
                }
            }
        }
    }

    fn table(
        &mut self,
        header: &[Inlines],
        rows: &[Vec<Inlines>],
        align: &[Align],
        spans: &[Span],
    ) {
        let width = table_width(header, rows).max(1);
        let map = SpanMap::new(spans, rows.len() + 1, width);
        self.out.push_str("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/><w:tblLook w:val=\"04A0\" w:firstRow=\"1\" w:lastRow=\"0\" w:firstColumn=\"0\" w:lastColumn=\"0\" w:noHBand=\"0\" w:noVBand=\"1\"/></w:tblPr><w:tblGrid>");
        let col = 9000 / width;
        for _ in 0..width {
            self.out.push_str(&format!("<w:gridCol w:w=\"{col}\"/>"));
        }
        self.out.push_str("</w:tblGrid>");
        for (n, row) in std::iter::once(header)
            .chain(rows.iter().map(Vec::as_slice))
            .enumerate()
        {
            self.out.push_str("<w:tr>");
            if n == 0 {
                self.out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            let mut c = 0;
            while c < width {
                let empty = Vec::new();
                let cell = row.get(c).unwrap_or(&empty);
                // A merged cell is one `w:tc` however many columns it covers.
                let (cs, merge) = match map.at(n, c) {
                    Slot::Free => (1, ""),
                    Slot::Origin(cs, rs) => (
                        usize::from(cs),
                        if rs > 1 {
                            "<w:vMerge w:val=\"restart\"/>"
                        } else {
                            ""
                        },
                    ),
                    // Below the top of a vertical merge: continue it.
                    Slot::Covered(dr, 0) if dr > 0 => {
                        let top = n - usize::from(dr);
                        (map.cols_at(top, c), "<w:vMerge/>")
                    }
                    Slot::Covered(..) => {
                        c += 1;
                        continue;
                    }
                };
                let span = if cs > 1 {
                    format!("<w:gridSpan w:val=\"{cs}\"/>")
                } else {
                    String::new()
                };
                self.out.push_str(&format!(
                    "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>{span}{merge}</w:tcPr>",
                    col * cs
                ));
                let jc = match align.get(c) {
                    Some(Align::Left) => "<w:jc w:val=\"left\"/>",
                    Some(Align::Center) => "<w:jc w:val=\"center\"/>",
                    Some(Align::Right) => "<w:jc w:val=\"right\"/>",
                    _ => "",
                };
                self.para(
                    jc,
                    cell,
                    Fmt {
                        bold: n == 0,
                        ..Fmt::default()
                    },
                );
                self.out.push_str("</w:tc>");
                c += cs;
            }
            self.out.push_str("</w:tr>");
        }
        // Word wants a paragraph after a table.
        self.out.push_str("</w:tbl><w:p/>");
    }
}

const SETTINGS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:footnotePr><w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr></w:settings>";

/// The footnotes part: the two separator notes, then one per note.
fn footnotes_part(w: &mut W) -> Option<String> {
    if w.notes.is_empty() {
        return None;
    }
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:footnotes {NS}><w:footnote w:type=\"separator\" w:id=\"-1\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type=\"continuationSeparator\" w:id=\"0\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"
    );
    const REF: &str = "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>";
    let notes = std::mem::take(&mut w.notes);
    w.in_note = true;
    for (n, blocks) in notes.iter().enumerate() {
        let outer = std::mem::take(&mut w.out);
        w.blocks(blocks, 0);
        let body = std::mem::replace(&mut w.out, outer);
        let body = if let Some(rest) = body.strip_prefix("<w:p><w:pPr>") {
            // Keep the paragraph's own properties; the number goes first.
            format!(
                "<w:p><w:pPr>{}",
                rest.replacen("</w:pPr>", &format!("</w:pPr>{REF}"), 1)
            )
        } else if let Some(rest) = body.strip_prefix("<w:p>") {
            format!("<w:p>{REF}{rest}")
        } else {
            format!("<w:p>{REF}</w:p>{body}")
        };
        s.push_str(&format!(
            "<w:footnote w:id=\"{}\">{body}</w:footnote>",
            n + 1
        ));
    }
    s.push_str("</w:footnotes>");
    Some(s)
}

/// Writes the document as a DOCX file.
pub fn write(doc: &Document) -> Result<Vec<u8>, WorkerError> {
    let mut w = W::default();
    w.blocks(&doc.blocks, 0);
    let footnotes = footnotes_part(&mut w);
    let mut rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>",
    );
    for (n, url) in w.links.iter().enumerate() {
        rels.push_str(&format!("<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>", n + 3, xml_escape(url)));
    }
    for (n, kind, _) in w.media.files() {
        rels.push_str(&format!("<Relationship Id=\"rIdImg{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/{}\"/>", Media::name(n, kind)));
    }
    if footnotes.is_some() {
        rels.push_str("<Relationship Id=\"rIdFn\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes\" Target=\"footnotes.xml\"/><Relationship Id=\"rIdSet\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings\" Target=\"settings.xml\"/>");
    }
    rels.push_str("</Relationships>");
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document {DOC_NS}><w:body>{}<w:p/><w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        w.out
    );
    let core = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title></cp:coreProperties>",
        xml_escape(&doc.title)
    );
    let mut pkg = Pkg::new();
    let mut types = CONTENT_TYPES.to_owned();
    let defaults: String = [PictureKind::Png, PictureKind::Jpeg, PictureKind::Gif]
        .into_iter()
        .filter(|k| w.media.has(*k))
        .map(|k| {
            format!(
                "<Default Extension=\"{}\" ContentType=\"{}\"/>",
                k.extension(),
                k.mime()
            )
        })
        .collect();
    types = types.replacen(
        "<Default Extension=\"xml\"",
        &format!("{defaults}<Default Extension=\"xml\""),
        1,
    );
    if footnotes.is_some() {
        types = types.replace(
            "</Types>",
            "<Override PartName=\"/word/footnotes.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml\"/><Override PartName=\"/word/settings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml\"/></Types>",
        );
    }
    pkg.add("[Content_Types].xml", &types)?;
    pkg.add("_rels/.rels", ROOT_RELS)?;
    pkg.add("word/document.xml", &document)?;
    pkg.add("word/_rels/document.xml.rels", &rels)?;
    pkg.add("word/styles.xml", &styles())?;
    pkg.add("word/numbering.xml", &numbering(&w.ordered_lists))?;
    if let Some(x) = &footnotes {
        pkg.add("word/footnotes.xml", x)?;
        pkg.add("word/settings.xml", SETTINGS)?;
    }
    pkg.add("docProps/core.xml", &core)?;
    for (n, kind, bytes) in w.media.files() {
        pkg.add_bytes(&format!("word/media/{}", Media::name(n, kind)), bytes)?;
    }
    pkg.finish()
}
