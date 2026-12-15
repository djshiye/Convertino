//! Tables: CSV, Excel and OpenDocument sheets, JSON, Markdown and HTML.

use std::path::Path;

use calamine::{Data, Reader};

use super::{Job, WResult, ensure_output, safe_name};
use crate::format::Format;
use crate::protocol::WorkerError;

/// Most cells read from one file, to stop decompression bombs.
const MAX_CELLS: usize = 20_000_000;

/// One cell value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cell {
    Empty,
    Text(String),
    Number(f64),
    Bool(bool),
    /// A date or time, already formatted as ISO 8601.
    Date(String),
}

impl Cell {
    pub(crate) fn as_text(&self) -> String {
        match self {
            Cell::Empty => String::new(),
            Cell::Text(s) | Cell::Date(s) => s.clone(),
            Cell::Number(n) => format_number(*n),
            Cell::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        }
    }
}

/// One sheet of rows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
    /// Merged cells (row 0 is the first of `rows`).
    pub spans: Vec<super::doc::Span>,
}

/// Formats a number without a needless ".0", using the shortest exact form.
pub(crate) fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Decodes text as UTF-8 (with or without BOM) or UTF-16 with a BOM, and
/// otherwise as Windows-1252, the usual encoding of older spreadsheet exports.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = enc.decode_without_bom_handling(bytes.get(bom..).unwrap_or_default());
        return text.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => encoding_rs::WINDOWS_1252
            .decode_without_bom_handling(bytes)
            .0
            .into_owned(),
    }
}

const DELIMITERS: [u8; 4] = *b",;\t|";

/// Counts `d` outside double-quoted fields.
fn count_unquoted(line: &str, d: u8) -> usize {
    let mut quoted = false;
    line.bytes()
        .filter(|&b| {
            if b == b'"' {
                quoted = !quoted;
            }
            !quoted && b == d
        })
        .count()
}

/// Picks the delimiter that splits the first lines most consistently.
fn sniff_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(20)
        .collect();
    let mut best = (b',', 0usize);
    for d in DELIMITERS {
        let counts: Vec<usize> = lines.iter().map(|l| count_unquoted(l, d)).collect();
        let Some(&first) = counts.first() else {
            continue;
        };
        if first > 0 && counts.iter().all(|c| *c == first) && first > best.1 {
            best = (d, first);
        }
    }
    if best.1 > 0 {
        return best.0;
    }
    // Ragged files: fall back to whichever appears most on the first line.
    let first = lines.first().copied().unwrap_or("");
    DELIMITERS
        .into_iter()
        .map(|d| (count_unquoted(first, d), d))
        .filter(|(n, _)| *n > 0)
        .max_by_key(|(n, _)| *n)
        .map_or(b',', |(_, d)| d)
}

fn read_csv(path: &Path, title: &str) -> WResult<Vec<Sheet>> {
    let bytes = std::fs::read(path).map_err(|_| WorkerError::Failed)?;
    let text = decode_text(&bytes);
    let delim = sniff_delimiter(&text);
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delim)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    let mut cells = 0usize;
    for rec in rdr.records() {
        let rec = rec.map_err(|_| WorkerError::Damaged)?;
        cells += rec.len();
        if cells > MAX_CELLS {
            return Err(WorkerError::TooLarge);
        }
        rows.push(
            rec.iter()
                .map(|s| {
                    if s.is_empty() {
                        Cell::Empty
                    } else {
                        Cell::Text(s.to_owned())
                    }
                })
                .collect(),
        );
    }
    Ok(vec![Sheet {
        spans: Vec::new(),
        name: title.to_owned(),
        rows,
    }])
}

fn read_workbook(path: &Path) -> WResult<Vec<Sheet>> {
    let mut wb = calamine::open_workbook_auto(path).map_err(|_| WorkerError::Damaged)?;
    let ods = if matches!(wb, calamine::Sheets::Ods(_)) {
        super::merges::ods_regions(path)
    } else {
        Default::default()
    };
    let mut sheets = Vec::new();
    let mut cells = 0usize;
    for name in wb.sheet_names() {
        let range = wb
            .worksheet_range(&name)
            .map_err(|_| WorkerError::Damaged)?;
        let (h, w) = range.get_size();
        cells = cells.saturating_add(h.saturating_mul(w));
        if cells > MAX_CELLS {
            return Err(WorkerError::TooLarge);
        }
        let formulas = wb.worksheet_formula(&name).ok();
        let rows = with_formula_values(&range, formulas.as_ref());
        let spans = super::merges::sheet_spans(&mut wb, &name, &range, &ods);
        sheets.push(Sheet { name, rows, spans });
    }
    Ok(sheets)
}

