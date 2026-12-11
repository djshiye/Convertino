//! Working out what a file really is, from its content first and its name second.

use std::io::Read;
use std::path::Path;

use crate::error::ConvertError;
use crate::format::Format;

/// How many bytes are read from the start of a file to recognise it.
const SNIFF_BYTES: u64 = 64 * 1024;

/// Detects the format of the file at `path`.
///
/// Content wins over the name: a JPEG called `photo.png` is a JPEG. Text
/// formats have no reliable signature, so for those the extension decides.
pub fn detect(path: &Path) -> Result<Format, ConvertError> {
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        return Err(ConvertError::Folder);
    }
    if !meta.is_file() {
        return Err(ConvertError::NotAFile);
    }
    if meta.len() == 0 {
        return Err(ConvertError::EmptyFile);
    }
    let mut head = Vec::with_capacity(SNIFF_BYTES.min(meta.len()) as usize);
    std::fs::File::open(path)?
        .take(SNIFF_BYTES)
        .read_to_end(&mut head)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    detect_bytes(&head, ext).ok_or(ConvertError::UnknownFormat)
}

/// Detects a format from the first bytes of a file and its extension.
pub fn detect_bytes(head: &[u8], ext: &str) -> Option<Format> {
    let by_ext = Format::from_extension(ext);
    if let Some(kind) = infer::get(head) {
        if let Some(f) = from_mime(kind.mime_type(), head, by_ext) {
            return Some(f);
        }
    }
    if is_ole(head) && by_ext == Some(Format::Xls) {
        return Some(Format::Xls);
    }
    if looks_like_text(head) {
        return Some(text_format(head, by_ext));
    }
    None
}

fn from_mime(mime: &str, head: &[u8], by_ext: Option<Format>) -> Option<Format> {
    let f = match mime {
        "image/png" => Format::Png,
        "image/jpeg" => Format::Jpeg,
        "image/webp" => Format::Webp,
        "image/gif" => Format::Gif,
        "image/bmp" => Format::Bmp,
        "image/tiff" => Format::Tiff,
        "image/vnd.microsoft.icon" | "image/x-icon" => Format::Ico,
        "image/avif" => Format::Avif,
        "image/heif" | "image/heic" | "image/heif-sequence" | "image/heic-sequence" => Format::Heic,
        "application/pdf" => Format::Pdf,
        "audio/mpeg" => Format::Mp3,
        "audio/m4a" | "audio/x-m4a" | "audio/aac" => Format::M4a,
        "audio/ogg" | "audio/opus" => {
            if contains(head, b"OpusHead") {
                Format::Opus
            } else {
                Format::Ogg
            }
        }
        "audio/x-flac" | "audio/flac" => Format::Flac,
        "audio/x-wav" | "audio/wav" => Format::Wav,
        "video/mp4" => Format::Mp4,
        "video/webm" => Format::Webm,
        "video/x-matroska" => Format::Mkv,
        "video/quicktime" => Format::Mov,
        "video/x-msvideo" => Format::Avi,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Format::Docx,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Format::Xlsx,
        "application/vnd.oasis.opendocument.text" => Format::Odt,
        "application/vnd.oasis.opendocument.spreadsheet" => Format::Ods,
        "application/vnd.ms-excel" => Format::Xls,
        "application/zip" => match by_ext {
            // Some writers put the OOXML parts in an order `infer` does not expect.
            Some(f @ (Format::Docx | Format::Xlsx | Format::Odt | Format::Ods)) => f,
            _ => return None,
        },
        "application/x-ole-storage" if by_ext == Some(Format::Xls) => Format::Xls,
        "text/xml" | "image/svg+xml" if contains(head, b"<svg") => Format::Svg,
        "text/html" => Format::Html,
        _ => return None,
    };
    Some(f)
}

fn text_format(head: &[u8], by_ext: Option<Format>) -> Format {
    match by_ext {
        Some(f @ (Format::Csv | Format::Markdown | Format::Html | Format::Txt)) => f,
        Some(Format::Svg) if contains(head, b"<svg") => Format::Svg,
        _ => {
            let start =
                String::from_utf8_lossy(head.get(..512).unwrap_or(head)).to_ascii_lowercase();
            let start = start.trim_start_matches('\u{feff}').trim_start();
            if start.starts_with("<!doctype html") || start.starts_with("<html") {
                Format::Html
            } else if contains(head, b"<svg") && start.starts_with('<') {
                Format::Svg
            } else {
                Format::Txt
            }
        }
    }
}

fn is_ole(head: &[u8]) -> bool {
    head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// True when the bytes look like human text in a common encoding: no NUL
/// bytes (or UTF-16 with a byte-order mark) and few control characters.
fn looks_like_text(head: &[u8]) -> bool {
    if head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    if head.contains(&0) {
        return false;
    }
    let controls = head
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x0C))
        .count();
    controls * 100 <= head.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_beats_extension() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0];
        assert_eq!(detect_bytes(&jpeg, "png"), Some(Format::Jpeg));
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        assert_eq!(detect_bytes(png, ""), Some(Format::Png));
    }

    #[test]
    fn text_formats_use_extension() {
        assert_eq!(detect_bytes(b"a,b\n1,2\n", "csv"), Some(Format::Csv));
        assert_eq!(detect_bytes(b"a\tb\n1\t2\n", "TSV"), Some(Format::Csv));
        assert_eq!(
            detect_bytes(b"# Title\n\nHello", "md"),
            Some(Format::Markdown)
        );
        assert_eq!(detect_bytes(b"hello", "txt"), Some(Format::Txt));
        assert_eq!(detect_bytes(b"hello", ""), Some(Format::Txt));
        assert_eq!(
            detect_bytes(b"<!DOCTYPE html><html></html>", ""),
            Some(Format::Html)
        );
    }

    #[test]
    fn svg_needs_svg_content() {
        let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        assert_eq!(detect_bytes(svg, "svg"), Some(Format::Svg));
        assert_eq!(detect_bytes(svg, ""), Some(Format::Svg));
        assert_eq!(detect_bytes(b"not a drawing", "svg"), Some(Format::Txt));
    }

    #[test]
    fn binary_junk_is_unknown() {
        assert_eq!(detect_bytes(&[0, 1, 2, 3, 0, 9, 200], "png"), None);
        assert_eq!(
            detect_bytes(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0], ""),
            None
        );
    }

    #[test]
    fn ogg_opus_vs_vorbis() {
        let mut opus = b"OggS\0\x02".to_vec();
        opus.extend_from_slice(&[0; 22]);
        opus.extend_from_slice(b"OpusHead");
        assert_eq!(detect_bytes(&opus, "ogg"), Some(Format::Opus));
        let mut vorbis = b"OggS\0\x02".to_vec();
        vorbis.extend_from_slice(&[0; 22]);
        vorbis.extend_from_slice(b"\x01vorbis");
        assert_eq!(detect_bytes(&vorbis, "ogg"), Some(Format::Ogg));
    }

    #[test]
    fn detect_rejects_dirs_and_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(detect(dir.path()), Err(ConvertError::Folder));
        assert_eq!(detect(Path::new("/dev/null")), Err(ConvertError::NotAFile));
        let empty = dir.path().join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(detect(&empty), Err(ConvertError::EmptyFile));
        assert_eq!(
            detect(&dir.path().join("missing")),
            Err(ConvertError::Io(std::io::ErrorKind::NotFound))
        );
    }
}
