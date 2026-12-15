//! Plain text: just the words, laid out so they still read well.
//!
//! Headings are underlined, lists keep their bullets and numbers, tables are
//! lined up in columns, links keep their address in brackets, and footnotes
//! become numbered notes at the end. Bold, italics and pictures have no
//! plain-text form: their words stay, a picture keeps its description.

use unicode_width::UnicodeWidthStr;

use super::model::{Block, Document, Inline, safe_url, table_width};

/// Widest a table may be, in columns of text, before it is written as one
/// "header: value" group per row instead.
const MAX_TABLE_WIDTH: usize = 100;

#[derive(Default)]
struct Cx<'a> {
    notes: Vec<&'a [Block]>,
}

/// Writes the document as UTF-8 plain text with `\n` line ends.
pub fn write(doc: &Document) -> String {
    let mut cx = Cx::default();
    let mut parts = Vec::new();
    blocks(&doc.blocks, &mut parts, &mut cx);
    // Notes are listed once, after the text; notes inside notes are left out.
    let notes = std::mem::take(&mut cx.notes);
    if !notes.is_empty() {
        parts.push("Notes\n-----".to_owned());
        for (n, note) in notes.iter().enumerate() {
            let mut inner = Vec::new();
            blocks(note, &mut inner, &mut Cx::default());
            let marker = format!("[{}] ", n + 1);
            let pad = " ".repeat(marker.width());
            parts.push(prefix_lines(&inner.join("\n\n"), &marker, &pad));
        }
    }
    let mut s = parts.join("\n\n");
    s.push('\n');
    s
}

fn blocks<'a>(list: &'a [Block], out: &mut Vec<String>, cx: &mut Cx<'a>) {
    for b in list {
        if let Some(t) = block(b, cx)
            && !t.trim().is_empty()
        {
            out.push(t);
        }
    }
}

fn block<'a>(b: &'a Block, cx: &mut Cx<'a>) -> Option<String> {
    Some(match b {
        Block::Heading(level, i) => {
            let t = one_line(&inlines(i, cx));
            match level {
                1 => underline(&t, '='),
                2 => underline(&t, '-'),
                _ => t,
            }
        }
        Block::Paragraph(i) => inlines(i, cx),
        Block::List {
            ordered,
            start,
            items,
        } => {
            let mut lines = Vec::new();
            for (n, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}. ", u64::from(*start) + n as u64)
                } else {
                    "• ".to_owned()
                };
                let mut inner = Vec::new();
                blocks(item, &mut inner, cx);
                // Items of a tight list stay on consecutive lines.
                let body = inner.join("\n");
                let pad = " ".repeat(marker.width());
                lines.push(prefix_lines(&body, &marker, &pad));
            }
            lines.join("\n")
        }
        Block::CodeBlock(t) => prefix_lines(t.trim_end_matches('\n'), "    ", "    "),
        Block::Quote(c) => {
            let mut inner = Vec::new();
            blocks(c, &mut inner, cx);
            prefix_lines(&inner.join("\n\n"), "> ", "> ")
        }
        Block::Table { header, rows, .. } => table(header, rows, cx),
        Block::Rule => "* * *".to_owned(),
        Block::Image(p) => {
            let alt = one_line(p.alt.trim());
            if alt.is_empty() {
                "[Picture]".to_owned()
            } else {
                format!("[Picture: {alt}]")
            }
        }
        Block::PageBreak => return None,
    })
}

fn inlines<'a>(items: &'a [Inline], cx: &mut Cx<'a>) -> String {
    let mut s = String::new();
    for i in items {
        match i {
            Inline::Text(t) | Inline::Code(t) => s.push_str(t),
            Inline::Strong(c) | Inline::Emph(c) | Inline::Strike(c) => {
                s.push_str(&inlines(c, cx));
            }
            Inline::Link { text, url } => {
                let words = inlines(text, cx);
                match safe_url(url) {
                    // In-page links and links that spell out their own
                    // address keep only the words.
                    Some(u) if !u.starts_with('#') && !same_address(&words, &u) => {
                        let shown = u.strip_prefix("mailto:").unwrap_or(&u);
                        if words.trim().is_empty() {
                            s.push_str(shown);
                        } else {
                            s.push_str(&format!("{words} ({shown})"));
                        }
                    }
                    _ => s.push_str(&words),
                }
            }
            Inline::LineBreak => s.push('\n'),
            Inline::Note(b) => {
                cx.notes.push(b);
                s.push_str(&format!("[{}]", cx.notes.len()));
            }
        }
    }
    s
}

