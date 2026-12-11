//! Documents through Pandoc and headless LibreOffice.

use std::path::{Path, PathBuf};

use super::{Job, WResult, command, ensure_output, move_file, safe_name, scratch};
use crate::format::Format;
use crate::protocol::WorkerError;
use crate::tools::Tool;

/// LibreOffice settings for every run: macros never run, VBA is not executed.
/// A fresh profile is made for each conversion so nothing carries over.
const LO_SETTINGS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Writer/Filter/Import/VBA"><prop oor:name="Executable" oor:op="fuse"><value>false</value></prop></item>
<item oor:path="/org.openoffice.Office.Calc/Filter/Import/VBA"><prop oor:name="Executable" oor:op="fuse"><value>false</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Misc"><prop oor:name="UseOpenCL" oor:op="fuse"><value>false</value></prop></item>
</oor:items>
"#;

fn pandoc_reader(f: Format) -> WResult<&'static str> {
    Ok(match f {
        Format::Markdown => "markdown",
        Format::Html => "html",
        Format::Docx => "docx",
        Format::Odt => "odt",
        _ => return Err(WorkerError::Unsupported),
    })
}

fn pandoc_writer(f: Format) -> WResult<&'static str> {
    Ok(match f {
        Format::Docx => "docx",
        Format::Odt => "odt",
        Format::Html => "html5",
        Format::Markdown => "gfm",
        Format::Txt => "plain",
        _ => return Err(WorkerError::Unsupported),
    })
}

/// Runs Pandoc from `from` to `to`. Tries its own `--sandbox` mode first (no
/// file or network access beyond the input) and falls back without it for
/// builds that keep their templates outside the program, such as Debian's.
/// The sandbox confines Pandoc either way.
fn run_pandoc(
    from: Format,
    to: Format,
    input: &Path,
    out: &Path,
    cwd: &Path,
    title: &str,
    extra: &[&str],
) -> WResult {
    run_pandoc_modes(from, to, input, out, cwd, title, extra, &[true, false])
}

/// Pandoc reading local files next to the input (pictures exported by
/// Poppler). Only the sandbox confines it, since `--sandbox` would hide them.
pub(crate) fn pandoc_local(
    from: Format,
    to: Format,
    input: &Path,
    out: &Path,
    cwd: &Path,
) -> WResult {
    run_pandoc_modes(from, to, input, out, cwd, "", &[], &[false])
}

#[allow(clippy::too_many_arguments)]
fn run_pandoc_modes(
    from: Format,
    to: Format,
    input: &Path,
    out: &Path,
    cwd: &Path,
    title: &str,
    extra: &[&str],
    modes: &[bool],
) -> WResult {
    let mut args: Vec<String> = vec![
        "-f".into(),
        pandoc_reader(from)?.into(),
        "-t".into(),
        pandoc_writer(to)?.into(),
        "--wrap=none".into(),
    ];
    if to == Format::Html {
        args.push("--standalone".into());
        args.push(format!("--metadata=pagetitle:{title}"));
    }
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    args.push("-o".into());
    args.push(out.to_string_lossy().into_owned());
    args.push("--".into());
    args.push(input.to_string_lossy().into_owned());
    for &sandboxed in modes {
        let mut cmd = command(Tool::Pandoc)?;
        cmd.current_dir(cwd);
        if sandboxed {
            cmd.arg("--sandbox");
        }
        let status = cmd
            .args(&args)
            .status()
            .map_err(|_| WorkerError::Missing(Tool::Pandoc))?;
        if status.success() && ensure_output(out).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(out);
    }
    Err(if matches!(from, Format::Docx | Format::Odt) {
        WorkerError::Damaged
    } else {
        WorkerError::Failed
    })
}

/// Document conversions done by Pandoc alone.
pub fn pandoc(job: &Job) -> WResult {
    let work = scratch("pandoc")?;
    if job.to == Format::Markdown && matches!(job.from, Format::Docx | Format::Odt) {
        // Pictures inside the document are saved next to the Markdown file.
        let name = format!("{}.md", safe_name(&job.title));
        let md = work.path().join(&name);
        run_pandoc(
            job.from,
            job.to,
            &job.input,
            &md,
            work.path(),
            &job.title,
            &["--extract-media=media"],
        )?;
        let media = work.path().join("media");
        let has_media = std::fs::read_dir(&media).is_ok_and(|mut d| d.next().is_some());
        if has_media {
            let dir = job.result_dir();
            std::fs::create_dir(&dir).map_err(|_| WorkerError::Failed)?;
            move_file(&md, &dir.join(&name))?;
            copy_tree(&media, &dir.join("media"))?;
            return Ok(());
        }
        return move_file(&md, &job.result_file());
    }
    let extra: &[&str] = if job.to == Format::Html && matches!(job.from, Format::Docx | Format::Odt)
    {
        &["--embed-resources"]
    } else {
        &[]
    };
    let out = job.result_file();
    run_pandoc(
        job.from,
        job.to,
        &job.input,
        &out,
        work.path(),
        &job.title,
        extra,
    )
}

