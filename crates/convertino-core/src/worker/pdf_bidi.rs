//! Reading order for right-to-left text taken from a PDF.
//!
//! A PDF places glyphs where they are seen, so a line read left to right
//! is in visual order. Turning it back into the order it was typed is the
//! Unicode bidi algorithm run backwards. The direction of the line is the
//! direction of its strong letters at both ends, or of most of its letters
//! when the ends disagree. In a right-to-left line everything is turned
//! around, and then each left-to-right stretch (Latin words, numbers) is
//! turned back. In a left-to-right line only the right-to-left stretches
//! are turned around, with any numbers inside them kept as they are.

/// Right-to-left letters: Hebrew, Arabic, Syriac, Thaana, N'Ko and their
/// presentation forms.
pub(super) fn rtl(c: char) -> bool {
    matches!(c,
        '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

/// Combining marks (Arabic vowel signs and the like).
pub(super) fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{065F}' | '\u{0670}')
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A right-to-left letter.
    R,
    /// A left-to-right letter.
    L,
    /// A number.
    D,
    /// Spaces, punctuation, marks.
    N,
}

/// The kind of one drawn unit: a glyph's text (a ligature may hold several
/// letters) or an added space.
fn kind(u: &str) -> Kind {
    if let Some(c) = u.chars().find(|c| c.is_alphabetic() && !is_mark(*c)) {
        if rtl(c) { Kind::R } else { Kind::L }
    } else if u.chars().any(char::is_numeric) {
        Kind::D
    } else {
        Kind::N
    }
}

/// Stretches of `order` whose units all pass `member`, joined across
/// neutral units, as (first, last) positions in `order`.
fn runs(kinds: &[Kind], order: &[usize], member: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut last = 0;
    for (p, &i) in order.iter().enumerate() {
        if member(i) {
            start.get_or_insert(p);
            last = p;
        } else if kinds.get(i) != Some(&Kind::N)
            && let Some(s) = start.take()
        {
            out.push((s, last));
        }
    }
    if let Some(s) = start {
        out.push((s, last));
    }
    out
}

fn reverse(order: &mut [usize], (s, e): (usize, usize)) {
    if let Some(r) = order.get_mut(s..=e) {
        r.reverse();
    }
}

/// Numbers inside a stretch that was just turned around read left to
/// right again. Separate numbers stay apart.
fn restore_numbers(kinds: &[Kind], order: &mut [usize], (s, e): (usize, usize), units: &[String]) {
    let Some(span) = order.get(s..=e) else { return };
    let span = span.to_vec();
    let number = |i: usize| {
        kinds.get(i) == Some(&Kind::D)
            || (kinds.get(i) == Some(&Kind::N)
                && units.get(i).is_some_and(|u| !u.trim().is_empty()))
    };
    for (a, b) in runs(kinds, &span, |i| kinds.get(i) == Some(&Kind::D)) {
        // Only separators like "," and "." join digits into one number.
        let mut from = a;
        for p in a..=b {
            let i = span.get(p).copied().unwrap_or(0);
            if !number(i) {
                reverse(order, (s + from, s + p - 1));
                from = p + 1;
            }
        }
        reverse(order, (s + from, s + b));
    }
}

/// `units` (one per drawn glyph or added space, in visual order) as text in
/// reading order.
pub(super) fn logical(units: &[String]) -> String {
    let kinds: Vec<Kind> = units.iter().map(|u| kind(u)).collect();
    if !kinds.contains(&Kind::R) {
        return units.concat();
    }
    let strong = |k: &&Kind| matches!(k, Kind::R | Kind::L);
    let letters = |r: bool| {
        units
            .iter()
            .flat_map(|u| u.chars())
            .filter(|c| c.is_alphabetic() && rtl(*c) == r)
            .count()
    };
    // A sentence's closing mark sits at the end it was typed toward.
    let stop = |c: Option<char>| c.is_some_and(|c| ".!?؟。".contains(c));
    let joined: String = units.concat();
    let (left, right) = (
        joined.trim().chars().next(),
        joined.trim().chars().next_back(),
    );
    let rtl_line = match (kinds.iter().find(strong), kinds.iter().rev().find(strong)) {
        _ if stop(right) && !stop(left) => false,
        _ if stop(left) && !stop(right) => true,
        (Some(Kind::R), Some(Kind::R)) => true,
        (Some(Kind::L), Some(Kind::L)) => false,
        _ => letters(true) > letters(false),
    };
    let k = |i: usize| kinds.get(i).copied().unwrap_or(Kind::N);
    let mut order: Vec<usize> = (0..units.len()).collect();
    if rtl_line {
        order.reverse();
        let snapshot = order.clone();
        for (s, e) in runs(&kinds, &snapshot, |i| matches!(k(i), Kind::L | Kind::D)) {
            let words = snapshot
                .get(s..=e)
                .is_some_and(|r| r.iter().any(|&i| k(i) == Kind::L));
            if words {
                reverse(&mut order, (s, e));
            } else {
                // Numbers only: each one reads left to right on its own.
                restore_numbers(&kinds, &mut order, (s, e), units);
            }
        }
    } else {
        // A number belongs to the right-to-left stretch unless a
        // left-to-right letter comes just before it.
        let mut attached = vec![false; units.len()];
        let mut prev = Kind::N;
        for (i, &kd) in kinds.iter().enumerate() {
            match kd {
                Kind::R | Kind::L => prev = kd,
                Kind::D => {
                    if let Some(a) = attached.get_mut(i) {
                        *a = prev != Kind::L;
                    }
                }
                Kind::N => {}
            }
        }
        let snapshot = order.clone();
        let member = |i: usize| k(i) == Kind::R || attached.get(i).copied().unwrap_or(false);
        for (s, e) in runs(&kinds, &snapshot, member) {
            let has_rtl = snapshot
                .get(s..=e)
                .is_some_and(|r| r.iter().any(|&i| k(i) == Kind::R));
            if has_rtl {
                reverse(&mut order, (s, e));
                restore_numbers(&kinds, &mut order, (s, e), units);
            }
        }
    }
    order
        .iter()
        .filter_map(|&i| units.get(i).map(String::as_str))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::logical;

    /// `s` as drawn: one unit per character, in visual order.
    fn drawn(s: &str) -> Vec<String> {
        s.chars().map(String::from).collect()
    }

    /// The visual order of `s`, by the Unicode bidi algorithm.
    fn visual(s: &str) -> String {
        visual_in(s, None)
    }

    fn visual_in(s: &str, base: Option<unicode_bidi::Level>) -> String {
        let info = unicode_bidi::BidiInfo::new(s, base);
        info.paragraphs
            .iter()
            .map(|p| info.reorder_line(p, p.range.clone()).into_owned())
            .collect()
    }

    fn round_trip(s: &str) {
        let v = visual(s);
        assert_eq!(logical(&drawn(&v)), s, "visual was {v:?}");
    }

    #[test]
    fn mixed_lines_come_back_in_reading_order() {
        for s in [
            "هذا نص عربي فيه رقم 2026 وكلمة Linux في الوسط.",
            "שלום עולם, זה טקסט בעברית עם המספר 42.",
            "Mixed: the word עברית sits in English.",
            "Unicode: 日本語, عربي (RTL), emoji.",
            "abc عالم سلام def",
            "السعر 1,204.50 دولار",
            "ספרים 12 34 בחנות",
            "plain text",
        ] {
            round_trip(s);
        }
    }

    #[test]
    fn right_to_left_sentences_in_left_to_right_paragraphs() {
        // A word processor that sets an Arabic sentence in a left-to-right
        // paragraph puts its full stop at the right-hand end.
        let s = "هذا نص عربي فيه رقم 2026 وكلمة Linux في الوسط.";
        let v = visual_in(s, Some(unicode_bidi::Level::ltr()));
        assert_eq!(logical(&drawn(&v)), s, "visual was {v:?}");
    }

    #[test]
    fn ligatures_keep_their_letters() {
        let lig = vec![
            "Unicode: ".to_owned(),
            "عربي".to_owned(),
            " (RTL)".to_owned(),
        ];
        assert_eq!(logical(&lig), "Unicode: عربي (RTL)");
        let pieces = vec!["ي".to_owned(), "رب".to_owned(), "ع".to_owned()];
        assert_eq!(logical(&pieces), "عربي");
    }
}
