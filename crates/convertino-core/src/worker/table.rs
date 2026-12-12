//! Tables: CSV, Excel and OpenDocument sheets, JSON, Markdown and HTML.

use std::path::Path;

use calamine::{Data, Reader};

use super::{Job, WResult, ensure_output, move_file, safe_name, scratch};
use crate::format::Format;
use crate::plan::prefers_office;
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
        name: title.to_owned(),
        rows,
    }])
}

fn read_workbook(path: &Path) -> WResult<Vec<Sheet>> {
    let mut wb = calamine::open_workbook_auto(path).map_err(|_| WorkerError::Damaged)?;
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
        let rows = range
            .rows()
            .map(|r| r.iter().map(cell_from).collect())
            .collect();
        sheets.push(Sheet { name, rows });
    }
    Ok(sheets)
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
        Data::Error(_) => Cell::Text("#ERROR".into()),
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

/// Table conversions. LibreOffice is used where it is installed and better
/// (see [`crate::plan::prefers_office`]); otherwise, and when it fails, Rust
/// does the work, including PDF output through the document model.
pub fn convert(job: &Job) -> WResult {
    if prefers_office(job.from, job.to)
        && let Some(Ok(())) = office_first(job)
    {
        return Ok(());
    }
    convert_rust(job)
}

/// The Rust path alone, which also runs when LibreOffice is missing.
pub(crate) fn convert_rust(job: &Job) -> WResult {
    let sheets = read(job.from, &job.input, &job.title)?;
    match job.to {
        Format::Csv => write_csv_result(job, &sheets),
        Format::Xlsx => write_xlsx(&typed(sheets, job.from), &job.result_file()),
        Format::Ods => {
            let bytes = super::ods::write(&typed(sheets, job.from))?;
            std::fs::write(job.result_file(), bytes).map_err(|_| WorkerError::Failed)?;
            ensure_output(&job.result_file())
        }
        Format::Pdf => {
            let rows = sheets
                .into_iter()
                .next()
                .map(|s| {
                    s.rows
                        .iter()
                        .take(MAX_PDF_ROWS)
                        .map(|r| r.iter().map(Cell::as_text).collect())
                        .collect()
                })
                .unwrap_or_default();
            let doc = super::doc::table_document(&job.title, rows);
            super::document::write_document(&doc, Format::Pdf, &job.result_file())
        }
        _ => Err(WorkerError::Unsupported),
    }
}

/// Tries LibreOffice. CSV goes through XLSX first so numbers keep their
/// type and the text encoding is handled here. `None` when LibreOffice
/// isn't there.
fn office_first(job: &Job) -> Option<WResult> {
    crate::tools::find_in(crate::tools::Tool::LibreOffice, crate::tools::TOOL_DIRS)?;
    let run = || -> WResult {
        let dir = scratch("table")?;
        let (input, from) = if job.from == Format::Csv {
            let sheets = typed(read(job.from, &job.input, &job.title)?, job.from);
            let xlsx = dir.path().join("table.xlsx");
            write_xlsx(&sheets, &xlsx)?;
            (xlsx, Format::Xlsx)
        } else {
            (job.input.clone(), job.from)
        };
        let produced = super::document::office_convert(&input, from, job.to)?;
        move_file(&produced, &job.result_file())
    };
    Some(run())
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
            let title = safe_name(&job.title);
            for s in many {
                let base = format!("{title} – {}", safe_name(&s.name));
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
fn excel_sheet_name(name: &str, used: &mut Vec<String>) -> String {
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

fn write_xlsx(sheets: &[Sheet], out: &Path) -> WResult {
    use rust_xlsxwriter::{Format as XFormat, Workbook};
    let fail = |_| WorkerError::Failed;
    let mut wb = Workbook::new();
    let bold = XFormat::new().set_bold();
    let mut names = Vec::new();
    for s in sheets {
        let ws = wb.add_worksheet();
        ws.set_name(excel_sheet_name(&s.name, &mut names))
            .map_err(fail)?;
        let header = looks_like_header(&s.rows);
        for (r, row) in s.rows.iter().enumerate() {
            let r = u32::try_from(r).map_err(|_| WorkerError::TooLarge)?;
            for (c, cell) in row.iter().enumerate() {
                let c = u16::try_from(c).map_err(|_| WorkerError::TooLarge)?;
                let res = match cell {
                    Cell::Empty => continue,
                    Cell::Text(t) | Cell::Date(t) if header && r == 0 => {
                        ws.write_string_with_format(r, c, t, &bold).map(|_| ())
                    }
                    Cell::Text(t) | Cell::Date(t) => ws.write_string(r, c, t).map(|_| ()),
                    Cell::Number(n) => ws.write_number(r, c, *n).map(|_| ()),
                    Cell::Bool(b) => ws.write_boolean(r, c, *b).map(|_| ()),
                };
                res.map_err(|_| WorkerError::TooLarge)?;
            }
        }
        if header {
            ws.set_freeze_panes(1, 0).map_err(fail)?;
        }
        ws.autofit();
    }
    if sheets.is_empty() {
        wb.add_worksheet();
    }
    wb.save(out).map_err(fail)?;
    ensure_output(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
