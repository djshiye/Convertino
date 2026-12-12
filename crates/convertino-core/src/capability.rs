//! What the installed converters can really do, checked inside the sandbox.
//!
//! A tool being installed is not enough: `heif-convert` needs an HEVC
//! decoder plugin for HEIC and dav1d or aom for AVIF, FFmpeg builds differ
//! in their encoders, and a converter might not start under a given
//! sandbox backend at all. [`Engine::probe_capabilities`](crate::Engine::probe_capabilities)
//! runs a tiny embedded sample through each converter in the sandbox, and
//! [`Engine::targets`](crate::Engine::targets) then hides every pair whose
//! capability failed.

use crate::format::Format;
use crate::plan::{Recipe, recipe};
use crate::tools::Tool;

/// One thing a converter must be able to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    /// Decode HEIC photos (libheif with an HEVC decoder).
    HeicDecode,
    /// Decode AVIF pictures (libheif with dav1d or aom).
    AvifDecode,
    /// Lay out documents as PDF in Rust (needs fonts installed).
    Document,
    /// Convert documents with headless LibreOffice, which is optional.
    Office,
    /// Render PDF pages with Poppler.
    PdfRender,
    /// Extract PDF text with Poppler.
    PdfText,
    /// Produce this audio or video format with FFmpeg.
    Encode(Format),
}

/// Media targets with an FFmpeg encoder check.
const ENCODED: &[Format] = &[
    Format::Mp4,
    Format::Webm,
    Format::Mkv,
    Format::Mov,
    Format::Gif,
    Format::Mp3,
    Format::M4a,
    Format::Opus,
    Format::Flac,
    Format::Wav,
];

impl Capability {
    /// Every capability.
    pub fn all() -> Vec<Capability> {
        let mut v = vec![
            Capability::HeicDecode,
            Capability::AvifDecode,
            Capability::Document,
            Capability::Office,
            Capability::PdfRender,
            Capability::PdfText,
        ];
        v.extend(ENCODED.iter().map(|f| Capability::Encode(*f)));
        v
    }

    /// Stable name used on the worker command line.
    pub fn id(self) -> String {
        match self {
            Capability::HeicDecode => "heic-decode".into(),
            Capability::AvifDecode => "avif-decode".into(),
            Capability::Document => "document".into(),
            Capability::Office => "office".into(),
            Capability::PdfRender => "pdf-render".into(),
            Capability::PdfText => "pdf-text".into(),
            Capability::Encode(f) => format!("encode-{}", f.id()),
        }
    }

    /// Parses [`Capability::id`].
    pub fn from_id(id: &str) -> Option<Capability> {
        Capability::all().into_iter().find(|c| c.id() == id)
    }

    /// The tools the check needs; it is skipped when one is missing (the
    /// target then reports the missing tool instead).
    pub fn tools(self) -> &'static [Tool] {
        match self {
            Capability::HeicDecode | Capability::AvifDecode => &[Tool::HeifConvert],
            Capability::Document => &[],
            Capability::Office => &[Tool::LibreOffice],
            Capability::PdfRender => &[Tool::Pdftoppm],
            Capability::PdfText => &[Tool::Pdftotext],
            Capability::Encode(_) => &[Tool::Ffmpeg, Tool::Ffprobe],
        }
    }

    /// The sample conversion the check runs: source format (as the worker
    /// is told), target, and the sample's file extension.
    pub fn sample_job(self) -> (Format, Format) {
        match self {
            Capability::HeicDecode => (Format::Heic, Format::Png),
            Capability::AvifDecode => (Format::Avif, Format::Png),
            Capability::Document => (Format::Markdown, Format::Pdf),
            // Run directly against LibreOffice, not through the Rust path.
            Capability::Office => (Format::Txt, Format::Pdf),
            Capability::PdfRender => (Format::Pdf, Format::Png),
            Capability::PdfText => (Format::Pdf, Format::Docx),
            // The audio sample is a WAV file; Ogg is named as the source
            // only because WAV can't be converted to itself. FFmpeg reads
            // what the file really is.
            Capability::Encode(f) if f.family() == crate::Family::Audio => (Format::Ogg, f),
            Capability::Encode(f) => (Format::Avi, f),
        }
    }
}