/// Whether a link's words already are its address ("example.com" for
/// "https://example.com/").
fn same_address(words: &str, url: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        let s = ["https://", "http://", "mailto:"]
            .iter()
            .find_map(|p| s.strip_prefix(p).map(str::to_owned))
            .unwrap_or(s);
        let s = s.strip_prefix("www.").map(str::to_owned).unwrap_or(s);
        s.trim_end_matches('/').to_owned()
    };
    norm(words) == norm(url)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn underline(t: &str, c: char) -> String {
    let w = t.width().clamp(3, 80);
    format!("{t}\n{}", c.to_string().repeat(w))
}

/// Puts `first` before the first line and `rest` before every other one.
fn prefix_lines(text: &str, first: &str, rest: &str) -> String {
    let mut out = String::new();
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let p = if n == 0 { first } else { rest };
        if line.is_empty() {
            out.push_str(p.trim_end());
        } else {
            out.push_str(p);
            out.push_str(line);
        }
    }
    out
}

fn table<'a>(header: &'a [Vec<Inline>], rows: &'a [Vec<Vec<Inline>>], cx: &mut Cx<'a>) -> String {
    let cols = table_width(header, rows);
    let cells = |r: &'a [Vec<Inline>], cx: &mut Cx<'a>| -> Vec<String> {
        (0..cols)
            .map(|c| {
                r.get(c)
                    .map(|i| one_line(&inlines(i, cx)))
                    .unwrap_or_default()
            })
            .collect()
    };
    let head = cells(header, cx);
    let body: Vec<Vec<String>> = rows.iter().map(|r| cells(r, cx)).collect();
    let widths: Vec<usize> = (0..cols)
        .map(|c| {
            std::iter::once(&head)
                .chain(body.iter())
                .filter_map(|r| r.get(c))
                .map(|s| s.width())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let total = widths.iter().sum::<usize>() + 2 * cols.saturating_sub(1);
    if total > MAX_TABLE_WIDTH && cols > 1 {
        return record_table(&head, &body);
    }
    let numeric: Vec<bool> = (0..cols)
        .map(|c| {
            let mut vals = body
                .iter()
                .filter_map(|r| r.get(c))
                .filter(|s| !s.is_empty());
            let first = vals.next();
            first.is_some_and(|f| looks_numeric(f)) && vals.all(|s| looks_numeric(s))
        })
        .collect();
    let line = |r: &[String]| -> String {
        let mut s = String::new();
        for (c, w) in widths.iter().enumerate() {
            let t = r.get(c).map(String::as_str).unwrap_or("");
            let pad = " ".repeat(w.saturating_sub(t.width()));
            if c > 0 {
                s.push_str("  ");
            }
            if numeric.get(c).copied().unwrap_or(false) {
                s.push_str(&pad);
                s.push_str(t);
            } else {
                s.push_str(t);
                s.push_str(&pad);
            }
        }
        s.trim_end().to_owned()
    };
    let mut out = vec![line(&head)];
    let rule: Vec<String> = widths.iter().map(|w| "-".repeat((*w).max(1))).collect();
    out.push(rule.join("  "));
    out.extend(body.iter().map(|r| line(r)));
    out.join("\n")
}

/// A table too wide for one line per row: each row becomes a group of
/// "header: value" lines.
fn record_table(head: &[String], body: &[Vec<String>]) -> String {
    let label_w = head.iter().map(|h| h.width()).max().unwrap_or(0);
    body.iter()
        .map(|r| {
            r.iter()
                .enumerate()
                .filter(|(_, v)| !v.is_empty())
                .map(|(c, v)| {
                    let h = head.get(c).map(String::as_str).unwrap_or("");
                    let pad = " ".repeat(label_w.saturating_sub(h.width()));
                    format!("{h}:{pad} {v}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|g| !g.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn looks_numeric(s: &str) -> bool {
    let t = s
        .trim()
        .trim_start_matches(['-', '+', '('])
        .trim_end_matches([')', '%']);
    let t = t.trim_start_matches(['$', '€', '£', '¥']);
    !t.is_empty()
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' '))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::doc::model::Picture;

    fn t(s: &str) -> Inline {
        Inline::Text(s.to_owned())
    }

    fn doc(blocks: Vec<Block>) -> Document {
        Document {
            title: "t".into(),
            blocks,
        }
    }

    #[test]
    fn headings_lists_and_quotes() {
        let d = doc(vec![
            Block::Heading(1, vec![t("Zoë's report")]),
            Block::Paragraph(vec![t("Hello "), Inline::Strong(vec![t("world")]), t(".")]),
            Block::Heading(2, vec![t("Steps")]),
            Block::List {
                ordered: true,
                start: 3,
                items: vec![
                    vec![Block::Paragraph(vec![t("one")])],
                    vec![
                        Block::Paragraph(vec![t("two")]),
                        Block::List {
                            ordered: false,
                            start: 1,
                            items: vec![vec![Block::Paragraph(vec![t("inner")])]],
                        },
                    ],
                ],
            },
            Block::Heading(3, vec![t("Small")]),
            Block::Quote(vec![Block::Paragraph(vec![t("a\u{2014}b")])]),
            Block::CodeBlock("fn x() {}\n".into()),
            Block::Rule,
            Block::PageBreak,
            Block::Image(Picture::alt_only("A cat")),
            Block::Image(Picture::alt_only("")),
        ]);
        assert_eq!(
            write(&d),
            "Zoë's report\n============\n\nHello world.\n\nSteps\n-----\n\n\
             3. one\n4. two\n   • inner\n\nSmall\n\n> a\u{2014}b\n\n    fn x() {}\n\n\
             * * *\n\n[Picture: A cat]\n\n[Picture]\n"
        );
    }

    #[test]
    fn links_keep_their_address_once() {
        let link = |w: &str, u: &str| Inline::Link {
            text: vec![t(w)],
            url: u.into(),
        };
        let d = doc(vec![Block::Paragraph(vec![
            link("Docs", "https://example.com/docs"),
            t(" "),
            link("example.com", "https://www.example.com/"),
            t(" "),
            link("Mail me", "mailto:a@b.org"),
            t(" "),
            link("Top", "#top"),
            t(" "),
            link("Bad", "javascript:alert(1)"),
        ])]);
        assert_eq!(
            write(&d),
            "Docs (https://example.com/docs) example.com Mail me (a@b.org) Top Bad\n"
        );
    }

    #[test]
    fn footnotes_go_to_the_end() {
        let d = doc(vec![Block::Paragraph(vec![
            t("Fact"),
            Inline::Note(vec![Block::Paragraph(vec![t("Source, p. 4")])]),
            t("."),
        ])]);
        assert_eq!(write(&d), "Fact[1].\n\nNotes\n-----\n\n[1] Source, p. 4\n");
    }

    #[test]
    fn tables_line_up_and_numbers_align_right() {
        let d = doc(vec![Block::Table {
            header: vec![vec![t("Name")], vec![t("Amount")]],
            rows: vec![
                vec![vec![t("Zoë")], vec![t("12.5")]],
                vec![vec![t("東京")], vec![t("3")]],
            ],
            align: Vec::new(),
            spans: Vec::new(),
        }]);
        assert_eq!(
            write(&d),
            "Name  Amount\n----  ------\nZoë     12.5\n東京       3\n"
        );
    }

    #[test]
    fn wide_tables_become_records() {
        let long = "x".repeat(110);
        let d = doc(vec![Block::Table {
            header: vec![vec![t("Key")], vec![t("Description")]],
            rows: vec![
                vec![vec![t("a")], vec![t(&long)]],
                vec![vec![t("b")], vec![]],
            ],
            align: Vec::new(),
            spans: Vec::new(),
        }]);
        let s = write(&d);
        assert!(
            s.contains(&format!(
                "Key:         a\nDescription: {long}\n\nKey:         b"
            )),
            "{s}"
        );
    }
}
