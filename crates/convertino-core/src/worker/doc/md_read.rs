//! Markdown (CommonMark with GitHub tables) to the document model.

use std::collections::HashMap;

use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::builder::{Builder, Kind};
use super::model::{Align, Block, Document};

fn level(l: HeadingLevel) -> u8 {
    match l {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Reads Markdown text. Raw HTML is dropped (only `<br>` is kept).
pub fn read(text: &str, title: &str) -> Document {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    // Footnote definitions may come after their references: set them aside
    // first, then read the rest.
    let mut main = Vec::new();
    let mut defs: Vec<(String, Vec<Event>)> = Vec::new();
    let mut depth = 0usize;
    for ev in Parser::new_ext(text, opts) {
        match &ev {
            Event::Start(Tag::FootnoteDefinition(l)) => {
                if depth == 0 {
                    defs.push((l.to_string(), Vec::new()));
                }
                depth += 1;
                continue;
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        match defs.last_mut() {
            Some((_, evs)) if depth > 0 => evs.push(ev),
            _ => main.push(ev),
        }
    }
    let none = HashMap::new();
    let notes: HashMap<String, Vec<Block>> = defs
        .into_iter()
        .map(|(l, evs)| (l, convert(evs, &none, "").blocks))
        .collect();
    convert(main, &notes, title)
}

fn align(a: Alignment) -> Align {
    match a {
        Alignment::None => Align::Default,
        Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
    }
}

fn convert(events: Vec<Event>, notes: &HashMap<String, Vec<Block>>, title: &str) -> Document {
    let mut b = Builder::new();
    // Picture descriptions arrive as text between the image's start and end.
    let mut alt: Option<String> = None;
    for ev in events {
        if let Some(a) = alt.as_mut() {
            match ev {
                Event::Text(t) | Event::Code(t) => a.push_str(&t),
                Event::SoftBreak | Event::HardBreak => a.push(' '),
                Event::End(TagEnd::Image) => {
                    let a = alt.take().unwrap_or_default();
                    b.image(&a);
                }
                _ => {}
            }
            continue;
        }
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => b.begin(Kind::Paragraph),
                Tag::Heading { level: l, .. } => b.begin(Kind::Heading(level(l))),
                Tag::BlockQuote(_) => b.begin(Kind::Quote),
                Tag::CodeBlock(_) => {
                    b.begin(Kind::CodeBlock);
                }
                Tag::List(start) => {
                    b.begin(Kind::List(start.map(|n| u32::try_from(n).unwrap_or(1))));
                }
                Tag::Item => b.begin(Kind::Item),
                Tag::Table(a) => {
                    b.begin(Kind::Table);
                    let mut a: Vec<Align> = a.into_iter().map(align).collect();
                    while a.last() == Some(&Align::Default) {
                        a.pop();
                    }
                    b.table_align(a);
                }
                Tag::TableHead | Tag::TableRow => b.begin(Kind::Row),
                Tag::TableCell => b.begin(Kind::Cell),
                Tag::Emphasis => b.begin(Kind::Emph),
                Tag::Strong => b.begin(Kind::Strong),
                Tag::Strikethrough => b.begin(Kind::Strike),
                Tag::Link { dest_url, .. } => b.begin(Kind::Link(dest_url.to_string())),
                Tag::Image { .. } => alt = Some(String::new()),
                // The rest have no model of their own: the text inside is
                // kept.
                _ => {}
            },
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::CodeBlock
                | TagEnd::List(_)
                | TagEnd::Item
                | TagEnd::Table
                | TagEnd::TableHead
                | TagEnd::TableRow
                | TagEnd::TableCell
                | TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link,
            ) => b.end(),
            Event::Text(t) => b.text(&t),
            Event::Code(t) => b.code(&t),
            Event::SoftBreak => b.text(" "),
            Event::HardBreak => b.line_break(),
            Event::FootnoteReference(l) => match notes.get(&*l) {
                Some(blocks) => b.note(blocks.clone()),
                None => b.text(&format!("[^{l}]")),
            },
            Event::Rule => b.rule(),
            Event::TaskListMarker(done) => b.text(if done { "\u{2611} " } else { "\u{2610} " }),
            Event::Html(h) | Event::InlineHtml(h)
                if h.trim().to_ascii_lowercase().starts_with("<br") =>
            {
                b.line_break();
            }
            _ => {}
        }
    }
    b.finish(title)
}
