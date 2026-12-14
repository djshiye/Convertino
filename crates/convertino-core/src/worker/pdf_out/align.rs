//! Column alignment in tables: what the document says, or numbers on the
//! right when most of a column looks like a number.

use crate::worker::doc::{Align, Inlines, inline_text};

/// Share of non-empty body cells that must look numeric for a column
/// without a stated alignment to be set right-aligned.
const NUMERIC_SHARE: f32 = 0.8;

const CURRENCY: &[char] = &['\u{20ac}', '$', '\u{a3}', '\u{a5}'];

/// Whether `s` reads as a number: optional sign, currency symbol or percent
/// sign, digits with `,` `.` or space separators.
pub fn numeric_like(s: &str) -> bool {
    let mut t = s.trim();
    t = t.trim_start_matches(['+', '-', '\u{2212}']).trim_start();
    t = t.trim_start_matches(CURRENCY).trim_start();
    t = t.trim_start_matches(['+', '-', '\u{2212}']);
    t = t.trim_end_matches(['%', '\u{2030}']).trim_end();
    t = t.trim_end_matches(CURRENCY).trim_end();
    let sep = |c: char| {
        matches!(
            c,
            ',' | '.' | ' ' | '\u{a0}' | '\u{202f}' | '\u{2009}' | '\''
        )
    };
    t.chars().any(|c| c.is_ascii_digit())
        && t.chars().all(|c| c.is_ascii_digit() || sep(c))
        && t.chars().next().is_some_and(|c| c.is_ascii_digit())
        && t.chars().last().is_some_and(|c| c.is_ascii_digit())
}

/// The alignment of each of `cols` columns.
pub fn column_aligns(align: &[Align], rows: &[Vec<Inlines>], cols: usize) -> Vec<Align> {
    (0..cols)
        .map(|c| match align.get(c).copied().unwrap_or_default() {
            Align::Default => {
                let (mut numeric, mut total) = (0usize, 0usize);
                for text in rows
                    .iter()
                    .filter_map(|r| r.get(c))
                    .map(|cell| inline_text(cell))
                {
                    if text.trim().is_empty() {
                        continue;
                    }
                    total += 1;
                    numeric += usize::from(numeric_like(&text));
                }
                if total > 0 && numeric as f32 >= NUMERIC_SHARE * total as f32 {
                    Align::Right
                } else {
                    Align::Left
                }
            }
            a => a,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_look_numeric() {
        for s in [
            "42",
            "-3.5",
            "\u{2212}1 234,56",
            "1,234,567",
            "12%",
            "$ 9.99",
            "9.99\u{20ac}",
            "+7",
            "\u{a3}1,000",
        ] {
            assert!(numeric_like(s), "{s}");
        }
        for s in ["", "abc", "1a", "-", "1-2", "12/05", "N/A", ".5.", "v1.2"] {
            assert!(!numeric_like(s), "{s}");
        }
    }

    #[test]
    fn stated_alignment_wins_and_numbers_go_right() {
        let c = |t: &str| vec![crate::worker::doc::Inline::Text(t.to_owned())];
        let rows = vec![vec![c("a"), c("1"), c("2")], vec![c("b"), c("22"), c("x")]];
        let a = column_aligns(&[Align::Center], &rows, 3);
        assert_eq!(a, [Align::Center, Align::Right, Align::Left]);
    }
}