/// The sheet's rows, with formula cells that were saved without a value
/// filled in: worked out where simple (see `formula`), else shown as the
/// formula itself, so no cell silently goes blank.
fn with_formula_values(
    range: &calamine::Range<Data>,
    formulas: Option<&calamine::Range<String>>,
) -> Vec<Vec<Cell>> {
    use std::collections::HashMap;
    let origin = range.start().unwrap_or((0, 0));
    let mut rows: Vec<Vec<Cell>> = range
        .rows()
        .map(|r| r.iter().map(cell_from).collect())
        .collect();
    let Some(f) = formulas else { return rows };
    let Some(f_start) = f.start() else {
        return rows;
    };
    let mut numbers = HashMap::new();
    let mut logical = std::collections::HashSet::new();
    for (r, c, d) in range.used_cells() {
        if matches!(d, Data::Bool(_)) {
            logical.insert((origin.0 + r as u32, origin.1 + c as u32));
        }
        let v = match d {
            Data::Float(x) => Some(*x),
            Data::Int(i) => Some(*i as f64),
            Data::DateTime(dt) => Some(dt.as_f64()),
            Data::Bool(b) => Some(f64::from(u8::from(*b))),
            _ => None,
        };
        if let Some(v) = v {
            numbers.insert((origin.0 + r as u32, origin.1 + c as u32), v);
        }
    }
    let mut missing = HashMap::new();
    for (r, c, text) in f.used_cells() {
        let pos = (f_start.0 + r as u32, f_start.1 + c as u32);
        let has_value = range.get_value(pos).is_some_and(|d| match d {
            Data::Empty => false,
            Data::String(t) => !t.is_empty(),
            _ => true,
        });
        let text = text.trim().trim_start_matches('=');
        if !has_value && !text.is_empty() {
            missing.insert(pos, text.to_owned());
        }
    }
    if missing.is_empty() {
        return rows;
    }
    let values = super::formula::evaluate_all(&super::formula::Sheet {
        numbers: &numbers,
        formulas: &missing,
        logical: &logical,
    });
    for (pos, text) in &missing {
        // Formula cells before the value range's start are not shown.
        let (Some(r), Some(c)) = (pos.0.checked_sub(origin.0), pos.1.checked_sub(origin.1)) else {
            continue;
        };
        let (r, c) = (r as usize, c as usize);
        if rows.len() <= r {
            rows.resize_with(r + 1, Vec::new);
        }
        let Some(row) = rows.get_mut(r) else { continue };
        if row.len() <= c {
            row.resize(c + 1, Cell::Empty);
        }
        if let Some(cell) = row.get_mut(c) {
            *cell = match values.get(pos) {
                Some(v) => Cell::Number(*v),
                None => Cell::Text(format!("={text}")),
            };
        }
    }
    rows
}

fn cell_from(d: &Data) -> Cell {
    match d {
        Data::Empty => Cell::Empty,
        Data::String(s) => Cell::Text(s.clone()),
        Data::Float(f) => Cell::Number(*f),
        Data::Int(i) => Cell::Number(*i as f64),
        Data::Bool(b) => Cell::Bool(*b),
        Data::DateTime(dt) => match dt.as_datetime() {
            Some(t) if t.time() == chrono_midnight() => Cell::Date(t.date().to_string()),
            Some(t) => Cell::Date(format!("{}T{}", t.date(), t.time())),
            None => Cell::Number(dt.as_f64()),
        },
        Data::DateTimeIso(s) | Data::DurationIso(s) => Cell::Date(s.clone()),
        // The error itself, "#N/A" or "#DIV/0!", as every spreadsheet shows it.
        Data::Error(e) => Cell::Text(e.to_string()),
    }
}

fn chrono_midnight() -> chrono::NaiveTime {
    chrono::NaiveTime::MIN
}

/// Reads any supported table source into sheets.
pub(crate) fn read(from: Format, path: &Path, title: &str) -> WResult<Vec<Sheet>> {
    match from {
        Format::Csv => read_csv(path, title),
        Format::Xlsx | Format::Xls | Format::Ods => read_workbook(path),
        _ => Err(WorkerError::Unsupported),
    }
}

/// Text from CSV that should become a number in a spreadsheet: plain
/// decimal numbers only. Leading zeros ("007"), long digit strings (phone or
/// card numbers) and "+1" stay text so nothing is silently changed.
fn csv_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() || t.len() > 17 || t != s {
        return None;
    }
    let digits = t.strip_prefix('-').unwrap_or(t);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let ok = !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
        && !(int.len() > 1 && int.starts_with('0'))
        && !(digits.contains('.') && frac.is_empty())
        && int.len() + frac.len() <= 15;
    if ok { t.parse().ok() } else { None }
}

