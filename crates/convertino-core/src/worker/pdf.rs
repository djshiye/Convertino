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

/// PDF to DOCX: Poppler exports the text in reading order plus the
/// embedded pictures as HTML, and Pandoc turns that into a Word document.
/// Layout is not kept (the menu says so). A PDF without a text layer, such
/// as a scan, is refused instead of giving an empty document.
pub fn to_docx(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let work = scratch("pdfhtml")?;
    let status = command(Tool::Pdftohtml)?
        .args(["-s", "-noframes", "-q", "-nomerge"])
        .arg(&job.input)
        .arg(work.path().join("doc"))
        .status()
        .map_err(|_| WorkerError::Missing(Tool::Pdftohtml))?;
    let html_path = work.path().join("doc.html");
    if !status.success() || !html_path.is_file() {
        return Err(WorkerError::Damaged);
    }
    rep.progress(0.5);
    let html = std::fs::read_to_string(&html_path).map_err(|_| WorkerError::Failed)?;
    let html = strip_outline(&html);
    if !has_text(&html) {
        return Err(WorkerError::NoText);
    }
    std::fs::write(&html_path, html).map_err(|_| WorkerError::Failed)?;
    super::document::pandoc_local(
        Format::Html,
        Format::Docx,
        &html_path,
        &job.result_file(),
        work.path(),
    )
}

/// Drops the "Document Outline" list Poppler appends; it repeats the headings.
fn strip_outline(html: &str) -> String {
    match html.find("<a name=\"outline\"></a>") {
        Some(i) => {
            let end = html[i..].find("</body>").map_or(html.len(), |e| i + e);
            format!("{}{}", &html[..i], &html[end..])
        }
        None => html.to_owned(),
    }
}

/// Whether the body has any letters or digits outside tags and styles.
fn has_text(html: &str) -> bool {
    // Skip to after the opening <body ...> tag.
    let body = html
        .split_once("<body")
        .and_then(|(_, b)| b.split_once('>'))
        .map_or(html, |(_, b)| b);
    let mut in_tag = false;
    let mut in_style = false;
    let lower = body.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for (i, c) in body.char_indices() {
        if c == '<' {
            in_tag = true;
            let rest = bytes.get(i..i + 7).unwrap_or_default();
            if rest.starts_with(b"<style") {
                in_style = true;
            } else if rest.starts_with(b"</style") {
                in_style = false;
            }
        } else if c == '>' {
            in_tag = false;
        } else if !in_tag && !in_style && c.is_alphanumeric() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_is_removed() {
        let html = "<body><p>Hi</p><a name=\"outline\"></a><h1>Document Outline</h1><ul></ul></body></html>";
        assert_eq!(strip_outline(html), "<body><p>Hi</p></body></html>");
    }

    #[test]
    fn text_detection_ignores_markup() {
        assert!(has_text("<body><p>Zoë</p></body>"));
        assert!(!has_text(
            "<body bgcolor=\"#A0A0A0\"><style>p{margin:0}</style><img src=\"a.png\"/><a name=\"1\"></a></body>"
        ));
    }
}
