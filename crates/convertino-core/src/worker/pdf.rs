//! PDF to pictures and text, with Poppler.

use super::{Job, Reporter, WResult, command, move_file, safe_name, scratch};
use crate::format::Format;
use crate::protocol::WorkerError;
use crate::tools::Tool;

/// Resolution for rendered pages: sharp on screen, readable when printed.
const DPI: &str = "150";

/// Renders every page. One page gives one picture; more give a folder.
pub fn to_images(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let dir = scratch("pages")?;
    let prefix = dir.path().join("page");
    let mut cmd = command(Tool::Pdftoppm)?;
    cmd.args(["-r", DPI]);
    match job.to {
        Format::Png => cmd.arg("-png"),
        Format::Jpeg => cmd.args(["-jpeg", "-jpegopt", "quality=92"]),
        _ => return Err(WorkerError::Unsupported),
    };
    cmd.arg(&job.input).arg(&prefix);
    let status = cmd
        .status()
        .map_err(|_| WorkerError::Missing(Tool::Pdftoppm))?;
    if !status.success() {
        return Err(WorkerError::Damaged);
    }
    rep.progress(0.8);
    let ext = if job.to == Format::Png { "png" } else { "jpg" };
    let mut pages: Vec<_> = std::fs::read_dir(dir.path())
        .map_err(|_| WorkerError::Failed)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == ext))
        .collect();
    // pdftoppm pads page numbers to the same width, so names sort correctly.
    pages.sort();
    match pages.as_slice() {
        [] => Err(WorkerError::Damaged),
        [only] => move_file(only, &job.result_file()),
        many => {
            let out = job.result_dir();
            std::fs::create_dir(&out).map_err(|_| WorkerError::Failed)?;
            let width = many.len().to_string().len().max(2);
            let title = safe_name(&job.title);
            for (i, page) in many.iter().enumerate() {
                let name = format!("{title} page {:0width$}.{}", i + 1, job.to.extension());
                move_file(page, &out.join(name))?;
            }
            Ok(())
        }
    }
}

/// PDF to DOCX: Poppler's `pdftotext` gives the text in reading order,
/// which is regrouped into paragraphs and written as a Word document in
/// Rust. Layout is not kept (the menu says so). A PDF without a text layer,
/// such as a scan, is refused instead of giving an empty document.
pub fn to_docx(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let work = scratch("pdftext")?;
    let txt = work.path().join("text.txt");
    let status = command(Tool::Pdftotext)?
        .args(["-enc", "UTF-8", "-eol", "unix"])
        .arg(&job.input)
        .arg(&txt)
        .status()
        .map_err(|_| WorkerError::Missing(Tool::Pdftotext))?;
    if !status.success() || !txt.is_file() {
        return Err(WorkerError::Damaged);
    }
    rep.progress(0.5);
    let bytes = std::fs::read(&txt).map_err(|_| WorkerError::Failed)?;
    let text = String::from_utf8_lossy(&bytes);
    let doc = super::doc::from_pdf_text(&text, &job.title);
    if doc.blocks.is_empty() {
        return Err(WorkerError::NoText);
    }
    super::document::write_document(&doc, Format::Docx, &job.result_file())
}