fn copy_tree(from: &Path, to: &Path) -> WResult {
    std::fs::create_dir_all(to).map_err(|_| WorkerError::Failed)?;
    for entry in std::fs::read_dir(from).map_err(|_| WorkerError::Failed)? {
        let entry = entry.map_err(|_| WorkerError::Failed)?;
        let ft = entry.file_type().map_err(|_| WorkerError::Failed)?;
        let dest = to.join(entry.file_name());
        if ft.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else if ft.is_file() {
            std::fs::copy(entry.path(), &dest).map_err(|_| WorkerError::Failed)?;
        }
    }
    Ok(())
}

/// Markdown or HTML to PDF: Pandoc makes an ODT, LibreOffice lays it out.
pub fn pandoc_then_office(job: &Job) -> WResult {
    let work = scratch("pandoc")?;
    let odt = work.path().join("document.odt");
    run_pandoc(
        job.from,
        Format::Odt,
        &job.input,
        &odt,
        work.path(),
        &job.title,
        &[],
    )?;
    let pdf = office_convert(&odt, Format::Odt, Format::Pdf)?;
    move_file(&pdf, &job.result_file())
}

/// Conversions done by LibreOffice alone.
pub fn office(job: &Job) -> WResult {
    let input = if job.from == Format::Txt {
        utf8_text_copy(&job.input)?
    } else {
        job.input.clone()
    };
    let produced = office_convert(&input, job.from, job.to)?;
    move_file(&produced, &job.result_file())
}

/// LibreOffice's text import expects UTF-8; older files are often Windows-1252.
fn utf8_text_copy(input: &Path) -> WResult<PathBuf> {
    let bytes = std::fs::read(input).map_err(|_| WorkerError::Failed)?;
    let text = super::table::decode_text(&bytes);
    let dir = scratch("text")?.keep();
    let path = dir.join("text.txt");
    std::fs::write(&path, text.as_bytes()).map_err(|_| WorkerError::Failed)?;
    Ok(path)
}

fn office_filter(to: Format) -> WResult<&'static str> {
    Ok(match to {
        Format::Pdf => "pdf",
        Format::Docx => "docx:MS Word 2007 XML",
        Format::Odt => "odt",
        Format::Xlsx => "xlsx:Calc MS Excel 2007 XML",
        Format::Ods => "ods",
        _ => return Err(WorkerError::Unsupported),
    })
}

/// Converts `input` (of format `from`) with headless LibreOffice and returns
/// the produced file. Each run gets a fresh, locked-down profile.
pub(crate) fn office_convert(input: &Path, from: Format, to: Format) -> WResult<PathBuf> {
    let profile = scratch("lo-profile")?.keep();
    let user = profile.join("user");
    std::fs::create_dir_all(&user).map_err(|_| WorkerError::Failed)?;
    std::fs::write(user.join("registrymodifications.xcu"), LO_SETTINGS)
        .map_err(|_| WorkerError::Failed)?;
    let outdir = scratch("lo-out")?.keep();
    let mut cmd = command(Tool::LibreOffice)?;
    cmd.args([
        "--headless",
        "--invisible",
        "--norestore",
        "--nologo",
        "--nodefault",
        "--nolockcheck",
        "--nofirststartwizard",
    ]);
    let mut env = std::ffi::OsString::from("-env:UserInstallation=file://");
    env.push(profile.as_os_str());
    cmd.arg(env);
    match from {
        Format::Pdf => {
            cmd.arg("--infilter=writer_pdf_import");
        }
        Format::Txt => {
            cmd.arg("--infilter=Text (encoded):UTF8");
        }
        _ => {}
    }
    cmd.arg("--convert-to")
        .arg(office_filter(to)?)
        .arg("--outdir")
        .arg(&outdir)
        .arg(input);
    let status = cmd
        .status()
        .map_err(|_| WorkerError::Missing(Tool::LibreOffice))?;
    // LibreOffice often exits 0 even when it failed, so look at what it wrote.
    let produced = std::fs::read_dir(&outdir)
        .map_err(|_| WorkerError::Failed)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|x| x == to.extension()));
    match produced {
        Some(p) if ensure_output(&p).is_ok() => Ok(p),
        _ if !status.success() => Err(WorkerError::Damaged),
        _ => Err(WorkerError::Damaged),
    }
}
