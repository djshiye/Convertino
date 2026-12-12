//! Which conversions exist, which tools they need, and in what order to offer them.
//!
//! This is the single source of truth: the UI only offers what [`targets`]
//! returns, and the worker only runs what [`recipe`] describes.

use crate::format::{Family, Format};
use crate::tools::{Tool, ToolSet};

/// How a conversion is carried out.
///
/// Documents and tables are converted by Rust code alone. LibreOffice is an
/// optional extra: where it is installed and does a better job (see
/// [`prefers_office`]) the worker tries it first and falls back to the Rust
/// path if it is missing or fails. So no document conversion needs an
/// outside program, and installing LibreOffice only improves fidelity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipe {
    /// Decode and encode pictures in Rust (HEIC/AVIF are decoded with libheif).
    Image,
    /// Put a picture on a PDF page.
    ImageToPdf,
    /// Render PDF pages to pictures with Poppler.
    PdfToImage,
    /// PDF text through Poppler's `pdftotext`, written as DOCX in Rust.
    PdfToDocx,
    /// Audio or video through FFmpeg.
    Media,
    /// Markdown, HTML, text, DOCX or ODT through the Rust document model;
    /// PDF output is laid out in-process by the Convertino PDF writer.
    Document,
    /// CSV, Excel and OpenDocument sheets in Rust; PDF output through the
    /// document model.
    Table,
}

/// Whether LibreOffice, when installed, beats the Rust path for this pair:
/// Word and Writer files to PDF (layout fidelity), and spreadsheets to
/// PDF or between Excel and OpenDocument (formulas and formatting survive).
/// CSV to ODS stays in Rust; there is nothing for LibreOffice to preserve.
pub fn prefers_office(from: Format, to: Format) -> bool {
    use Format::*;
    matches!(
        (from, to),
        (Docx | Odt, Pdf) | (Xlsx | Xls, Ods) | (Ods, Xlsx) | (Csv | Xlsx | Xls | Ods, Pdf)
    )
}

/// Picture targets, in menu order (design spec 9.1).
const IMAGE_OUT: &[Format] = &[
    Format::Jpeg,
    Format::Png,
    Format::Webp,
    Format::Avif,
    Format::Gif,
    Format::Tiff,
    Format::Bmp,
    Format::Pdf,
];
/// Audio targets (design spec 9.2).
const AUDIO_OUT: &[Format] = &[
    Format::Mp3,
    Format::M4a,
    Format::Opus,
    Format::Flac,
    Format::Wav,
];
/// Video targets (design spec 9.3).
const VIDEO_OUT: &[Format] = &[
    Format::Mp4,
    Format::Webm,
    Format::Mkv,
    Format::Mov,
    Format::Gif,
    Format::Mp3,
    Format::M4a,
];

/// The menu never shows more than this many wedges.
pub const MAX_TARGETS: usize = 8;

/// Candidate targets for `from`, in menu order, before tool checks.
/// Follows the design spec (section 9); HTML, plain text, AVI and ICO are
/// extra inputs that reuse the nearest family's list.
fn candidates(from: Format) -> Vec<Format> {
    use Format::*;
    let list: Vec<Format> = match from {
        f if f.family() == Family::Image => IMAGE_OUT.to_vec(),
        f if f.family() == Family::Audio => AUDIO_OUT.to_vec(),
        f if f.family() == Family::Video => VIDEO_OUT.to_vec(),
        Pdf => vec![Docx, Png, Jpeg],
        Docx => vec![Pdf, Markdown, Odt],
        Odt => vec![Docx, Pdf, Markdown],
        Markdown => vec![Pdf, Docx, Html, Odt],
        Html => vec![Pdf, Docx, Markdown, Odt],
        Txt => vec![Pdf, Docx, Odt, Markdown, Html],
        Csv => vec![Xlsx, Ods, Pdf],
        Xlsx | Xls => vec![Csv, Ods, Pdf],
        Ods => vec![Xlsx, Csv, Pdf],
        _ => vec![],
    };
    list.into_iter().filter(|t| *t != from).collect()
}

/// How to turn `from` into `to`, or `None` when Convertino can't.
pub fn recipe(from: Format, to: Format) -> Option<Recipe> {
    use Format::*;
    if from == to || !candidates(from).contains(&to) {
        return None;
    }
    let r = match (from.family(), from, to) {
        (Family::Image, _, Pdf) => Recipe::ImageToPdf,
        (Family::Image, _, _) => Recipe::Image,
        (Family::Audio | Family::Video, _, _) => Recipe::Media,
        (_, Pdf, Png | Jpeg) => Recipe::PdfToImage,
        (_, Pdf, Docx) => Recipe::PdfToDocx,
        (_, Markdown | Html | Txt | Docx | Odt, _) => Recipe::Document,
        (Family::Table, _, _) => Recipe::Table,
        _ => return None,
    };
    Some(r)
}

/// The tools a conversion needs. Documents and tables need none: LibreOffice
/// is only an optional improvement (see [`prefers_office`]).
pub fn tools_needed(from: Format, to: Format) -> Vec<Tool> {
    let Some(r) = recipe(from, to) else {
        return vec![];
    };
    let mut t = match r {
        Recipe::Image | Recipe::ImageToPdf => vec![],
        Recipe::PdfToImage => vec![Tool::Pdftoppm],
        Recipe::PdfToDocx => vec![Tool::Pdftotext],
        Recipe::Media => vec![Tool::Ffmpeg, Tool::Ffprobe],
        Recipe::Document | Recipe::Table => vec![],
    };
    if matches!(from, Format::Heic | Format::Avif) && r != Recipe::Media {
        t.push(Tool::HeifConvert);
    }
    t
}

