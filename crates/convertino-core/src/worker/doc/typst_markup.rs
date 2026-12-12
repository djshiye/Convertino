//! The document model as Typst markup.
//!
//! Security: user text never appears as markup. Every piece of text, every
//! URL and every code sample is written as a Typst string literal with all
//! special characters escaped, so nothing a document says can be run as
//! Typst code (`#import`, `#read`, ...). The generated markup holds only
//! function calls, string literals and brackets.

use super::model::{Block, Document, Inline, Inlines, safe_url, table_width};

/// A Typst string literal holding `s` exactly.
pub fn lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn inlines(items: &[Inline], out: &mut String) {
    for i in items {
        match i {
            Inline::Text(t) => {
                if !t.is_empty() {
                    out.push('#');
                    out.push_str(&lit(t));
                }
            }
            Inline::Strong(c) => wrap("strong", c, out),
            Inline::Emph(c) => wrap("emph", c, out),
            Inline::Code(t) => {
                if !t.is_empty() {
                    out.push_str(&format!("#raw({})", lit(t)));
                }
            }
            Inline::LineBreak => out.push_str("#linebreak()"),
            Inline::Link { text, url } => match safe_url(url).filter(|u| !u.starts_with('#')) {
                Some(u) => {
                    out.push_str(&format!("#link({})[", lit(u)));
                    inlines(text, out);
                    out.push(']');
                }
                None => inlines(text, out),
            },
        }
    }
}

fn wrap(func: &str, c: &Inlines, out: &mut String) {
    out.push_str(&format!("#{func}["));
    inlines(c, out);
    out.push(']');
}

fn content(bs: &[Block]) -> String {
    let mut s = String::from("[");
    blocks(bs, &mut s);
    s.push(']');
    s
}

fn blocks(bs: &[Block], out: &mut String) {
    for b in bs {
        match b {
            Block::Heading(l, i) => {
                out.push_str(&format!("#heading(level: {})[", (*l).clamp(1, 6)));
                inlines(i, out);
                out.push(']');
            }
            Block::Paragraph(i) => inlines(i, out),
            Block::List { ordered, items } => {
                out.push_str(if *ordered { "#enum(" } else { "#list(" });
                out.push_str("tight: false");
                for item in items {
                    out.push_str(", ");
                    out.push_str(&content(item));
                }
                out.push(')');
            }
            Block::CodeBlock(t) => out.push_str(&format!("#raw({}, block: true)", lit(t))),
            Block::Quote(c) => {
                out.push_str("#block(inset: (left: 12pt), stroke: (left: 2pt + luma(180)))");
                out.push_str(&content(c));
            }
            Block::Table { header, rows } => table(header, rows, out),
            Block::Rule => out.push_str("#line(length: 100%, stroke: 0.5pt + luma(160))"),
            Block::Image(alt) => out.push_str(&format!("#emph[#{}]", lit(alt))),
        }
        out.push_str("\n\n");
    }
}

fn table(header: &[Inlines], rows: &[Vec<Inlines>], out: &mut String) {
    let width = table_width(header, rows).max(1);
    let wide = width > 6;
    if wide {
        out.push_str("#block[#set text(size: 8.5pt)\n");
    }
    let cell = |c: Option<&Inlines>, bold: bool| {
        let mut s = String::from("[");
        if bold {
            s.push_str("#strong[");
        }
        if let Some(c) = c {
            inlines(c, &mut s);
        }
        if bold {
            s.push(']');
        }
        s.push(']');
        s
    };
    let head: Vec<String> = (0..width).map(|c| cell(header.get(c), true)).collect();
    out.push_str(&format!(
        "#table(columns: {width}, inset: 5pt, stroke: 0.5pt + luma(150), table.header({})",
        head.join(", ")
    ));
    for r in rows {
        let cells: Vec<String> = (0..width).map(|c| cell(r.get(c), false)).collect();
        out.push_str(",\n");
        out.push_str(&cells.join(", "));
    }
    out.push(')');
    if wide {
        out.push(']');
    }
}

/// Whether the page should be landscape: any table with many columns.
pub fn wants_landscape(doc: &Document) -> bool {
    doc.blocks.iter().any(|b| match b {
        Block::Table { header, rows } => table_width(header, rows) > 6,
        _ => false,
    })
}

/// The Typst source for `doc`, using these font families.
pub fn markup(doc: &Document, text_fonts: &[String], mono_fonts: &[String]) -> String {
    let fam = |f: &[String]| {
        let list: Vec<String> = f.iter().map(|s| lit(s)).collect();
        format!("({},)", list.join(", "))
    };
    let flip = if wants_landscape(doc) {
        "true"
    } else {
        "false"
    };
    let mut s = String::new();
    s.push_str(&format!(
        "#set document(title: {})\n#set page(paper: \"a4\", flipped: {flip}, margin: (x: 2.2cm, y: 2.2cm), numbering: \"1\")\n",
        lit(&doc.title)
    ));
    s.push_str(&format!(
        "#set text(font: {}, size: 11pt, fallback: true)\n#set par(leading: 0.7em, spacing: 1.1em)\n",
        fam(text_fonts)
    ));
    s.push_str("#show heading: set block(above: 1.4em, below: 0.8em)\n");
    for (n, size) in [(1, 20), (2, 16), (3, 14), (4, 12), (5, 11), (6, 11)] {
        s.push_str(&format!(
            "#show heading.where(level: {n}): set text(size: {size}pt)\n"
        ));
    }
    s.push_str("#show link: set text(fill: rgb(\"#1c5fb5\"))\n");
    s.push_str(&format!(
        "#show raw: set text(font: {}, size: 9.5pt)\n",
        fam(mono_fonts)
    ));
    s.push_str("#show raw.where(block: true): block.with(fill: luma(243), inset: 8pt, radius: 3pt, width: 100%)\n");
    s.push_str("#show raw.where(block: false): box.with(fill: luma(243), inset: (x: 3pt), outset: (y: 3pt), radius: 2pt)\n\n");
    blocks(&doc.blocks, &mut s);
    s.push_str("#[]\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_text_stays_inside_string_literals() {
        let evil = "#import \"x\" \\ #read(\"/etc/passwd\") \"; #panic() \n\u{0}";
        let lit = lit(evil);
        assert!(lit.starts_with('"') && lit.ends_with('"'));
        // Every quote and backslash inside is escaped.
        let inner = lit.get(1..lit.len() - 1).unwrap_or_default();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            assert_ne!(c, '"', "unescaped quote in {lit}");
            if c == '\\' {
                assert!(chars.next().is_some());
            }
        }
        assert!(!lit.contains('\n') && !lit.contains('\u{0}'));
    }
}
