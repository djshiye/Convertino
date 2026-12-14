//! Plain text to the document model: blank lines separate paragraphs.

use super::builder::{Builder, Kind};
use super::model::Document;

/// Reads plain text. Lines inside a paragraph stay separate lines.
pub fn read(text: &str, title: &str) -> Document {
    let mut b = Builder::new();
    let mut open = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            if open {
                b.end();
                open = false;
            }
            continue;
        }
        if open {
            b.line_break();
        } else {
            b.begin(Kind::Paragraph);
            open = true;
        }
        b.text(
            &line
                .chars()
                .filter(|c| !c.is_control() || *c == '\t')
                .collect::<String>(),
        );
    }
    if open {
        b.end();
    }
    b.finish(title)
}