/// One entry of the menu for a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// The format the file would become.
    pub format: Format,
    /// The tool that must be installed first, if one is missing.
    pub missing: Option<Tool>,
}

/// Every conversion offered for `from`, most useful first, each marked with
/// any missing tool. Conversions with a missing tool should be shown as
/// unavailable, not hidden, so people learn what to install.
pub fn targets(from: Format, tools: &ToolSet) -> Vec<Target> {
    candidates(from)
        .into_iter()
        .filter(|to| recipe(from, *to).is_some())
        .map(|format| Target {
            format,
            missing: tools.first_missing(&tools_needed(from, format)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_candidate_has_a_recipe() {
        for from in Format::ALL {
            for to in candidates(*from) {
                assert!(recipe(*from, to).is_some(), "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn every_format_can_be_converted() {
        let all = ToolSet::with(Tool::ALL);
        for f in Format::ALL {
            assert!(!targets(*f, &all).is_empty(), "{f:?}");
        }
    }

    #[test]
    fn never_offers_identity_or_nonsense() {
        let all = ToolSet::with(Tool::ALL);
        for from in Format::ALL {
            for t in targets(*from, &all) {
                assert_ne!(t.format, *from);
                assert!(t.missing.is_none());
                if from.family() == Family::Audio {
                    assert_eq!(
                        t.format.family(),
                        Family::Audio,
                        "audio can only become audio"
                    );
                }
            }
        }
    }

    #[test]
    fn never_more_than_eight_wedges() {
        for from in Format::ALL {
            assert!(candidates(*from).len() <= MAX_TARGETS, "{from:?}");
        }
    }

    #[test]
    fn follows_the_design_spec_order() {
        use Format::*;
        let all = ToolSet::with(Tool::ALL);
        let order = |f| {
            targets(f, &all)
                .into_iter()
                .map(|t| t.format)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order(Heic),
            vec![Jpeg, Png, Webp, Avif, Gif, Tiff, Bmp, Pdf]
        );
        assert_eq!(order(Png), vec![Jpeg, Webp, Avif, Gif, Tiff, Bmp, Pdf]);
        assert_eq!(order(Flac), vec![Mp3, M4a, Opus, Wav]);
        assert_eq!(order(Mkv), vec![Mp4, Webm, Mov, Gif, Mp3, M4a]);
        assert_eq!(order(Docx), vec![Pdf, Markdown, Odt]);
        assert_eq!(order(Odt), vec![Docx, Pdf, Markdown]);
        assert_eq!(order(Markdown), vec![Pdf, Docx, Html, Odt]);
        assert_eq!(order(Pdf), vec![Docx, Png, Jpeg]);
        assert_eq!(order(Csv), vec![Xlsx, Ods, Pdf]);
        assert_eq!(order(Xls), vec![Csv, Ods, Pdf]);
        assert_eq!(order(Ods), vec![Xlsx, Csv, Pdf]);
    }

    #[test]
    fn rubric_pairs_are_covered() {
        use Format::*;
        let pairs = [
            (Png, Jpeg),
            (Jpeg, Webp),
            (Webp, Avif),
            (Heic, Jpeg),
            (Svg, Png),
            (Tiff, Gif),
            (Bmp, Png),
            (Mp3, Flac),
            (Wav, Opus),
            (Ogg, M4a),
            (Mp4, Webm),
            (Mkv, Mov),
            (Mov, Mp4),
            (Mp4, Gif),
            (Mp4, Mp3),
            (Docx, Pdf),
            (Pdf, Docx),
            (Docx, Markdown),
            (Markdown, Docx),
            (Markdown, Pdf),
            (Markdown, Html),
            (Odt, Docx),
            (Docx, Odt),
            (Csv, Xlsx),
            (Xlsx, Csv),
            (Csv, Ods),
            (Ods, Csv),
            (Xlsx, Pdf),
            (Png, Pdf),
            (Pdf, Png),
        ];
        for (a, b) in pairs {
            assert!(recipe(a, b).is_some(), "{a:?} -> {b:?}");
        }
    }

    #[test]
    fn missing_tools_are_reported() {
        let none = ToolSet::with(&[]);
        for from in [Format::Docx, Format::Markdown, Format::Csv, Format::Xlsx] {
            assert!(
                targets(from, &none).iter().all(|t| t.missing.is_none()),
                "{from:?} converts without LibreOffice"
            );
        }
        let t = targets(Format::Pdf, &none);
        let docx = t.iter().find(|t| t.format == Format::Docx).unwrap();
        assert_eq!(docx.missing, Some(Tool::Pdftotext));
        let png = targets(Format::Jpeg, &none);
        assert!(
            png.iter().all(|t| t.missing.is_none()),
            "images need no tools"
        );
        let heic = targets(Format::Heic, &none);
        assert!(heic.iter().all(|t| t.missing == Some(Tool::HeifConvert)));
    }

    #[test]
    fn popular_targets_come_first() {
        let all = ToolSet::with(Tool::ALL);
        assert_eq!(targets(Format::Png, &all)[0].format, Format::Jpeg);
        assert_eq!(targets(Format::Jpeg, &all)[0].format, Format::Png);
        assert_eq!(targets(Format::Docx, &all)[0].format, Format::Pdf);
        assert_eq!(targets(Format::Mov, &all)[0].format, Format::Mp4);
        assert_eq!(targets(Format::Csv, &all)[0].format, Format::Xlsx);
    }
}
