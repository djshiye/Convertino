//! Values for formula cells that were saved without one.
//!
//! Spreadsheets written by scripts often store formulas with no cached
//! result. Rather than leave those cells blank, simple formulas are worked
//! out here: numbers, cells and ranges on the same sheet, `+ - * / ^`,
//! unary minus, parentheses, `%`, and SUM, AVERAGE, MIN, MAX, COUNT,
//! PRODUCT, ROUND, ABS. Anything else is shown as the formula itself
//! (`=VLOOKUP(…)`), so nothing silently disappears.

use std::collections::HashMap;

/// Most formula cells evaluated per sheet, and deepest chain of references.
const MAX_FORMULAS: usize = 200_000;
const MAX_DEPTH: usize = 64;
/// Most cells one range may cover.
const MAX_RANGE: usize = 1_000_000;

/// A cell position: zero-based row and column.
pub type Pos = (u32, u32);

/// What a sheet's cells hold, for evaluation.
pub struct Sheet<'a> {
    /// Numeric values of the cells that have one.
    pub numbers: &'a HashMap<Pos, f64>,
    /// Formulas (without `=`) of cells with no saved value.
    pub formulas: &'a HashMap<Pos, String>,
}

/// Evaluates every formula; returns the value of each cell it could work
/// out. Cells left out should show their formula.
pub fn evaluate_all(sheet: &Sheet<'_>) -> HashMap<Pos, f64> {
    let mut ev = Eval {
        sheet,
        done: HashMap::new(),
        busy: Vec::new(),
    };
    for (n, pos) in sheet.formulas.keys().enumerate() {
        if n >= MAX_FORMULAS {
            break;
        }
        let _ = ev.cell(*pos);
    }
    ev.done
        .into_iter()
        .filter_map(|(p, v)| v.map(|v| (p, general(v))))
        .collect()
}

/// Rounds to 15 significant digits, as spreadsheets show results, so
/// `C2*D2` gives 349.65 rather than 349.65000000000003.
pub fn general(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    format!("{v:.14e}").parse().unwrap_or(v)
}

struct Eval<'s, 'a> {
    sheet: &'s Sheet<'a>,
    /// Results so far; `None` for formulas that could not be worked out.
    done: HashMap<Pos, Option<f64>>,
    /// Cells being worked out, to stop on cycles.
    busy: Vec<Pos>,
}

impl Eval<'_, '_> {
    fn cell(&mut self, pos: Pos) -> Option<f64> {
        if let Some(v) = self.sheet.numbers.get(&pos) {
            return Some(*v);
        }
        let Some(f) = self.sheet.formulas.get(&pos) else {
            // An empty cell counts as 0, as in every spreadsheet.
            return Some(0.0);
        };
        if let Some(v) = self.done.get(&pos) {
            return *v;
        }
        if self.busy.contains(&pos) || self.busy.len() >= MAX_DEPTH {
            return None;
        }
        self.busy.push(pos);
        let toks = lex(f);
        let v = toks.and_then(|t| {
            let mut p = Parser {
                toks: &t,
                at: 0,
                ev: self,
            };
            let v = p.expr()?;
            (p.at == t.len()).then_some(v)
        });
        self.busy.pop();
        let v = v.filter(|v| v.is_finite());
        self.done.insert(pos, v);
        v
    }

