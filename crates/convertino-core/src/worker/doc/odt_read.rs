//! ODT (OpenDocument text) to the document model: headings, paragraphs,
//! simple bold and italic spans, lists, tables and links.

use std::collections::HashMap;
use std::io::Cursor;

use super::builder::{Builder, Kind};
use super::model::Document;
use super::xml::{Elem, Ev, parse, part};
use crate::protocol::WorkerError;

/// Formatting an automatic style asks for.
#[derive(Default, Clone, Copy)]
struct Look {
    bold: bool,
    italic: bool,
}

#[derive(Default)]
struct Reader {
    b: Builder,
    looks: HashMap<String, Look>,
    /// Numbered levels per list style name.
    numbered: HashMap<String, Vec<bool>>,
    style: Option<String>,
    list_style: Option<String>,
    /// Per open `text:span`/`text:a`: containers it opened.
    inline: Vec<u8>,
    /// Per open `text:list`: its style name and nesting level.
    lists: Vec<Option<String>>,
    skip: usize,
    in_text_block: usize,
    /// Open elements that need an `end` on close, by name.
    open: Vec<&'static str>,
    /// Only style definitions count (styles.xml also holds page headers).
    styles_only: bool,
}

impl Reader {
    fn event(&mut self, ev: Ev) {
        if self.skip > 0 {
            match ev {
                Ev::Start(_) => self.skip += 1,
                Ev::End(_) => self.skip -= 1,
                Ev::Text(_) => {}
            }
            return;
        }
        match ev {
            Ev::Start(e) => self.start(&e),
            Ev::End(n) => self.end(&n),
            Ev::Text(t) => {
                if self.in_text_block > 0 {
                    self.b.text(&t);
                }
            }
        }
    }

    fn lookup(&self, e: &Elem) -> Look {
        e.attr("style-name")
            .and_then(|s| self.looks.get(s))
            .copied()
            .unwrap_or_default()
    }

