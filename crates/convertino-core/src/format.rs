//! The file formats Convertino understands, and how to name them.

use std::fmt;

/// A broad group of formats. The UI uses it to pick icons and wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// Still pictures.
    Image,
    /// Sound only.
    Audio,
    /// Moving pictures, usually with sound.
    Video,
    /// Text documents, including PDF.
    Document,
    /// Spreadsheets and other tables.
    Table,
}

macro_rules! formats {
    ($( $variant:ident => $id:literal, $ext:literal, $label:literal, $family:ident, $desc:literal; )*) => {
        /// One file format.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Format {
            $(
                #[doc = $desc]
                $variant,
            )*
        }

        impl Format {
            /// Every format, in catalogue order.
            pub const ALL: &'static [Format] = &[$(Format::$variant),*];

            /// Stable, lower-case identifier used on the worker command line.
            pub fn id(self) -> &'static str {
                match self { $(Format::$variant => $id),* }
            }

            /// File extension written for this format, without the dot.
            pub fn extension(self) -> &'static str {
                match self { $(Format::$variant => $ext),* }
            }

            /// Short label shown on a menu item, such as "PNG".
            pub fn label(self) -> &'static str {
                match self { $(Format::$variant => $label),* }
            }

            /// The family the format belongs to.
            pub fn family(self) -> Family {
                match self { $(Format::$variant => Family::$family),* }
            }

            /// Plain-language description, such as "PNG image".
            pub fn description(self) -> &'static str {
                match self { $(Format::$variant => $desc),* }
            }
        }
    };
}

formats! {
    Png => "png", "png", "PNG", Image, "PNG image";
    Jpeg => "jpeg", "jpg", "JPEG", Image, "JPEG image";
    Webp => "webp", "webp", "WebP", Image, "WebP image";
    Avif => "avif", "avif", "AVIF", Image, "AVIF image";
    Heic => "heic", "heic", "HEIC", Image, "HEIC photo";
    Gif => "gif", "gif", "GIF", Image, "GIF image";
    Bmp => "bmp", "bmp", "BMP", Image, "BMP image";
    Tiff => "tiff", "tiff", "TIFF", Image, "TIFF image";
    Ico => "ico", "ico", "ICO", Image, "Windows icon";
    Svg => "svg", "svg", "SVG", Image, "SVG drawing";
    Jxl => "jxl", "jxl", "JPEG XL", Image, "JPEG XL image";
    Mp3 => "mp3", "mp3", "MP3", Audio, "MP3 audio";
    M4a => "m4a", "m4a", "M4A", Audio, "M4A (AAC) audio";
    Ogg => "ogg", "ogg", "OGG", Audio, "Ogg Vorbis audio";
    Opus => "opus", "opus", "Opus", Audio, "Opus audio";
    Flac => "flac", "flac", "FLAC", Audio, "FLAC lossless audio";
    Wav => "wav", "wav", "WAV", Audio, "WAV audio";
    Aiff => "aiff", "aiff", "AIFF", Audio, "AIFF audio";
    Wma => "wma", "wma", "WMA", Audio, "Windows Media audio";
    Mp4 => "mp4", "mp4", "MP4", Video, "MP4 video";
    Webm => "webm", "webm", "WebM", Video, "WebM video";
    Mkv => "mkv", "mkv", "MKV", Video, "Matroska video";
    Mov => "mov", "mov", "MOV", Video, "QuickTime video";
    Avi => "avi", "avi", "AVI", Video, "AVI video";
    Wmv => "wmv", "wmv", "WMV", Video, "Windows Media video";
    Mpeg => "mpeg", "mpg", "MPEG", Video, "MPEG video";
    Mts => "mts", "mts", "MTS", Video, "Camcorder (MPEG-TS) video";
    ThreeGp => "3gp", "3gp", "3GP", Video, "3GP phone video";
    Flv => "flv", "flv", "FLV", Video, "Flash video";
    Pdf => "pdf", "pdf", "PDF", Document, "PDF document";
    Docx => "docx", "docx", "DOCX", Document, "Word document";
    Odt => "odt", "odt", "ODT", Document, "OpenDocument text";
    Markdown => "markdown", "md", "Markdown", Document, "Markdown text";
    Html => "html", "html", "HTML", Document, "Web page";
    Txt => "txt", "txt", "Text", Document, "Plain text";
    Epub => "epub", "epub", "EPUB", Document, "EPUB e-book";
    Csv => "csv", "csv", "CSV", Table, "CSV table";
    Xlsx => "xlsx", "xlsx", "XLSX", Table, "Excel workbook";
    Xls => "xls", "xls", "XLS", Table, "Excel 97-2003 workbook";
    Ods => "ods", "ods", "ODS", Table, "OpenDocument spreadsheet";
}

impl Format {
    /// Looks a format up by its [`Format::id`].
    pub fn from_id(id: &str) -> Option<Format> {
        Format::ALL.iter().copied().find(|f| f.id() == id)
    }

    /// Guesses a format from a file extension (case-insensitive, no dot).
    pub fn from_extension(ext: &str) -> Option<Format> {
        let ext = ext.to_ascii_lowercase();
        let found = match ext.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => Format::Jpeg,
            "tif" | "tiff" => Format::Tiff,
            "heic" | "heif" => Format::Heic,
            "md" | "markdown" | "mdown" | "mkd" => Format::Markdown,
            "htm" | "html" | "xhtml" => Format::Html,
            "txt" | "text" => Format::Txt,
            "csv" | "tsv" => Format::Csv,
            "m4a" | "aac" => Format::M4a,
            "oga" | "ogg" => Format::Ogg,
            "m4v" | "mp4" => Format::Mp4,
            "aif" | "aifc" | "aiff" => Format::Aiff,
            "mpg" | "mpeg" | "m2v" | "vob" => Format::Mpeg,
            "mts" | "m2ts" | "ts" => Format::Mts,
            "3gp" | "3g2" => Format::ThreeGp,
            other => return Format::ALL.iter().copied().find(|f| f.extension() == other),
        };
        Some(found)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_are_unique() {
        for f in Format::ALL {
            assert_eq!(Format::from_id(f.id()), Some(*f));
        }
        let mut ids: Vec<_> = Format::ALL.iter().map(|f| f.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Format::ALL.len());
    }

    #[test]
    fn extensions_map_back() {
        for f in Format::ALL {
            assert_eq!(Format::from_extension(f.extension()), Some(*f), "{f:?}");
        }
        assert_eq!(Format::from_extension("JPG"), Some(Format::Jpeg));
        assert_eq!(Format::from_extension("tsv"), Some(Format::Csv));
        assert_eq!(Format::from_extension("exe"), None);
        assert_eq!(Format::from_extension("M2TS"), Some(Format::Mts));
        assert_eq!(Format::from_extension("aif"), Some(Format::Aiff));
        assert_eq!(Format::from_extension("3g2"), Some(Format::ThreeGp));
    }
}