    /// The numbers in a range; empty and text cells are skipped.
    fn range(&mut self, a: Pos, b: Pos) -> Option<Vec<f64>> {
        let (r0, r1) = (a.0.min(b.0), a.0.max(b.0));
        let (c0, c1) = (a.1.min(b.1), a.1.max(b.1));
        let n = (r1 - r0 + 1) as usize * (c1 - c0 + 1) as usize;
        if n > MAX_RANGE {
            return None;
        }
        let mut out = Vec::new();
        for r in r0..=r1 {
            for c in c0..=c1 {
                let p = (r, c);
                if self.sheet.numbers.contains_key(&p) || self.sheet.formulas.contains_key(&p) {
                    out.push(self.cell(p)?);
                }
            }
        }
        Some(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Cell(Pos),
    Name(String),
    Op(char),
}

fn lex(s: &str) -> Option<Vec<Tok>> {
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while let Some(&c) = b.get(i) {
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == '.') {
                i += 1;
            }
            if b.get(i).is_some_and(|c| *c == 'e' || *c == 'E') {
                i += 1;
                if b.get(i).is_some_and(|c| *c == '+' || *c == '-') {
                    i += 1;
                }
                while b.get(i).is_some_and(char::is_ascii_digit) {
                    i += 1;
                }
            }
            let t: String = b.get(start..i)?.iter().collect();
            out.push(Tok::Num(t.parse().ok()?));
        } else if c.is_ascii_alphabetic() || c == '$' {
            let start = i;
            while b
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '$' || *c == '.')
            {
                i += 1;
            }
            let t: String = b.get(start..i)?.iter().collect();
            match cell_ref(&t) {
                Some(p) => out.push(Tok::Cell(p)),
                None => out.push(Tok::Name(t.to_ascii_uppercase())),
            }
        } else if "+-*/^(),:%".contains(c) {
            out.push(Tok::Op(c));
            i += 1;
        } else {
            // Strings, sheet references, comparisons: not worked out here.
            return None;
        }
    }
    Some(out)
}