/// CSV cells are all text; give numbers their real type for typed outputs.
fn typed(sheets: Vec<Sheet>, from: Format) -> Vec<Sheet> {
    if from != Format::Csv {
        return sheets;
    }
    sheets
        .into_iter()
        .map(|s| Sheet {
            name: s.name,
            spans: s.spans,
            rows: s
                .rows
                .into_iter()
                .map(|r| {
                    r.into_iter()
                        .map(|c| match &c {
                            Cell::Text(t) => csv_number(t).map_or(c, Cell::Number),
                            _ => c,
                        })
                        .collect()
                })
                .collect(),
        })
        .collect()
}

/// Most rows of a sheet laid out in a PDF.
const MAX_PDF_ROWS: usize = 5000;

/// Table conversions, including PDF output through the document model.
pub fn convert(job: &Job) -> WResult {
    let sheets = read(job.from, &job.input, &job.title)?;
    match job.to {
        Format::Csv => write_csv_result(job, &sheets),
        Format::Xlsx => super::xlsx_out::write_xlsx(&typed(sheets, job.from), &job.result_file()),
        Format::Ods => {
            let bytes = super::ods::write(&typed(sheets, job.from))?;
            std::fs::write(job.result_file(), bytes).map_err(|_| WorkerError::Failed)?;
            ensure_output(&job.result_file())
        }
        Format::Pdf => {
            let doc = sheets_document(&job.title, sheets);
            super::document::write_document(&doc, Format::Pdf, &job.result_file())
        }
        _ => Err(WorkerError::Unsupported),
    }
}

/// Every sheet with rows, each under a heading with its name (one sheet
/// alone gets no heading), with at most `MAX_PDF_ROWS` rows in all.
fn sheets_document(title: &str, sheets: Vec<Sheet>) -> super::doc::Document {
    let used: Vec<Sheet> = sheets.into_iter().filter(|s| !s.rows.is_empty()).collect();
    let headed = used.len() > 1;
    let mut budget = MAX_PDF_ROWS;
    let mut blocks = Vec::new();
    for s in used {
        if budget == 0 {
            break;
        }
        let rows: Vec<Vec<String>> = s
            .rows
            .iter()
            .take(budget)
            .map(|r| r.iter().map(Cell::as_text).collect())
            .collect();
        budget = budget.saturating_sub(rows.len());
        if headed {
            blocks.push(super::doc::Block::Heading(
                2,
                vec![super::doc::Inline::Text(s.name.clone())],
            ));
        }
        let spans = s.spans.clone();
        blocks.extend(super::doc::table_document_spans(title, rows, spans).blocks);
    }
    super::doc::Document {
        title: title.to_owned(),
        blocks,
    }
}

fn csv_bytes(sheet: &Sheet) -> WResult<Vec<u8>> {
    let mut w = csv::WriterBuilder::new()
        .flexible(true)
        .from_writer(Vec::new());
    for row in &sheet.rows {
        w.write_record(row.iter().map(Cell::as_text))
            .map_err(|_| WorkerError::Failed)?;
    }
    w.into_inner().map_err(|_| WorkerError::Failed)
}

/// One sheet gives one CSV file; several give a folder with one file each.
fn write_csv_result(job: &Job, sheets: &[Sheet]) -> WResult {
    let used: Vec<&Sheet> = sheets.iter().filter(|s| !s.rows.is_empty()).collect();
    match used.as_slice() {
        [] => {
            // An empty workbook still converts to an empty table, with a newline
            // so the file is not mistaken for a failed write.
            std::fs::write(job.result_file(), b"\n").map_err(|_| WorkerError::Failed)
        }
        [one] => {
            std::fs::write(job.result_file(), csv_bytes(one)?).map_err(|_| WorkerError::Failed)?;
            ensure_output(&job.result_file())
        }
        many => {
            let dir = job.result_dir();
            std::fs::create_dir(&dir).map_err(|_| WorkerError::Failed)?;
            let mut seen = std::collections::HashSet::new();
            // Room for " – ", " 99" and ".csv" within the 255 bytes a name
            // may hold: sheet names kept whole where they can be, and the
            // title cut once, so every file starts the same way.
            let sheets: Vec<String> = many
                .iter()
                .map(|s| crate::naming::shorten(&safe_name(&s.name), 120))
                .collect();
            let longest = sheets.iter().map(String::len).max().unwrap_or(0);
            let title = crate::naming::shorten(&safe_name(&job.title), 240 - longest);
            for (s, sheet) in many.iter().zip(&sheets) {
                let base = format!("{title} – {sheet}");
                let mut name = base.clone();
                let mut n = 1;
                while !seen.insert(name.to_lowercase()) {
                    n += 1;
                    name = format!("{base} {n}");
                }
                std::fs::write(dir.join(format!("{name}.csv")), csv_bytes(s)?)
                    .map_err(|_| WorkerError::Failed)?;
            }
            Ok(())
        }
    }
}

