//! The document model as GitHub-flavoured Markdown.

use super::model::{Block, Document, Inline, Inlines, safe_url};

/// Escapes text so Markdown shows it as written.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~' | '&' | '$'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escapes characters that only matter at the start of a line.
fn escape_line_start(s: String) -> String {
    let t = s.trim_start();
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let numbered = digits > 0 && matches!(t.chars().nth(digits), Some('.' | ')'));
    if t.starts_with(['#', '+', '-', '=']) || numbered {
        let lead = s.len() - t.len();
        let (a, b) = s.split_at(lead);
        if numbered {
            let (n, rest) = b.split_at(digits);
            return format!("{a}{n}\\{rest}");
        }
        return format!("{a}\\{b}");
    }
    s
}

fn code_span(t: &str) -> String {
    let longest = t.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if t.starts_with('`') || t.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{}{pad}{fence}", t.replace('\n', " "))
}

fn inlines(items: &[Inline]) -> String {
    let mut s = String::new();
    for i in items {
        match i {
            Inline::Text(t) => s.push_str(&escape(t)),
            Inline::Strong(c) => wrap(&mut s, "**", &inlines(c)),
            Inline::Emph(c) => wrap(&mut s, "*", &inlines(c)),
            Inline::Code(t) => s.push_str(&code_span(t)),
            Inline::Link { text, url } => match safe_url(url) {
                Some(u) => {
                    let u = u
                        .replace('(', "%28")
                        .replace(')', "%29")
                        .replace('<', "%3C");
                    s.push_str(&format!("[{}]({u})", inlines(text)));
                }
                None => s.push_str(&inlines(text)),
            },
            Inline::LineBreak => s.push_str("  \n"),
            Inline::Note(_) => {}
        }
    }
    s
}

/// Surrounds `inner` with `mark`, keeping edge spaces outside it.
fn wrap(out: &mut String, mark: &str, inner: &str) {
    let core = inner.trim();
    if core.is_empty() {
        out.push_str(inner);
        return;
    }
    let lead = &inner[..inner.len() - inner.trim_start().len()];
    let trail = &inner[inner.trim_end().len()..];
    out.push_str(&format!("{lead}{mark}{core}{mark}{trail}"));
}

fn cell(c: &Inlines) -> String {
    inlines(c).replace("  \n", "<br>").replace('\n', " ")
}

fn blocks(bs: &[Block], out: &mut Vec<String>) {
    for b in bs {
        out.push(block(b));
    }
}

fn prefix_lines(text: &str, first: &str, rest: &str) -> String {
    text.lines()
        .enumerate()
        .map(|(i, l)| {
            let p = if i == 0 { first } else { rest };
            if l.is_empty() {
                p.trim_end().to_owned()
            } else {
                format!("{p}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn block(b: &Block) -> String {
    match b {
        Block::Heading(l, i) => format!(
            "{} {}",
            "#".repeat(usize::from(*l).clamp(1, 6)),
            inlines(i).replace("  \n", " ").replace('\n', " ")
        ),
        Block::Paragraph(i) => escape_line_start(inlines(i)),
        Block::List { ordered, items } => {
            let mut parts = Vec::new();
            for (n, item) in items.iter().enumerate() {
                let mut body = String::new();
                for (i, b) in item.iter().enumerate() {
                    if i > 0 {
                        // A nested list sits right under its item's text.
                        body.push_str(if matches!(b, Block::List { .. }) {
                            "\n"
                        } else {
                            "\n\n"
                        });
                    }
                    body.push_str(&block(b));
                }
                let marker = if *ordered {
                    format!("{}. ", n + 1)
                } else {
                    "- ".to_owned()
                };
                let pad = " ".repeat(marker.len());
                parts.push(prefix_lines(&body, &marker, &pad));
            }
            parts.join("\n")
        }
        Block::CodeBlock(t) => {
            let longest = t
                .lines()
                .map(|l| l.chars().take_while(|c| *c == '`').count())
                .max()
                .unwrap_or(0);
            let fence = "`".repeat(longest.max(2) + 1);
            format!("{fence}\n{t}\n{fence}")
        }
        Block::Quote(c) => {
            let mut inner = Vec::new();
            blocks(c, &mut inner);
            prefix_lines(&inner.join("\n\n"), "> ", "> ")
        }
        Block::Table { header, rows, .. } => {
            let width = super::model::table_width(header, rows).max(1);
            let line = |r: &[Inlines]| {
                let mut cells: Vec<String> = r.iter().map(cell).collect();
                cells.resize(width, String::new());
                format!("| {} |", cells.join(" | "))
            };
            let mut out = vec![
                line(header),
                format!("|{}|", vec![" --- "; width].join("|")),
            ];
            out.extend(rows.iter().map(|r| line(r)));
            out.join("\n")
        }
        Block::Rule => "---".to_owned(),
        Block::Image(p) => format!("*{}*", escape(&p.alt)),
    }
}

/// Writes the document as Markdown.
pub fn write(doc: &Document) -> String {
    let mut parts = Vec::new();
    blocks(&doc.blocks, &mut parts);
    let mut s = parts.join("\n\n");
    s.push('\n');
    s
}