/// `B12` or `$B$12` → (11, 1).
fn cell_ref(t: &str) -> Option<Pos> {
    let t: String = t.chars().filter(|c| *c != '$').collect();
    let split = t.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = t.split_at(split);
    if letters.is_empty() || letters.len() > 3 || !letters.chars().all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let mut col: u32 = 0;
    for c in letters.chars() {
        col = col * 26 + (c.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    let row: u32 = digits.parse().ok()?;
    (row >= 1 && col >= 1).then(|| (row - 1, col - 1))
}

struct Parser<'t, 'e, 's, 'a> {
    toks: &'t [Tok],
    at: usize,
    ev: &'e mut Eval<'s, 'a>,
}

impl Parser<'_, '_, '_, '_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn eat(&mut self, op: char) -> bool {
        if self.peek() == Some(&Tok::Op(op)) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        loop {
            if self.eat('*') {
                v *= self.power()?;
            } else if self.eat('/') {
                let d = self.power()?;
                if d == 0.0 {
                    return None;
                }
                v /= d;
            } else {
                return Some(v);
            }
        }
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.eat('^') {
            return Some(base.powf(self.power()?));
        }
        Some(base)
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return Some(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        let mut v = self.atom()?;
        while self.eat('%') {
            v /= 100.0;
        }
        Some(v)
    }

    fn atom(&mut self) -> Option<f64> {
        match self.peek()?.clone() {
            Tok::Num(n) => {
                self.at += 1;
                Some(n)
            }
            Tok::Cell(p) => {
                self.at += 1;
                self.ev.cell(p)
            }
            Tok::Op('(') => {
                self.at += 1;
                let v = self.expr()?;
                self.eat(')').then_some(v)
            }
            Tok::Name(name) => {
                self.at += 1;
                if !self.eat('(') {
                    return None;
                }
                let args = self.args()?;
                call(&name, &args)
            }
            Tok::Op(_) => None,
        }
    }

    /// Function arguments up to `)`: ranges give all their numbers.
    fn args(&mut self) -> Option<Vec<f64>> {
        let mut out = Vec::new();
        if self.eat(')') {
            return Some(out);
        }
        loop {
            if let (Some(Tok::Cell(a)), Some(Tok::Op(':')), Some(Tok::Cell(b))) = (
                self.toks.get(self.at),
                self.toks.get(self.at + 1),
                self.toks.get(self.at + 2),
            ) {
                let (a, b) = (*a, *b);
                self.at += 3;
                out.extend(self.ev.range(a, b)?);
            } else {
                out.push(self.expr()?);
            }
            if self.eat(')') {
                return Some(out);
            }
            if !self.eat(',') {
                return None;
            }
        }
    }
}

fn call(name: &str, a: &[f64]) -> Option<f64> {
    let sum = || a.iter().sum::<f64>();
    match name {
        "SUM" => Some(sum()),
        "AVERAGE" => (!a.is_empty()).then(|| sum() / a.len() as f64),
        "MIN" => Some(a.iter().copied().fold(f64::INFINITY, f64::min)).filter(|v| v.is_finite()),
        "MAX" => {
            Some(a.iter().copied().fold(f64::NEG_INFINITY, f64::max)).filter(|v| v.is_finite())
        }
        "COUNT" => Some(a.len() as f64),
        "PRODUCT" => Some(a.iter().product()),
        "ABS" => match a {
            [x] => Some(x.abs()),
            _ => None,
        },
        "ROUND" => match a {
            [x, d] if (-15.0..=15.0).contains(d) => {
                let m = 10f64.powi(*d as i32);
                Some((x * m).round() / m)
            }
            [x] => Some(x.round()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cells: &[(&str, f64)], formulas: &[(&str, &str)]) -> HashMap<Pos, f64> {
        let numbers = cells
            .iter()
            .filter_map(|(r, v)| Some((cell_ref(r)?, *v)))
            .collect();
        let formulas = formulas
            .iter()
            .filter_map(|(r, f)| Some((cell_ref(r)?, (*f).to_owned())))
            .collect();
        evaluate_all(&Sheet {
            numbers: &numbers,
            formulas: &formulas,
        })
    }

    fn at(m: &HashMap<Pos, f64>, r: &str) -> Option<f64> {
        m.get(&cell_ref(r)?).copied()
    }

    #[test]
    fn simple_formulas_are_worked_out() {
        let m = run(
            &[("C2", 3.0), ("D2", 9.99), ("C3", 2.0)],
            &[
                ("E2", "C2*D2"),
                ("E3", "SUM(C2:C3) + $C$2^2"),
                ("E4", "ROUND(E2, 1)"),
                ("E5", "-(C2+C3)*50%"),
                ("E6", "AVERAGE(C2:C3)"),
            ],
        );
        assert!((at(&m, "E2").unwrap_or(0.0) - 29.97).abs() < 1e-9);
        assert_eq!(at(&m, "E3"), Some(14.0));
        assert_eq!(at(&m, "E4"), Some(30.0));
        assert_eq!(at(&m, "E5"), Some(-2.5));
        assert_eq!(at(&m, "E6"), Some(2.5));
    }

    #[test]
    fn unknown_and_broken_formulas_are_left_out() {
        let m = run(
            &[("A1", 1.0)],
            &[
                ("B1", "VLOOKUP(A1, C1:D9, 2)"),
                ("B2", "A1/0"),
                ("B3", "B4+1"),
                ("B4", "B3+1"),
                ("B5", "\"text\""),
                ("B6", "Sheet2!A1"),
                ("B7", "(A1"),
                ("B8", "SUM(A1:XFD1048576)"),
            ],
        );
        for r in ["B1", "B2", "B3", "B4", "B5", "B6", "B7", "B8"] {
            assert_eq!(at(&m, r), None, "{r}");
        }
    }

    #[test]
    fn results_have_no_float_noise() {
        let m = run(
            &[("A1", 35.0), ("B1", 9.99), ("A2", 0.1)],
            &[("C1", "A1*B1"), ("C2", "A2+0.2")],
        );
        assert_eq!(at(&m, "C1"), Some(349.65));
        assert_eq!(at(&m, "C2"), Some(0.3));
        assert_eq!(general(1e-300), 1e-300);
    }

    #[test]
    fn references_are_read() {
        assert_eq!(cell_ref("A1"), Some((0, 0)));
        assert_eq!(cell_ref("$AB$10"), Some((9, 27)));
        assert_eq!(cell_ref("A0"), None);
        assert_eq!(cell_ref("ABCD1"), None);
        assert_eq!(cell_ref("SUM"), None);
    }
}
