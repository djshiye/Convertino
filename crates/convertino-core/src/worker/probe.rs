//! Capability checks inside the sandbox: each runs a tiny embedded sample
//! through the real conversion code.

use std::path::Path;

use super::{Job, Reporter, WResult, run};
use crate::capability::Capability;
use crate::format::Format;
use crate::protocol::{Message, RESULT_NAME, WorkerError};

/// A 16×16 HEIC picture (HEVC), made with `heif-enc`.
const HEIC: &[u8] = include_bytes!("samples/tiny.heic");
/// A 16×16 AVIF picture (AV1), made with `heif-enc -A`.
const AVIF: &[u8] = include_bytes!("samples/tiny.avif");
/// 0.4 s of 16×16 raw video with 8 kHz PCM sound, in AVI. Raw video and
/// PCM fit none of the targets' copy lists, so every encoder is exercised.
const AVI: &[u8] = include_bytes!("samples/tiny.avi");

/// 0.25 s of 8 kHz mono silence as a WAV file.
pub fn wav() -> Vec<u8> {
    let samples: u32 = 2000;
    let data = samples * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&8000u32.to_le_bytes());
    w.extend_from_slice(&16000u32.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    w.resize(44 + data as usize, 0);
    w
}

/// A one-page PDF saying "Hi".
pub fn pdf() -> Vec<u8> {
    let content = "BT /F1 24 Tf 20 40 Td (Hi) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The sample for a capability check.
pub fn sample(c: Capability) -> Vec<u8> {
    match c {
        Capability::HeicDecode => HEIC.to_vec(),
        Capability::AvifDecode => AVIF.to_vec(),
        Capability::Document => b"# Hi\n\nHello *there*, **friend**.\n".to_vec(),
        Capability::Office => b"Hi\n".to_vec(),
        Capability::PdfRender | Capability::PdfText => pdf(),
        Capability::Encode(f) if f.family() == crate::Family::Audio => wav(),
        Capability::Encode(_) => AVI.to_vec(),
    }
}

struct Quiet;
impl Reporter for Quiet {
    fn send(&mut self, _: Message) {}
}

/// Runs the check for `c`, using `scratch` for the sample and its result.
pub fn probe(c: Capability, scratch: &Path) -> WResult {
    let (from, to) = c.sample_job();
    let input = scratch.join(format!("sample.{}", from.extension()));
    let out = scratch.join("probe-out");
    std::fs::create_dir_all(&out).map_err(|_| WorkerError::Failed)?;
    std::fs::write(&input, sample(c)).map_err(|_| WorkerError::Failed)?;
    let job = Job {
        from,
        to,
        input,
        out_dir: out.clone(),
        title: "Sample".into(),
    };
    if c == Capability::Office {
        // LibreOffice itself, not the Rust fallback `run` would use.
        let produced = super::document::office_convert(&job.input, from, to)?;
        return super::move_file(
            &produced,
            &out.join(format!("{RESULT_NAME}.{}", to.extension())),
        );
    }
    run(&job, &mut Quiet)?;
    let file = out.join(format!("{RESULT_NAME}.{}", to.extension()));
    super::ensure_output(&file).or_else(|_| {
        // Multi-file results are fine too.
        if out.join(RESULT_NAME).is_dir() {
            Ok(())
        } else {
            Err(WorkerError::Failed)
        }
    })
}

/// Formats whose samples are embedded rather than generated.
pub fn embedded_formats() -> [Format; 3] {
    [Format::Heic, Format::Avif, Format::Avi]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_what_they_claim() {
        for c in Capability::all() {
            let (from, _) = c.sample_job();
            let bytes = sample(c);
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join(format!("s.{}", from.extension()));
            std::fs::write(&p, &bytes).unwrap();
            let detected = crate::detect(&p).unwrap();
            let expect = match from {
                Format::Ogg => Format::Wav,
                f => f,
            };
            assert_eq!(detected, expect, "{c:?}");
        }
        assert_eq!(embedded_formats().len(), 3);
    }

    #[test]
    fn pdf_offsets_are_right() {
        let p = pdf();
        let text = String::from_utf8(p.clone()).unwrap();
        let start: usize = text
            .rsplit("startxref\n")
            .next()
            .and_then(|t| t.lines().next())
            .and_then(|n| n.parse().ok())
            .unwrap();
        assert!(text[start..].starts_with("xref"));
        assert!(text.contains("4 0 obj"));
    }

    #[test]
    fn probes_run_the_real_conversion() {
        let d = tempfile::tempdir().unwrap();
        // Fonts are needed to lay out a PDF; without any, the probe fails
        // cleanly instead of producing nothing.
        match probe(Capability::Document, d.path()) {
            Ok(()) => {
                let pdf = std::fs::read(d.path().join("probe-out/result.pdf")).unwrap();
                assert!(pdf.starts_with(b"%PDF"));
            }
            Err(e) => assert_eq!(e, WorkerError::NoFonts),
        }
        // A scratch "folder" under a plain file can't be created.
        let file = d.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            probe(Capability::Document, &file.join("scratch")),
            Err(WorkerError::Failed)
        );
    }
}
