//! HTML to the document model. Scripts, styles and anything that would load
//! other content are ignored; nothing is ever fetched.

use ego_tree::iter::Edge;
use scraper::{Html, Node};

use super::builder::{Builder, Kind};
use super::model::{Align, Document, MAX_PICTURE_BYTES, Picture};
use super::picture::base64_decode;
use crate::protocol::WorkerError;

/// The bytes of a `data:image/png|jpeg|gif;base64,...` address, if that is
/// what `src` is. Anything else (a path, a web address, other types or
/// encodings) is not read.
fn data_uri(src: &str) -> Option<Vec<u8>> {
    let src = src.trim_start();
    let head = src.get(..src.find(',')?)?;
    let body = src.get(head.len() + 1..)?;
    let head = head.to_ascii_lowercase();
    let mut parts = head.strip_prefix("data:")?.split(';');
    let mime = parts.next()?.trim();
    if !matches!(mime, "image/png" | "image/jpeg" | "image/jpg" | "image/gif")
        || !parts.any(|p| p.trim() == "base64")
        || body.len() > MAX_PICTURE_BYTES / 3 * 4 + 16
    {
        return None;
    }
    base64_decode(body, MAX_PICTURE_BYTES)
}

/// Elements whose whole content is left out.
const IGNORED: &[&str] = &[
    "head", "script", "style", "template", "noscript", "iframe", "object", "embed", "svg", "math",
    "select", "button", "textarea", "audio", "video", "canvas", "map",
];

/// Elements that only start a new run of text.
const FLOW: &[&str] = &[
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "nav",
    "aside",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "address",
    "details",
    "summary",
    "dl",
    "dt",
    "dd",
    "center",
    "caption",
    "tbody",
    "thead",
    "tfoot",
    "body",
    "html",
];

fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

/// A cell's alignment from its `align` attribute or `text-align` style.
fn cell_align(attr: Option<&str>, style: Option<&str>) -> Option<Align> {
    let from_style = style.and_then(|s| {
        s.split(';').find_map(|d| {
            let (k, v) = d.split_once(':')?;
            (k.trim().eq_ignore_ascii_case("text-align")).then(|| v.trim().to_owned())
        })
    });
    let v = from_style.or_else(|| attr.map(str::to_owned))?;
    match v.to_ascii_lowercase().as_str() {
        "left" | "start" => Some(Align::Left),
        "center" | "middle" => Some(Align::Center),
        "right" | "end" => Some(Align::Right),
        _ => None,
    }
}

/// Whether a `style` attribute asks for a page break before and after the
/// element.
fn page_breaks(style: Option<&str>) -> (bool, bool) {
    let mut out = (false, false);
    for d in style.unwrap_or_default().split(';') {
        let Some((k, v)) = d.split_once(':') else {
            continue;
        };
        let page = matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "always" | "page" | "left" | "right" | "recto" | "verso"
        );
        match k.trim().to_ascii_lowercase().as_str() {
            "page-break-before" | "break-before" => out.0 = page,
            "page-break-after" | "break-after" => out.1 = page,
            _ => {}
        }
    }
    out
}

/// Deepest nesting of tags that need an end tag, estimated without parsing.
/// The HTML parser slows down badly on thousands of nested elements, and no
/// real page nests anywhere near [`MAX_NESTING`].
fn nesting(html: &str) -> usize {
    const OPTIONAL_END: &[&str] = &[
        "p", "li", "dt", "dd", "tr", "td", "th", "thead", "tbody", "tfoot", "option", "optgroup",
        "colgroup", "caption", "body", "head", "html",
    ];
    const VOID: &[&str] = &[
        "br", "hr", "img", "input", "meta", "link", "area", "base", "col", "embed", "source",
        "track", "wbr", "param",
    ];
    let (mut depth, mut max) = (0usize, 0usize);
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        rest = rest.get(i + 1..).unwrap_or_default();
        let closing = rest.starts_with('/');
        let name_start = if closing { 1 } else { 0 };
        let name: String = rest
            .get(name_start..)
            .unwrap_or_default()
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() || OPTIONAL_END.contains(&name.as_str()) || VOID.contains(&name.as_str())
        {
            continue;
        }
        if closing {
            depth = depth.saturating_sub(1);
        } else {
            depth += 1;
            max = max.max(depth);
        }
    }
    max
}

