//! Markdown (CommonMark with GitHub tables) to the document model.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::builder::{Builder, Kind};
use super::model::Document;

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
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::new();
    // Picture descriptions arrive as text between the image's start and end.
    let mut alt: Option<String> = None;
    for ev in Parser::new_ext(text, opts) {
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
                Tag::List(start) => b.begin(Kind::List(start.is_some())),
                Tag::Item => b.begin(Kind::Item),
                Tag::Table(_) => b.begin(Kind::Table),
                Tag::TableHead | Tag::TableRow => b.begin(Kind::Row),
                Tag::TableCell => b.begin(Kind::Cell),
                Tag::Emphasis => b.begin(Kind::Emph),
                Tag::Strong => b.begin(Kind::Strong),
                Tag::Link { dest_url, .. } => b.begin(Kind::Link(dest_url.to_string())),
                Tag::Image { .. } => alt = Some(String::new()),
                // Strikethrough and the rest have no model of their own: the
                // text inside is kept.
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
                | TagEnd::Link,
            ) => b.end(),
            Event::Text(t) => b.text(&t),
            Event::Code(t) => b.code(&t),
            Event::SoftBreak => b.text(" "),
            Event::HardBreak => b.line_break(),
            Event::Rule => b.rule(),
            Event::TaskListMarker(done) => b.text(if done { "[x] " } else { "[ ] " }),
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
