//! Merged cells of spreadsheets: XLSX regions through calamine, ODS spans
//! read from the sheet XML (calamine has no API for them).

use std::collections::HashMap;
use std::path::Path;

use super::doc::{Span, parse_xml, xml_part};

/// Merged regions in sheet coordinates: (row, column, columns, rows).
pub(crate) type Region = (u32, u32, u32, u32);

/// Turns regions into spans of a sheet whose first row and column sit at
/// `origin` and that is `nrows` by `ncols`; clipped to that size.
pub(crate) fn spans_in(
    regions: &[Region],
    origin: (u32, u32),
    nrows: usize,
    ncols: usize,
) -> Vec<Span> {
    let mut out = Vec::new();
    for &(r, c, cols, rows) in regions {
        // The part of a region above or left of the data is dropped.
        let (r0, c0) = (r.max(origin.0), c.max(origin.1));
        let lost_r = r0 - r;
        let lost_c = c0 - c;
        let (row, col) = ((r0 - origin.0) as usize, (c0 - origin.1) as usize);
        if row >= nrows || col >= ncols {
            continue;
        }
        let rows = (rows.saturating_sub(lost_r) as usize).min(nrows - row);
        let cols = (cols.saturating_sub(lost_c) as usize).min(ncols - col);
        if rows > 1 || cols > 1 {
            out.push(Span {
                row,
                col,
                cols: u16::try_from(cols).unwrap_or(u16::MAX),
                rows: u16::try_from(rows).unwrap_or(u16::MAX),
            });
        }
    }
    out
}

/// Region of a calamine dimension (inclusive corners).
pub(crate) fn region(d: &calamine::Dimensions) -> Region {
    (
        d.start.0,
        d.start.1,
        d.end.1.saturating_sub(d.start.1).saturating_add(1),
        d.end.0.saturating_sub(d.start.0).saturating_add(1),
    )
}

/// The merged cells of one sheet of an opened workbook (`ods` holds the
/// regions read from an ODS file, by sheet name).
pub(crate) fn sheet_spans(
    wb: &mut calamine::Sheets<std::io::BufReader<std::fs::File>>,
    name: &str,
    range: &calamine::Range<calamine::Data>,
    ods: &HashMap<String, Vec<Region>>,
) -> Vec<Span> {
    let regions: Vec<Region> = match wb {
        calamine::Sheets::Xlsx(x) => x
            .merge_cells_by_sheet_name(name)
            .map(|v| v.iter().map(region).collect())
            .unwrap_or_default(),
        _ => ods.get(name).cloned().unwrap_or_default(),
    };
    let (h, w) = range.get_size();
    spans_in(&regions, range.start().unwrap_or((0, 0)), h, w)
}

/// Merged regions of every sheet of an ODS file, by sheet name.
pub(crate) fn ods_regions(path: &Path) -> HashMap<String, Vec<Region>> {
    let mut out = HashMap::new();
    let Ok(file) = std::fs::File::open(path) else {
        return out;
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return out;
    };
    let Ok(Some(xml)) = xml_part(&mut zip, "content.xml") else {
        return out;
    };
    let (mut sheet, mut row, mut col) = (None::<String>, 0u32, 0u32);
    let mut row_rep = 1u32;
    let num = |e: &super::doc::XmlElem, n: &str| {
        e.attr(n)
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(1)
            .max(1)
    };
    let _ = parse_xml(&xml, |ev| match ev {
        super::doc::XmlEv::Start(e) => match e.name.as_str() {
            "table" if sheet.is_none() => {
                sheet = e.attr("name").map(str::to_owned);
                (row, col) = (0, 0);
            }
            "table-row" => {
                row_rep = num(&e, "number-rows-repeated");
                col = 0;
            }
            "table-cell" | "covered-table-cell" => {
                let (cols, rows) = (
                    num(&e, "number-columns-spanned"),
                    num(&e, "number-rows-spanned"),
                );
                if (cols > 1 || rows > 1)
                    && e.name == "table-cell"
                    && let Some(name) = &sheet
                {
                    out.entry(name.clone())
                        .or_insert_with(Vec::new)
                        .push((row, col, cols, rows));
                }
                col = col.saturating_add(num(&e, "number-columns-repeated"));
            }
            _ => {}
        },
        super::doc::XmlEv::End(n) => match n.as_str() {
            "table-row" => row = row.saturating_add(row_rep),
            "table" => sheet = None,
            _ => {}
        },
        super::doc::XmlEv::Text(_) => {}
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_become_spans_relative_to_the_data() {
        // B2:C2 merged, data starts at B1.
        let s = spans_in(&[(1, 1, 2, 1)], (0, 1), 3, 3);
        assert_eq!(
            s,
            vec![Span {
                row: 1,
                col: 0,
                cols: 2,
                rows: 1
            }]
        );
        // Clipped to the table, and a region before the data is trimmed.
        let s = spans_in(&[(0, 0, 9, 9), (5, 5, 2, 2)], (1, 1), 2, 2);
        assert_eq!(
            s,
            vec![Span {
                row: 0,
                col: 0,
                cols: 2,
                rows: 2
            }]
        );
    }

    fn merged_sheet() -> super::super::table::Sheet {
        use super::super::table::{Cell, Sheet};
        let text = |t: &str| Cell::Text(t.into());
        Sheet {
            name: "S".into(),
            rows: vec![
                vec![text("wide"), Cell::Empty, text("x")],
                vec![text("a"), text("b"), text("c")],
            ],
            spans: vec![Span {
                row: 0,
                col: 0,
                cols: 2,
                rows: 1,
            }],
        }
    }

    #[test]
    fn xlsx_and_ods_writers_keep_merges() {
        use calamine::{Reader, Xlsx, open_workbook};
        let dir = tempfile::tempdir().unwrap();
        let x = dir.path().join("m.xlsx");
        super::super::xlsx_out::write_xlsx(&[merged_sheet()], &x).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&x).unwrap();
        let m = wb.merge_cells_by_sheet_name("S").unwrap();
        assert_eq!(m.iter().map(region).collect::<Vec<_>>(), [(0, 0, 2, 1)]);
        assert_eq!(
            wb.worksheet_range("S")
                .unwrap()
                .get_value((0, 0))
                .map(|d| d.to_string()),
            Some("wide".into())
        );
        let o = dir.path().join("m.ods");
        std::fs::write(&o, super::super::ods::write(&[merged_sheet()]).unwrap()).unwrap();
        assert_eq!(ods_regions(&o).get("S"), Some(&vec![(0, 0, 2, 1)]));
    }
}