/// Deepest tag nesting accepted.
const MAX_NESTING: usize = 1500;

/// What one open element changed.
struct Open {
    opened: bool,
    pre: bool,
    code: bool,
    flow: bool,
    /// A page break follows the element.
    after: bool,
}

/// Reads an HTML document or fragment.
pub fn read(text: &str, title: &str) -> Result<Document, WorkerError> {
    read_with(text, title, &mut |_| None)
}

/// XHTML may open with a DOCTYPE that declares its own entities in an
/// internal subset (`<!DOCTYPE html [<!ENTITY a "...">]>`). An HTML parser
/// ends the DOCTYPE at the first `>` and shows the rest as text. The whole
/// DOCTYPE is dropped here, and references to the entities it declared are
/// dropped too: they are never expanded, so a book can't blow itself up.
fn without_subset(text: &str) -> std::borrow::Cow<'_, str> {
    let head = text.get(..text.len().min(4096)).unwrap_or(text);
    let Some(start) = head.to_ascii_lowercase().find("<!doctype") else {
        return text.into();
    };
    let rest = text.get(start..).unwrap_or_default();
    let open = rest.find('[');
    if open.is_none_or(|o| rest.find('>').is_some_and(|g| g < o)) {
        return text.into();
    }
    // The subset ends at the first `]` outside quotes, then `>`.
    let mut quote: Option<char> = None;
    let mut close = None;
    for (i, c) in rest.char_indices().skip_while(|(i, _)| Some(*i) <= open) {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, ']') => {
                close = rest.get(i..).and_then(|r| r.find('>')).map(|g| i + g);
                break;
            }
            _ => {}
        }
    }
    let Some(end) = close else {
        return text.into();
    };
    let subset = rest.get(..end).unwrap_or_default();
    let names: Vec<String> = subset
        .split("<!ENTITY")
        .skip(1)
        .filter_map(|d| d.split_whitespace().next())
        .filter(|n| *n != "%")
        .map(|n| format!("&{n};"))
        .collect();
    let mut out = String::with_capacity(text.len());
    out.push_str(text.get(..start).unwrap_or_default());
    out.push_str(rest.get(end + 1..).unwrap_or_default());
    for n in &names {
        out = out.replace(n.as_str(), "");
    }
    out.into()
}

