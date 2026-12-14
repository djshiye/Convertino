//! The document model as GitHub-flavoured Markdown.

use super::model::{Align, Block, Document, Inline, Picture, safe_url};
use super::picture::Media;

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

fn inlines<'a>(items: &'a [Inline], cx: &mut Cx<'a>) -> String {
    let mut s = String::new();
    for i in items {
        match i {
            Inline::Text(t) => s.push_str(&escape(t)),
            Inline::Strong(c) => wrap(&mut s, "**", &inlines(c, cx)),
            Inline::Emph(c) => wrap(&mut s, "*", &inlines(c, cx)),
            Inline::Strike(c) => wrap(&mut s, "~~", &inlines(c, cx)),
            Inline::Code(t) => s.push_str(&code_span(t)),
            Inline::Link { text, url } => match safe_url(url) {
                Some(u) => {
                    let u = u
                        .replace('(', "%28")
                        .replace(')', "%29")
                        .replace('<', "%3C");
                    s.push_str(&format!("[{}]({u})", inlines(text, cx)));
                }
                None => s.push_str(&inlines(text, cx)),
            },
            Inline::LineBreak => s.push_str("  \n"),
            Inline::Note(b) => {
                cx.notes.push(b);
                s.push_str(&format!("[^{}]", cx.notes.len()));
            }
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

fn cell<'a>(c: &'a [Inline], cx: &mut Cx<'a>) -> String {
    inlines(c, cx).replace("  \n", "<br>").replace('\n', " ")
}

/// Writing state: where pictures go, and the footnotes met so far (each
/// is written once, at the end).
#[derive(Default)]
struct Cx<'a> {
    /// Name of the Markdown file's stem; `None` when no folder is written.
    stem: Option<String>,
    media: Media,
    notes: Vec<&'a [Block]>,
}

