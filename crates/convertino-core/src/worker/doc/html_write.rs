//! The document model as a standalone HTML5 page.

use super::model::{Align, Block, Document, Inline, Inlines, safe_url, xml_escape};
use super::picture::base64_encode;
use super::spans::{Slot, SpanMap};

/// Footnotes met so far, in order; they are listed after the body.
#[derive(Default)]
struct Notes<'a>(Vec<&'a [Block]>);

fn align_attr(a: Option<&Align>) -> &'static str {
    match a {
        Some(Align::Left) => " style=\"text-align:left\"",
        Some(Align::Center) => " style=\"text-align:center\"",
        Some(Align::Right) => " style=\"text-align:right\"",
        _ => "",
    }
}

const STYLE: &str = "body{font-family:system-ui,sans-serif;line-height:1.55;max-width:46rem;margin:2rem auto;padding:0 1rem;color:#222}\
h1,h2,h3,h4,h5,h6{line-height:1.25;margin:1.6em 0 .5em}\
pre,code{font-family:ui-monospace,monospace;background:#f3f3f3}\
pre{padding:.8rem;overflow:auto;border-radius:6px}code{padding:.1em .3em;border-radius:4px}pre code{padding:0;background:none}\
blockquote{margin:1em 0;padding:.1em 1em;border-left:4px solid #ccc;color:#555}\
table{border-collapse:collapse;margin:1em 0}th,td{border:1px solid #ccc;padding:.35em .7em;text-align:left}th{background:#f3f3f3}\
img{max-width:100%;height:auto}a{color:#1c5fb5}hr{border:0;border-top:1px solid #ccc;margin:2em 0}";

fn inlines<'a>(items: &'a [Inline], out: &mut String, cx: &mut Notes<'a>) {
    for i in items {
        match i {
            Inline::Text(t) => out.push_str(&xml_escape(t)),
            Inline::Strong(c) => tag(out, "strong", c, cx),
            Inline::Emph(c) => tag(out, "em", c, cx),
            Inline::Strike(c) => tag(out, "s", c, cx),
            Inline::Code(t) => {
                out.push_str("<code>");
                out.push_str(&xml_escape(t));
                out.push_str("</code>");
            }
            Inline::Link { text, url } => match safe_url(url) {
                Some(u) => {
                    out.push_str(&format!("<a href=\"{}\">", xml_escape(&u)));
                    inlines(text, out, cx);
                    out.push_str("</a>");
                }
                None => inlines(text, out, cx),
            },
            Inline::LineBreak => out.push_str("<br>\n"),
            Inline::Note(b) => {
                cx.0.push(b);
                let n = cx.0.len();
                out.push_str(&format!(
                    "<sup><a href=\"#fn{n}\" id=\"fnref{n}\">{n}</a></sup>"
                ));
            }
        }
    }
}

fn tag<'a>(out: &mut String, name: &str, c: &'a Inlines, cx: &mut Notes<'a>) {
    out.push_str(&format!("<{name}>"));
    inlines(c, out, cx);
    out.push_str(&format!("</{name}>"));
}

fn blocks<'a>(bs: &'a [Block], out: &mut String, cx: &mut Notes<'a>) {
    for b in bs {
        match b {
            Block::Heading(l, i) => {
                let n = (*l).clamp(1, 6);
                out.push_str(&format!("<h{n}>"));
                inlines(i, out, cx);
                out.push_str(&format!("</h{n}>\n"));
            }
            Block::Paragraph(i) => {
                out.push_str("<p>");
                inlines(i, out, cx);
                out.push_str("</p>\n");
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                let t = if *ordered { "ol" } else { "ul" };
                if *ordered && *start != 1 {
                    out.push_str(&format!("<ol start=\"{start}\">\n"));
                } else {
                    out.push_str(&format!("<{t}>\n"));
                }
                for item in items {
                    out.push_str("<li>");
                    blocks(item, out, cx);
                    out.push_str("</li>\n");
                }
                out.push_str(&format!("</{t}>\n"));
            }
            Block::CodeBlock(t) => {
                out.push_str("<pre><code>");
                out.push_str(&xml_escape(t));
                out.push_str("</code></pre>\n");
            }
            Block::Quote(c) => {
                out.push_str("<blockquote>\n");
                blocks(c, out, cx);
                out.push_str("</blockquote>\n");
            }
            Block::Table {
                header,
                rows,
                align,
                spans,
            } => {
                let ncols = rows
                    .iter()
                    .map(Vec::len)
                    .chain([header.len()])
                    .max()
                    .unwrap_or(0);
                let map = SpanMap::new(spans, rows.len() + 1, ncols);
                let mut row = |n: usize, cells: &'a [Inlines], tag: &str, out: &mut String| {
                    out.push_str("<tr>");
                    for (i, c) in cells.iter().enumerate() {
                        let extra = match map.at(n, i) {
                            Slot::Covered(..) => continue,
                            Slot::Origin(cs, rs) => format!(
                                "{}{}",
                                if cs > 1 {
                                    format!(" colspan=\"{cs}\"")
                                } else {
                                    String::new()
                                },
                                if rs > 1 {
                                    format!(" rowspan=\"{rs}\"")
                                } else {
                                    String::new()
                                },
                            ),
                            Slot::Free => String::new(),
                        };
                        out.push_str(&format!("<{tag}{}{extra}>", align_attr(align.get(i))));
                        inlines(c, out, cx);
                        out.push_str(&format!("</{tag}>"));
                    }
                    out.push_str("</tr>");
                };
                out.push_str("<table>\n<thead>");
                row(0, header, "th", out);
                out.push_str("</thead>\n<tbody>\n");
                for (n, r) in rows.iter().enumerate() {
                    row(n + 1, r, "td", out);
                    out.push('\n');
                }
                out.push_str("</tbody>\n</table>\n");
            }
            Block::Rule => out.push_str("<hr>\n"),
            Block::PageBreak => out.push_str("<div style=\"break-after:page\"></div>\n"),
            Block::Image(p) => match &p.data {
                Some((kind, data)) => out.push_str(&format!(
                    "<p><img src=\"data:{};base64,{}\" alt=\"{}\"></p>\n",
                    kind.mime(),
                    base64_encode(data),
                    xml_escape(&p.alt)
                )),
                None => out.push_str(&format!("<p><em>{}</em></p>\n", xml_escape(&p.alt))),
            },
        }
    }
}

/// Writes the document as a complete HTML page.
pub fn write(doc: &Document) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str(&format!("<title>{}</title>\n", xml_escape(&doc.title)));
    out.push_str(&format!("<style>{STYLE}</style>\n</head>\n<body>\n"));
    let mut cx = Notes::default();
    blocks(&doc.blocks, &mut out, &mut cx);
    if !cx.0.is_empty() {
        out.push_str("<section class=\"footnotes\">\n<hr>\n<ol>\n");
        for (i, note) in cx.0.iter().enumerate() {
            let n = i + 1;
            let mut body = String::new();
            // Notes inside notes are left out.
            blocks(note, &mut body, &mut Notes::default());
            let back = format!(" <a href=\"#fnref{n}\">\u{21a9}</a>");
            match body.strip_suffix("</p>\n") {
                Some(head) => body = format!("{head}{back}</p>\n"),
                None => body.push_str(&format!("<p>{}</p>\n", back.trim_start())),
            }
            out.push_str(&format!("<li id=\"fn{n}\">{body}</li>\n"));
        }
        out.push_str("</ol>\n</section>\n");
    }
    out.push_str("</body>\n</html>\n");
    out
}
