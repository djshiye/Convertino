//! Helpers for the document fidelity tests: running the worker on a
//! fixture, reading parts of office files, and measuring word recall.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{fixture, worker};

pub fn fidelity(name: &str) -> PathBuf {
    fixture(&format!("fidelity/{name}"))
}

pub fn have(tool: &str) -> bool {
    Command::new(tool).arg("-v").output().is_ok()
}

/// Poppler is present, or the run is not in CI (then the check is skipped).
pub fn poppler() -> bool {
    if have("pdftoppm") && have("pdftotext") {
        return true;
    }
    assert!(
        std::env::var_os("CI").is_none(),
        "poppler-utils is required in CI for the fidelity checks"
    );
    eprintln!("note: poppler-utils missing, Poppler checks skipped");
    false
}

/// Runs the worker; returns the single result file or folder.
pub fn convert(from: &str, to: &str, input: &Path, dir: &Path) -> PathBuf {
    let out = dir.join(format!("{from}-{to}"));
    std::fs::create_dir_all(&out).unwrap();
    let st = Command::new(worker())
        .args(["convert", from, to])
        .arg(input)
        .arg(&out)
        .arg("fixture")
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "{from} → {to}: {}",
        String::from_utf8_lossy(&st.stdout)
    );
    let ext = if to == "markdown" { "md" } else { to };
    let file = out.join(format!("result.{ext}"));
    if file.exists() {
        file
    } else {
        out.join("result")
    }
}

pub fn zip_part(path: &Path, name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

pub fn zip_names(path: &Path) -> Vec<String> {
    let z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    z.file_names()
        .filter_map(Result::ok)
        .map(|n| n.into_owned())
        .collect()
}

/// Text of XML with the tags taken out, paragraphs on their own lines.
pub fn xml_text(xml: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in xml.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                if tag.starts_with("/w:p")
                    || tag.starts_with("/text:p")
                    || tag.starts_with("/text:h")
                {
                    out.push('\n');
                } else if tag.starts_with("w:tab") || tag.starts_with("/w:tc") {
                    out.push(' ');
                }
            }
            c if in_tag => tag.push(c),
            c => out.push(c),
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#233;", "é")
}

/// Words: runs of letters and digits, lower-cased.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Share of the source's words (with repeats) found in the output.
pub fn recall(source: &str, output: &str) -> f64 {
    let mut have: HashMap<String, usize> = HashMap::new();
    for w in words(output) {
        *have.entry(w).or_default() += 1;
    }
    let src = words(source);
    let found = src
        .iter()
        .filter(|w| {
            have.get_mut(*w)
                .filter(|n| **n > 0)
                .map(|n| *n -= 1)
                .is_some()
        })
        .count();
    found as f64 / src.len().max(1) as f64
}

/// The words of Markdown a reader sees: link targets and code fence
/// languages are markup, not text.
pub fn markdown_words(md: &str) -> String {
    let mut out = String::new();
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            continue;
        }
        let mut rest = line;
        while let Some(at) = rest.find("](") {
            out.push_str(&rest[..at]);
            rest = rest[at + 2..].split_once(')').map_or("", |(_, r)| r);
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

pub fn pdftotext(pdf: &Path) -> String {
    let o = Command::new("pdftotext")
        .arg(pdf)
        .arg("-")
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}