/// Reads HTML whose pictures may also come from `resolve`, which gets an
/// `<img src>` that is not a `data:` address (used for the pictures inside
/// an EPUB; nothing is ever fetched).
pub fn read_with(
    text: &str,
    title: &str,
    resolve: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Document, WorkerError> {
    if nesting(text) > MAX_NESTING {
        return Err(WorkerError::TooLarge);
    }
    let text = without_subset(text);
    let html = Html::parse_document(&text);
    let mut b = Builder::new();
    // Per open element: what it opened, so closing undoes exactly that.
    let mut open: Vec<Open> = Vec::new();
    let mut skip = 0usize;
    let mut pre = 0usize;
    let mut code = 0usize;
    // A line break was just added: HTML drops the spaces that follow it.
    let mut after_break = false;
    for edge in html.tree.root().traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(el) => {
                    if skip > 0 || IGNORED.contains(&el.name()) {
                        skip += 1;
                        continue;
                    }
                    let name = el.name();
                    let (page_before, page_after) = page_breaks(el.attr("style"));
                    if page_before {
                        b.break_flow();
                        b.page_break();
                    }
                    let mut opened = 0u8;
                    let mut is_pre = false;
                    let mut is_code = false;
                    match name {
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                            b.break_flow();
                            let n = name.as_bytes().get(1).map_or(1, |d| d - b'0');
                            b.begin(Kind::Heading(n));
                            opened = 1;
                        }
                        "p" => {
                            b.break_flow();
                            b.begin(Kind::Paragraph);
                            opened = 1;
                        }
                        "blockquote" => {
                            b.break_flow();
                            b.begin(Kind::Quote);
                            opened = 1;
                        }
                        "ul" | "ol" | "menu" | "dir" => {
                            b.break_flow();
                            let start = el
                                .attr("start")
                                .and_then(|v| v.trim().parse::<u32>().ok())
                                .unwrap_or(1);
                            b.begin(Kind::List((name == "ol").then_some(start)));
                            opened = 1;
                        }
                        "li" => {
                            b.break_flow();
                            b.begin(Kind::Item);
                            opened = 1;
                        }
                        "pre" => {
                            b.break_flow();
                            b.begin(Kind::CodeBlock);
                            opened = 1;
                            is_pre = true;
                        }
                        "table" => {
                            b.break_flow();
                            b.begin(Kind::Table);
                            opened = 1;
                        }
                        "tr" => {
                            b.begin(Kind::Row);
                            opened = 1;
                        }
                        "td" | "th" => {
                            b.begin(Kind::Cell);
                            if let Some(a) = cell_align(el.attr("align"), el.attr("style")) {
                                b.cell_align(a);
                            }
                            let num =
                                |n: &str| el.attr(n).and_then(|v| v.trim().parse::<usize>().ok());
                            let (cols, rows) =
                                (num("colspan").unwrap_or(1), num("rowspan").unwrap_or(1));
                            if cols > 1 || rows > 1 {
                                b.cell_span(cols, rows, true);
                            }
                            opened = 1;
                        }
                        "strong" | "b" => {
                            b.begin(Kind::Strong);
                            opened = 1;
                        }
                        "em" | "i" | "cite" | "dfn" | "var" => {
                            b.begin(Kind::Emph);
                            opened = 1;
                        }
                        "s" | "del" | "strike" => {
                            b.begin(Kind::Strike);
                            opened = 1;
                        }
                        "a" => {
                            if let Some(href) = el.attr("href") {
                                b.begin(Kind::Link(href.trim().to_owned()));
                                opened = 1;
                            }
                        }
                        "code" | "kbd" | "samp" | "tt" => is_code = pre == 0,
                        "br" => {
                            b.line_break();
                            after_break = true;
                        }
                        "hr" => b.rule(),
                        "img" => {
                            let alt = el.attr("alt").unwrap_or("").trim();
                            let data = el
                                .attr("src")
                                .filter(|_| b.picture_room())
                                .and_then(|src| data_uri(src).or_else(|| resolve(src)));
                            match data {
                                Some(d) => b.picture(Picture::with_data(alt, d, None)),
                                None => b.image(alt),
                            }
                        }
                        n if FLOW.contains(&n) => b.break_flow(),
                        _ => {}
                    }
                    pre += usize::from(is_pre);
                    code += usize::from(is_code);
                    open.push(Open {
                        opened: opened > 0,
                        pre: is_pre,
                        code: is_code,
                        flow: FLOW.contains(&name),
                        after: page_after,
                    });
                }
                Node::Text(t) => {
                    if skip > 0 {
                        continue;
                    }
                    let s: &str = t;
                    if pre > 0 {
                        b.text(s);
                    } else {
                        let mut s = collapse(s);
                        if after_break {
                            s = s.trim_start().to_owned();
                        }
                        after_break &= s.is_empty();
                        if code > 0 {
                            b.code(&s);
                        } else {
                            b.text(&s);
                        }
                    }
                }
                _ => {}
            },
            Edge::Close(node) => {
                if !matches!(node.value(), Node::Element(_)) {
                    continue;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                let Some(o) = open.pop() else {
                    continue;
                };
                if o.opened {
                    b.end();
                }
                pre = pre.saturating_sub(usize::from(o.pre));
                code = code.saturating_sub(usize::from(o.code));
                if o.flow {
                    b.break_flow();
                }
                if o.after {
                    b.break_flow();
                    b.page_break();
                }
            }
        }
    }
    Ok(b.finish(title))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::worker::doc::model::{Block, inline_text};

    fn texts(html: &str) -> Vec<String> {
        read(html, "t")
            .unwrap()
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Heading(_, i) | Block::Paragraph(i) => Some(inline_text(i)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_doctype_subset_is_dropped_and_its_entities_never_expanded() {
        let x = r#"<?xml version="1.0"?><!DOCTYPE html [<!ENTITY a "aaaa"><!ENTITY b "]>&a;&a;">]><html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Ch &a;&b;</h1><p>Body &amp; more</p></body></html>"#;
        assert_eq!(texts(x), ["Ch", "Body & more"]);
        // An ordinary DOCTYPE is left alone.
        let plain = "<!DOCTYPE html><html><body><p>Hi</p></body></html>";
        assert!(matches!(
            without_subset(plain),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(texts(plain), ["Hi"]);
    }
}
