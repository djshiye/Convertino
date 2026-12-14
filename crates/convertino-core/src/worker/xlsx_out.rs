//! Writes sheets as an XLSX file, merged cells included.

use std::path::Path;

use super::table::{Cell, Sheet, excel_sheet_name, looks_like_header};
use super::{WResult, ensure_output};
use crate::protocol::WorkerError;

/// Writes one cell; header text is bold.
fn put_cell(
    ws: &mut rust_xlsxwriter::Worksheet,
    (r, c): (u32, u16),
    cell: &Cell,
    bold: Option<&rust_xlsxwriter::Format>,
) -> WResult<()> {
    let res = match (cell, bold) {
        (Cell::Empty, _) => return Ok(()),
        (Cell::Text(t) | Cell::Date(t), Some(f)) => {
            ws.write_string_with_format(r, c, t, f).map(|_| ())
        }
        (Cell::Text(t) | Cell::Date(t), None) => ws.write_string(r, c, t).map(|_| ()),
        (Cell::Number(n), _) => ws.write_number(r, c, *n).map(|_| ()),
        (Cell::Bool(b), _) => ws.write_boolean(r, c, *b).map(|_| ()),
    };
    res.map_err(|_| WorkerError::TooLarge)
}

pub(super) fn write_xlsx(sheets: &[Sheet], out: &Path) -> WResult {
    use rust_xlsxwriter::{Format as XFormat, Workbook};
    let fail = |_| WorkerError::Failed;
    let mut wb = Workbook::new();
    let bold = XFormat::new().set_bold();
    let plain = XFormat::new();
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
                put_cell(ws, (r, c), cell, (header && r == 0).then_some(&bold))?;
            }
        }
        // Merged cells: the first cell's value is written again after the
        // merge, which blanks the rest.
        for sp in &s.spans {
            let (r, c) = (u32::try_from(sp.row), u16::try_from(sp.col));
            let (Ok(r), Ok(c)) = (r, c) else { continue };
            let last_r = r.saturating_add(u32::from(sp.rows.max(1)) - 1);
            let last_c = c.saturating_add(sp.cols.max(1) - 1);
            let fmt = if header && r == 0 { &bold } else { &plain };
            if ws.merge_range(r, c, last_r, last_c, "", fmt).is_err() {
                continue;
            }
            if let Some(cell) = s.rows.get(sp.row).and_then(|row| row.get(sp.col)) {
                put_cell(ws, (r, c), cell, Some(fmt))?;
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
