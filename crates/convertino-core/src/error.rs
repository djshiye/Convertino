//! Typed errors with plain-language wording (design spec section 8).

use crate::format::Format;
use crate::tools::Tool;

/// Why a conversion could not be done.
///
/// Each error has a short [`title`](ConvertError::title) without the file
/// name, and a [`body`](ConvertError::body) of one or two sentences that says
/// what to do. Neither ever contains a path, an exit code or a tool's
/// command name.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
#[error("{}", self.title())]
pub enum ConvertError {
    /// A folder was given instead of a file.
    Folder,
    /// The path is not a regular file (a device, a socket...).
    NotAFile,
    /// The file has no content.
    EmptyFile,
    /// The content is not a format Convertino knows.
    UnknownFormat,
    /// No route exists between the two formats.
    Unsupported {
        /// Source format.
        from: Format,
        /// Requested format.
        to: Format,
    },
    /// The file could not be read as the format it claims to be.
    Damaged(Format),
    /// The file is bigger than Convertino will safely open.
    TooLarge,
    /// The conversion needed more memory than allowed.
    OutOfMemory,
    /// A helper program needed for this conversion is not installed.
    MissingTool(Tool),
    /// No sandbox backend works (Flatpak, Bubblewrap or Landlock), so
    /// nothing is run.
    SandboxUnavailable,
    /// The output folder cannot be written to.
    FolderNotWritable,
    /// The person cancelled the conversion.
    Cancelled,
    /// The conversion took longer than its time limit.
    TimedOut,
    /// Sound was asked for, but the video has no sound.
    NoAudio,
    /// Text was asked for, but the PDF has no text layer.
    NoText,
    /// No fonts are installed, so documents can't be laid out as PDF.
    NoFonts,
    /// The converter ran but produced nothing usable.
    Failed,
    /// Reading or writing failed for a reason outside Convertino's control.
    Io(std::io::ErrorKind),
}

impl ConvertError {
    /// A short title, never containing the file name.
    pub fn title(&self) -> String {
        use std::io::ErrorKind as K;
        match self {
            ConvertError::Folder => "Folders can't be converted".into(),
            ConvertError::NotAFile | ConvertError::UnknownFormat => {
                "Can't convert this kind of file".into()
            }
            ConvertError::EmptyFile => "This file is empty".into(),
            ConvertError::Unsupported { to, .. } => format!("Can't convert to {}", to.label()),
            ConvertError::Damaged(_) => "This file looks damaged".into(),
            ConvertError::TooLarge => "This file is too large".into(),
            ConvertError::OutOfMemory => "Not enough memory".into(),
            ConvertError::MissingTool(Tool::LibreOffice) => {
                "Document support isn't installed".into()
            }
            ConvertError::MissingTool(_) | ConvertError::SandboxUnavailable => {
                "A part of Convertino is missing".into()
            }
            ConvertError::FolderNotWritable => "Can't save in this folder".into(),
            ConvertError::Cancelled => "Conversion cancelled".into(),
            ConvertError::TimedOut => "Conversion took too long".into(),
            ConvertError::NoAudio => "This video has no sound".into(),
            ConvertError::NoText => "This PDF has no text".into(),
            ConvertError::NoFonts => "No fonts found".into(),
            ConvertError::Failed => "Couldn't convert".into(),
            ConvertError::Io(K::NotFound) => "The file was moved or deleted".into(),
            ConvertError::Io(K::StorageFull | K::QuotaExceeded) => "Not enough space".into(),
            ConvertError::Io(K::PermissionDenied) => {
                "Convertino isn't allowed to open this file".into()
            }
            ConvertError::Io(_) => "Couldn't convert".into(),
        }
    }

