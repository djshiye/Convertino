//! The document model as a standalone HTML5 page.

use super::model::{Block, Document, Inline, Inlines, safe_url, xml_escape};
use super::picture::base64_encode;

const STYLE: &str = "body{font-family:system-ui,sans-serif;line-height:1.55;max-width:46rem;margin:2rem auto;padding:0 1rem;color:#222}\
h1,h2,h3,h4,h5,h6{line-height:1.25;margin:1.6em 0 .5em}\
pre,code{font-family:ui-monospace,monospace;background:#f3f3f3}\
pre{padding:.8rem;overflow:auto;border-radius:6px}code{padding:.1em .3em;border-radius:4px}pre code{padding:0;background:none}\
blockquote{margin:1em 0;padding:.1em 1em;border-left:4px solid #ccc;color:#555}\
table{border-collapse:collapse;margin:1em 0}th,td{border:1px solid #ccc;padding:.35em .7em;text-align:left}th{background:#f3f3f3}\
img{max-width:100%;height:auto}a{color:#1c5fb5}hr{border:0;border-top:1px solid #ccc;margin:2em 0}";

fn inlines(items: &[Inline], out: &mut String) {
    for i in items {
        match i {
            Inline::Text(t) => out.push_str(&xml_escape(t)),
            Inline::Strong(c) => tag(out, "strong", c),
            Inline::Emph(c) => tag(out, "em", c),
            Inline::Code(t) => {
                out.push_str("<code>");
                out.push_str(&xml_escape(t));
                out.push_str("</code>");
            }
            Inline::Link { text, url } => match safe_url(url) {
                Some(u) => {
                    out.push_str(&format!("<a href=\"{}\">", xml_escape(u)));
                    inlines(text, out);
                    out.push_str("</a>");
                }
                None => inlines(text, out),
            },
            Inline::LineBreak => out.push_str("<br>\n"),
            Inline::Note(_) => {}
        }
    }
}

fn tag(out: &mut String, name: &str, c: &Inlines) {
    out.push_str(&format!("<{name}>"));
    inlines(c, out);
    out.push_str(&format!("</{name}>"));
}

fn blocks(bs: &[Block], out: &mut String) {
    for b in bs {
        match b {
            Block::Heading(l, i) => {
                let n = (*l).clamp(1, 6);
                out.push_str(&format!("<h{n}>"));
                inlines(i, out);
                out.push_str(&format!("</h{n}>\n"));
            }
            Block::Paragraph(i) => {
                out.push_str("<p>");
                inlines(i, out);
                out.push_str("</p>\n");
            }
            Block::List { ordered, items } => {
                let t = if *ordered { "ol" } else { "ul" };
                out.push_str(&format!("<{t}>\n"));
                for item in items {
                    out.push_str("<li>");
                    blocks(item, out);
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
                blocks(c, out);
                out.push_str("</blockquote>\n");
            }
            Block::Table { header, rows, .. } => {
                out.push_str("<table>\n<thead><tr>");
                for c in header {
                    out.push_str("<th>");
                    inlines(c, out);
                    out.push_str("</th>");
                }
                out.push_str("</tr></thead>\n<tbody>\n");
                for r in rows {
                    out.push_str("<tr>");
                    for c in r {
                        out.push_str("<td>");
                        inlines(c, out);
                        out.push_str("</td>");
                    }
                    out.push_str("</tr>\n");
                }
                out.push_str("</tbody>\n</table>\n");
            }
            Block::Rule => out.push_str("<hr>\n"),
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
    blocks(&doc.blocks, &mut out);
    out.push_str("</body>\n</html>\n");
    out
}