fn blocks<'a>(bs: &'a [Block], out: &mut Vec<String>, cx: &mut Cx<'a>) {
    for b in bs.iter().filter(|b| !matches!(b, Block::PageBreak)) {
        out.push(block(b, cx));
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

fn block<'a>(b: &'a Block, cx: &mut Cx<'a>) -> String {
    match b {
        Block::Heading(l, i) => format!(
            "{} {}",
            "#".repeat(usize::from(*l).clamp(1, 6)),
            inlines(i, cx).replace("  \n", " ").replace('\n', " ")
        ),
        Block::Paragraph(i) => escape_line_start(inlines(i, cx)),
        Block::List {
            ordered,
            start,
            items,
        } => {
            let mut parts = Vec::new();
            for (n, item) in items.iter().enumerate() {
                let mut body = String::new();
                for (i, b) in item.iter().enumerate() {
                    if i > 0 {
                        // A nested list sits right under its item's text; one
                        // numbered from past 1 cannot interrupt a paragraph.
                        body.push_str(
                            if matches!(b, Block::List { ordered: false, .. })
                                || matches!(b, Block::List { start: 1, .. })
                            {
                                "\n"
                            } else {
                                "\n\n"
                            },
                        );
                    }
                    body.push_str(&block(b, cx));
                }
                // A checkbox glyph at the start of the text is a task item.
                let body = match (item.first(), body.split_once(' ')) {
                    (Some(Block::Paragraph(_)), Some(("\u{2610}", rest))) => format!("[ ] {rest}"),
                    (Some(Block::Paragraph(_)), Some(("\u{2611}", rest))) => format!("[x] {rest}"),
                    _ => body,
                };
                let marker = if *ordered {
                    let at = u32::try_from(n).unwrap_or(u32::MAX);
                    format!("{}. ", start.saturating_add(at))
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
            blocks(c, &mut inner, cx);
            prefix_lines(&inner.join("\n\n"), "> ", "> ")
        }
        Block::Table {
            header,
            rows,
            align,
            ..
        } => {
            let width = super::model::table_width(header, rows).max(1);
            let mut line = |r: Vec<&'a [Inline]>| {
                let mut cells: Vec<String> = r.into_iter().map(|c| cell(c, cx)).collect();
                cells.resize(width, String::new());
                format!("| {} |", cells.join(" | "))
            };
            // A header row is bold already; bold around a whole header
            // cell (DOCX and ODT mark it so) would only add asterisks.
            let mut out = vec![line(header.iter().map(|c| unbold(c)).collect())];
            let rule: Vec<&str> = (0..width)
                .map(|c| match align.get(c) {
                    Some(Align::Left) => " :--- ",
                    Some(Align::Center) => " :---: ",
                    Some(Align::Right) => " ---: ",
                    _ => " --- ",
                })
                .collect();
            out.push(format!("|{}|", rule.join("|")));
            out.extend(
                rows.iter()
                    .map(|r| line(r.iter().map(Vec::as_slice).collect())),
            );
            out.join("\n")
        }
        Block::Rule => "---".to_owned(),
        // Markdown has no page breaks; nothing is written.
        Block::PageBreak => String::new(),
        Block::Image(p) => image(p, cx),
    }
}

/// The cell without a bold that wraps all of it.
fn unbold(c: &[Inline]) -> &[Inline] {
    match c {
        [Inline::Strong(inner)] => inner,
        _ => c,
    }
}

/// Folder name for a document's pictures, next to its `.md` file.
pub fn media_dir(stem: &str) -> String {
    format!("{stem} media")
}

/// File name of picture `n`.
pub fn media_file(n: usize, p: &Picture) -> String {
    let ext = p.data.as_ref().map_or("png", |(k, _)| k.extension());
    format!("image{n:02}.{ext}")
}

fn image(p: &Picture, cx: &mut Cx<'_>) -> String {
    let alt = p.alt.replace(['\n', '\r'], " ");
    if let (Some(stem), Some((kind, data))) = (&cx.stem, &p.data) {
        let n = cx.media.add(*kind, data);
        let path = format!("{}/{}", media_dir(stem), media_file(n, p));
        return format!("![{}](<{path}>)", escape(&alt));
    }
    format!("*{}*", escape(&alt))
}

/// A picture file written beside the Markdown text.
pub struct MediaFile {
    /// File name inside the media folder.
    pub name: String,
    pub data: std::sync::Arc<Vec<u8>>,
}

/// Writes the document as Markdown. Pictures keep only their description.
pub fn write(doc: &Document) -> String {
    write_with_media(doc, None).0
}

/// Writes the document as Markdown. With a `stem`, pictures with bytes are
/// linked as `<stem> media/imageNN.ext` and returned to be written there.
pub fn write_with_media(doc: &Document, stem: Option<&str>) -> (String, Vec<MediaFile>) {
    let mut cx = Cx {
        stem: stem.map(str::to_owned),
        ..Cx::default()
    };
    let mut parts = Vec::new();
    blocks(&doc.blocks, &mut parts, &mut cx);
    // Note text may itself hold notes; those are left out.
    let notes = std::mem::take(&mut cx.notes);
    for (n, note) in notes.iter().enumerate() {
        let mut inner = Vec::new();
        let mut ncx = Cx {
            stem: cx.stem.clone(),
            media: std::mem::take(&mut cx.media),
            notes: Vec::new(),
        };
        blocks(note, &mut inner, &mut ncx);
        cx.media = ncx.media;
        parts.push(prefix_lines(
            &inner.join("\n\n"),
            &format!("[^{}]: ", n + 1),
            "    ",
        ));
    }
    let mut s = parts.join("\n\n");
    s.push('\n');
    let files = cx
        .media
        .files()
        .map(|(n, kind, _)| MediaFile {
            name: format!("image{n:02}.{}", kind.extension()),
            data: cx.media.data(n),
        })
        .collect();
    (s, files)
}
