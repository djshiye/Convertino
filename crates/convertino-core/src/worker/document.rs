//! Documents: the Rust document model, and headless LibreOffice where it
//! is installed and better.

use std::path::{Path, PathBuf};

use super::{Job, WResult, command, doc, ensure_output, move_file, scratch};
use crate::format::Format;
use crate::plan::prefers_office;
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

/// Document conversions. LibreOffice is used where it is installed and
/// does better (see [`crate::plan::prefers_office`]); in every other case,
/// and whenever it fails, the Rust document model does the work.
pub fn convert(job: &Job) -> WResult {
    if prefers_office(job.from, job.to)
        && let Ok(produced) = office_convert(&job.input, job.from, job.to)
    {
        return move_file(&produced, &job.result_file());
    }
    convert_rust(job)
}

/// The Rust path alone, which also runs when LibreOffice is missing.
pub(crate) fn convert_rust(job: &Job) -> WResult {
    let data = std::fs::read(&job.input).map_err(|_| WorkerError::Failed)?;
    let doc = doc::read(job.from, &data, &job.title)?;
    write_document(&doc, job.to, &job.result_file())
}

/// Writes `doc` as format `to` into `out`.
pub(crate) fn write_document(doc: &doc::Document, to: Format, out: &Path) -> WResult {
    let bytes = doc::write(to, doc)?;
    std::fs::write(out, bytes).map_err(|_| WorkerError::Failed)?;
    ensure_output(out)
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