/// The capabilities converting `from` to `to` relies on.
pub fn needed(from: Format, to: Format) -> Vec<Capability> {
    let Some(r) = recipe(from, to) else {
        return vec![];
    };
    let mut caps = match r {
        Recipe::Image | Recipe::ImageToPdf => vec![],
        Recipe::PdfToImage => vec![Capability::PdfRender],
        Recipe::PdfToDocx => vec![Capability::PdfText],
        Recipe::Media => vec![Capability::Encode(to)],
        // Only PDF output needs fonts; the other writers are plain Rust.
        Recipe::Document | Recipe::Table if to == Format::Pdf => vec![Capability::Document],
        Recipe::Document | Recipe::Table => vec![],
    };
    match from {
        Format::Heic if r != Recipe::Media => caps.push(Capability::HeicDecode),
        Format::Avif if r != Recipe::Media => caps.push(Capability::AvifDecode),
        _ => {}
    }
    caps
}

/// Results of [`Engine::probe_capabilities`](crate::Engine::probe_capabilities).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Checks that passed.
    pub passed: Vec<Capability>,
    /// Checks that failed: their conversions are not offered.
    pub failed: Vec<Capability>,
    /// Checks skipped because a tool is missing.
    pub skipped: Vec<Capability>,
}

impl Capabilities {
    /// Whether every capability converting `from` to `to` needs did not fail.
    /// Where LibreOffice is preferred and works, laying out PDF in Rust (and
    /// so the fonts it needs) is not required.
    pub fn allows(&self, from: Format, to: Format) -> bool {
        let office =
            crate::plan::prefers_office(from, to) && self.passed.contains(&Capability::Office);
        needed(from, to)
            .iter()
            .filter(|c| !(office && **c == Capability::Document))
            .all(|c| !self.failed.contains(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for c in Capability::all() {
            assert_eq!(Capability::from_id(&c.id()), Some(c));
            let (from, to) = c.sample_job();
            assert!(recipe(from, to).is_some(), "{c:?} sample has a recipe");
            assert!(
                needed(from, to).contains(&c)
                    || matches!(
                        c,
                        Capability::HeicDecode | Capability::AvifDecode | Capability::Office
                    ),
                "{c:?}"
            );
        }
        assert_eq!(Capability::from_id("encode-docx"), None);
        assert_eq!(Capability::from_id("nope"), None);
    }

    #[test]
    fn pairs_map_to_capabilities() {
        use Format::*;
        assert_eq!(needed(Heic, Jpeg), vec![Capability::HeicDecode]);
        assert_eq!(needed(Avif, Pdf), vec![Capability::AvifDecode]);
        assert_eq!(needed(Png, Avif), vec![], "AVIF encoding is built in");
        assert_eq!(needed(Mp4, Webm), vec![Capability::Encode(Webm)]);
        assert_eq!(needed(Markdown, Pdf), vec![Capability::Document]);
        assert_eq!(needed(Markdown, Docx), vec![]);
        assert_eq!(needed(Pdf, Docx), vec![Capability::PdfText]);
        assert_eq!(needed(Pdf, Png), vec![Capability::PdfRender]);
        assert_eq!(needed(Csv, Xlsx), vec![]);
        assert_eq!(needed(Csv, Pdf), vec![Capability::Document]);
        assert_eq!(needed(Png, Mp3), vec![]);
    }

    #[test]
    fn office_is_only_an_option() {
        // Fonts failing is fine when LibreOffice does the layout.
        let mut caps = Capabilities {
            failed: vec![Capability::Document],
            ..Capabilities::default()
        };
        assert!(!caps.allows(Format::Docx, Format::Pdf));
        assert!(caps.allows(Format::Docx, Format::Odt));
        caps.passed.push(Capability::Office);
        assert!(caps.allows(Format::Docx, Format::Pdf));
        assert!(!caps.allows(Format::Markdown, Format::Pdf), "Rust only");
    }

    #[test]
    fn failed_capabilities_block_pairs() {
        let caps = Capabilities {
            failed: vec![Capability::HeicDecode],
            ..Capabilities::default()
        };
        assert!(!caps.allows(Format::Heic, Format::Jpeg));
        assert!(caps.allows(Format::Png, Format::Jpeg));
        assert!(caps.allows(Format::Avif, Format::Jpeg));
    }
}