/// Excel sheet names: at most 31 characters, none of `[]:*?/\`, unique.
pub(super) fn excel_sheet_name(name: &str, used: &mut Vec<String>) -> String {
    let clean: String = name
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches('\'').trim();
    let base: String = if clean.is_empty() {
        "Sheet".into()
    } else {
        clean.chars().take(31).collect()
    };
    let mut candidate = base.clone();
    let mut n = 1;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&candidate)) {
        n += 1;
        let suffix = format!(" {n}");
        candidate = base.chars().take(31 - suffix.len()).collect::<String>() + &suffix;
    }
    used.push(candidate.clone());
    candidate
}

pub(crate) fn looks_like_header(rows: &[Vec<Cell>]) -> bool {
    rows.len() > 1
        && rows
            .first()
            .is_some_and(|r| !r.is_empty() && r.iter().all(|c| matches!(c, Cell::Text(_))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_cells_keep_their_error() {
        use calamine::CellErrorType;
        for (e, text) in [
            (CellErrorType::NA, "#N/A"),
            (CellErrorType::Div0, "#DIV/0!"),
            (CellErrorType::Ref, "#REF!"),
        ] {
            assert_eq!(cell_from(&Data::Error(e)), Cell::Text(text.into()));
        }
    }

    fn sheet(name: &str, rows: &[&[&str]]) -> Sheet {
        Sheet {
            name: name.into(),
            spans: Vec::new(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| Cell::Text((*c).into())).collect())
                .collect(),
        }
    }

    #[test]
    fn every_sheet_is_a_section_in_the_pdf_document() {
        use crate::worker::doc::Block;
        let d = sheets_document(
            "Book",
            vec![
                sheet("Sales 2026", &[&["Region", "Total"], &["EMEA", "4"]]),
                sheet("Empty", &[]),
                sheet("Notes", &[&["Second sheet"]]),
            ],
        );
        let kinds: Vec<&str> = d
            .blocks
            .iter()
            .map(|b| match b {
                Block::Heading(..) => "h",
                Block::Table { .. } => "t",
                _ => "?",
            })
            .collect();
        assert_eq!(kinds, ["h", "t", "h", "t"]);
        let text = crate::worker::doc::blocks_text_for_tests(&d.blocks);
        assert!(
            text.contains("Sales 2026") && text.contains("Second sheet"),
            "{text}"
        );
        // One sheet alone has no heading.
        let one = sheets_document("Book", vec![sheet("Only", &[&["a"]])]);
        assert_eq!(one.blocks.len(), 1);
    }

    #[test]
    fn numbers_are_only_plain_numbers() {
        assert_eq!(csv_number("42"), Some(42.0));
        assert_eq!(csv_number("-3.5"), Some(-3.5));
        assert_eq!(csv_number("0.25"), Some(0.25));
        for s in [
            "007",
            "+1",
            "1e5",
            "12.",
            " 4",
            "1,000",
            "4111111111111111",
            "abc",
            "",
        ] {
            assert_eq!(csv_number(s), None, "{s}");
        }
    }

    #[test]
    fn number_formatting() {
        assert_eq!(format_number(3.0), "3");
        assert_eq!(format_number(-0.5), "-0.5");
        assert_eq!(format_number(1e20), "100000000000000000000");
    }

    #[test]
    fn delimiters_are_sniffed() {
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3\n"), b';');
        assert_eq!(sniff_delimiter("a\tb\n1\t2\n"), b'\t');
        assert_eq!(sniff_delimiter("a,b\n\"x,y\",2\n"), b',');
        assert_eq!(sniff_delimiter("single column\nvalue\n"), b',');
    }

    #[test]
    fn encodings_are_decoded() {
        assert_eq!(decode_text("\u{feff}café".as_bytes()), "café");
        assert_eq!(decode_text(b"caf\xe9"), "café");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
    }

    #[test]
    fn excel_names_are_valid_and_unique() {
        let mut used = Vec::new();
        assert_eq!(excel_sheet_name("a/b", &mut used), "a_b");
        assert_eq!(excel_sheet_name("A/B", &mut used), "A_B 2");
        assert_eq!(excel_sheet_name("", &mut used), "Sheet");
        let long = "x".repeat(40);
        assert_eq!(excel_sheet_name(&long, &mut used).len(), 31);
    }
}