    /// One or two sentences saying what happened and what to do. `name` is
    /// the file's name (not its path), shown where it helps.
    pub fn body(&self, name: &str) -> String {
        use std::io::ErrorKind as K;
        match self {
            ConvertError::Folder => "Open the folder and drop the files inside.".into(),
            ConvertError::NotAFile | ConvertError::UnknownFormat => {
                "Convertino works with images, audio, video, PDF, Word, Markdown and spreadsheets."
                    .into()
            }
            ConvertError::EmptyFile => format!("There's nothing in {name} to convert."),
            ConvertError::Unsupported { from, to } => format!(
                "A {} can't become {}. Pick another format.",
                from.description(),
                to.label()
            ),
            ConvertError::Damaged(_) => {
                format!("{name} may be incomplete. Try downloading or copying it again.")
            }
            ConvertError::TooLarge => {
                "Images over 250 megapixels and documents over 2 GB can't be converted.".into()
            }
            ConvertError::OutOfMemory => {
                "This file needs more memory than Convertino may use. Try a smaller file.".into()
            }
            ConvertError::MissingTool(Tool::LibreOffice) => {
                "Install LibreOffice from Software, then try again.".into()
            }
            ConvertError::MissingTool(t) => {
                format!(
                    "Install {} from Software, then try again.",
                    t.package_name()
                )
            }
            ConvertError::SandboxUnavailable => {
                "Install the \"bubblewrap\" package, or use the Flatpak version, then try again."
                    .into()
            }
            ConvertError::FolderNotWritable => "Choose another place to save.".into(),
            ConvertError::Cancelled => "Nothing was saved.".into(),
            ConvertError::TimedOut => "It was stopped after 10 minutes. Try a smaller file.".into(),
            ConvertError::NoAudio => format!("There's no sound in {name} to save."),
            ConvertError::NoText => {
                "It looks like a scan. Use a text-recognition app first, or convert it to PNG."
                    .into()
            }
            ConvertError::NoFonts => "Install a font package from Software, then try again.".into(),
            ConvertError::Failed => {
                format!("{name} uses something Convertino can't handle yet. Try another format.")
            }
            ConvertError::Io(K::NotFound) => format!("Drop {name} again from its new place."),
            ConvertError::Io(K::StorageFull | K::QuotaExceeded) => {
                "Free up some space, or choose another folder in Preferences.".into()
            }
            ConvertError::Io(K::PermissionDenied) => {
                format!("Check that you can open {name}, then try again.")
            }
            ConvertError::Io(_) => {
                format!("Something went wrong while reading or saving {name}.")
            }
        }
    }

    /// A short technical label for the Details view and logs. It names the
    /// error kind only: no paths, no file content.
    pub fn details(&self) -> String {
        format!("{self:?}")
    }
}

impl From<std::io::Error> for ConvertError {
    fn from(e: std::io::Error) -> Self {
        ConvertError::Io(e.kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wording_is_plain_and_path_free() {
        let all = [
            ConvertError::Folder,
            ConvertError::NotAFile,
            ConvertError::EmptyFile,
            ConvertError::UnknownFormat,
            ConvertError::Unsupported {
                from: Format::Mp3,
                to: Format::Pdf,
            },
            ConvertError::Damaged(Format::Png),
            ConvertError::TooLarge,
            ConvertError::OutOfMemory,
            ConvertError::MissingTool(Tool::Ffmpeg),
            ConvertError::MissingTool(Tool::LibreOffice),
            ConvertError::SandboxUnavailable,
            ConvertError::FolderNotWritable,
            ConvertError::Cancelled,
            ConvertError::TimedOut,
            ConvertError::NoAudio,
            ConvertError::NoText,
            ConvertError::NoFonts,
            ConvertError::Failed,
            ConvertError::Io(std::io::ErrorKind::NotFound),
            ConvertError::Io(std::io::ErrorKind::StorageFull),
            ConvertError::Io(std::io::ErrorKind::PermissionDenied),
            ConvertError::Io(std::io::ErrorKind::Other),
        ];
        for e in all {
            let title = e.title();
            let body = e.body("holiday.heic");
            assert!(!title.ends_with('.'), "{title}");
            assert!(
                !title.contains("holiday"),
                "titles never hold the name: {title}"
            );
            assert!(body.ends_with('.'), "{body}");
            assert!(
                title.chars().next().is_some_and(char::is_uppercase),
                "{title}"
            );
            let starts_ok =
                body.starts_with("holiday") || body.chars().next().is_some_and(char::is_uppercase);
            assert!(starts_ok, "{body}");
            for text in [&title, &body] {
                for jargon in ["exit", "errno", "stderr", "ffmpeg", "pandoc", "panic", "/"] {
                    assert!(!text.contains(jargon), "{text}");
                }
            }
            assert!(body.len() < 120, "fits three lines: {body}");
            assert_eq!(e.to_string(), title);
        }
    }
}