    fn start(&mut self, e: &Elem) {
        let style_tag = matches!(
            e.name.as_str(),
            "style"
                | "text-properties"
                | "list-style"
                | "list-level-style-number"
                | "list-level-style-bullet"
                | "list-level-style-image"
        );
        if self.styles_only && !style_tag {
            return;
        }
        match e.name.as_str() {
            "tracked-changes" | "note" | "annotation" | "sequence-decls" | "frame" | "forms"
            | "scripts" | "font-face-decls" => self.skip = 1,
            "h" => {
                let level = e
                    .attr("outline-level")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1);
                self.b.break_flow();
                self.b.begin(Kind::Heading(level));
                self.in_text_block += 1;
                self.open.push("block");
            }
            "p" => {
                let style = e
                    .attr("style-name")
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .replace("_20_", "");
                self.b.break_flow();
                match style.as_str() {
                    "horizontalline" => self.b.rule(),
                    "preformattedtext" | "sourcecode" => {
                        self.b.begin(Kind::CodeBlock);
                        self.in_text_block += 1;
                        self.open.push("block");
                        return;
                    }
                    "quotations" | "quote" | "blockquote" => {
                        self.b.begin(Kind::Quote);
                        self.b.begin(Kind::Paragraph);
                        self.in_text_block += 1;
                        self.open.push("quote");
                        return;
                    }
                    _ => {}
                }
                self.b.begin(Kind::Paragraph);
                self.in_text_block += 1;
                self.open.push("block");
            }
            "list" => {
                let style = e
                    .attr("style-name")
                    .map(str::to_owned)
                    .or_else(|| self.lists.iter().rev().flatten().next().cloned());
                let level = self.lists.len();
                let ordered = style
                    .as_ref()
                    .and_then(|s| self.numbered.get(s))
                    .and_then(|l| l.get(level))
                    .copied()
                    .unwrap_or(false);
                self.lists.push(style);
                self.b.break_flow();
                self.b.begin(Kind::List(ordered));
                self.open.push("list");
            }
            "list-item" | "list-header" => {
                self.b.begin(Kind::Item);
                self.open.push("item");
            }
            "table" => {
                self.b.break_flow();
                self.b.begin(Kind::Table);
                self.open.push("table");
            }
            "table-row" => {
                self.b.begin(Kind::Row);
                self.open.push("row");
            }
            "table-cell" => {
                self.b.begin(Kind::Cell);
                self.open.push("cell");
            }
            "span" => {
                let look = self.lookup(e);
                let mut n = 0u8;
                if look.bold {
                    self.b.begin(Kind::Strong);
                    n += 1;
                }
                if look.italic {
                    self.b.begin(Kind::Emph);
                    n += 1;
                }
                self.inline.push(n);
                self.open.push("span");
            }
            "a" => {
                let url = e.attr("href").unwrap_or_default().to_owned();
                self.b.begin(Kind::Link(url));
                self.inline.push(1);
                self.open.push("span");
            }
            "line-break" => self.b.line_break(),
            "tab" => self.b.text("\t"),
            "s" => {
                let n: usize = e.attr("c").and_then(|v| v.parse().ok()).unwrap_or(1);
                self.b.text(&" ".repeat(n.min(200)));
            }
            // Automatic styles: remember what each name looks like.
            "style" => {
                self.style = e.attr("name").map(str::to_owned);
                if let Some(n) = &self.style {
                    self.looks.entry(n.clone()).or_default();
                }
            }
            "text-properties" => {
                if let Some(n) = self.style.clone() {
                    let l = self.looks.entry(n).or_default();
                    l.bold |= matches!(e.attr("font-weight"), Some("bold" | "700" | "800" | "900"));
                    l.italic |= matches!(e.attr("font-style"), Some("italic" | "oblique"));
                }
            }
            "list-style" => {
                self.list_style = e.attr("name").map(str::to_owned);
                if let Some(n) = &self.list_style {
                    self.numbered.entry(n.clone()).or_default();
                }
            }
            "list-level-style-number" | "list-level-style-bullet" | "list-level-style-image" => {
                if let Some(n) = self.list_style.clone() {
                    let ordered = e.name == "list-level-style-number";
                    self.numbered.entry(n).or_default().push(ordered);
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        if self.styles_only && !matches!(name, "style" | "list-style") {
            return;
        }
        match name {
            "style" => self.style = None,
            "list-style" => self.list_style = None,
            "h" | "p" | "list" | "list-item" | "list-header" | "table" | "table-row"
            | "table-cell" | "span" | "a" => {
                let Some(kind) = self.open.pop() else {
                    return;
                };
                match kind {
                    "block" => {
                        self.in_text_block = self.in_text_block.saturating_sub(1);
                        self.b.end();
                    }
                    "quote" => {
                        self.in_text_block = self.in_text_block.saturating_sub(1);
                        self.b.end();
                        self.b.end();
                    }
                    "list" => {
                        self.lists.pop();
                        self.b.end();
                    }
                    "span" => {
                        for _ in 0..self.inline.pop().unwrap_or(0) {
                            self.b.end();
                        }
                    }
                    _ => self.b.end(),
                }
            }
            _ => {}
        }
    }
}

/// Reads an ODT file's bytes.
pub fn read(data: &[u8], title: &str) -> Result<Document, WorkerError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| WorkerError::Damaged)?;
    let content = part(&mut zip, "content.xml")?.ok_or(WorkerError::Damaged)?;
    let mut r = Reader::default();
    // Named styles (such as a "Strong" span style) live in styles.xml.
    if let Some(s) = part(&mut zip, "styles.xml")? {
        r.styles_only = true;
        parse(&s, |ev| r.event(ev))?;
        r.styles_only = false;
    }
    parse(&content, |ev| r.event(ev))?;
    Ok(r.b.finish(title))
}
