//! Helper programs that some conversions need, and finding them.
//!
//! Tools are only looked up in system directories, because the sandbox only
//! exposes `/usr` (and `/app` inside Flatpak). A tool in a home folder would
//! be found here but be missing inside the sandbox.

use std::path::{Path, PathBuf};

/// An external program used for some conversions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    /// FFmpeg, for audio and video.
    Ffmpeg,
    /// FFprobe, ships with FFmpeg, for reading media details.
    Ffprobe,
    /// Pandoc, for Markdown, HTML and documents.
    Pandoc,
    /// LibreOffice in headless mode, for office documents and PDF export.
    LibreOffice,
    /// Poppler's `pdftoppm`, for PDF pages to pictures.
    Pdftoppm,
    /// Poppler's `pdftohtml`, for PDF text and pictures.
    Pdftohtml,
    /// libheif's `heif-convert`, for HEIC and AVIF photos.
    HeifConvert,
}

impl Tool {
    /// Every tool.
    pub const ALL: &'static [Tool] = &[
        Tool::Ffmpeg,
        Tool::Ffprobe,
        Tool::Pandoc,
        Tool::LibreOffice,
        Tool::Pdftoppm,
        Tool::Pdftohtml,
        Tool::HeifConvert,
    ];

    /// Executable names to look for, in order of preference.
    pub fn executables(self) -> &'static [&'static str] {
        match self {
            Tool::Ffmpeg => &["ffmpeg"],
            Tool::Ffprobe => &["ffprobe"],
            Tool::Pandoc => &["pandoc"],
            Tool::LibreOffice => &["soffice", "libreoffice"],
            Tool::Pdftoppm => &["pdftoppm"],
            Tool::Pdftohtml => &["pdftohtml"],
            Tool::HeifConvert => &["heif-convert", "heif-dec"],
        }
    }

    /// The name people install, used in messages.
    pub fn package_name(self) -> &'static str {
        match self {
            Tool::Ffmpeg | Tool::Ffprobe => "FFmpeg",
            Tool::Pandoc => "Pandoc",
            Tool::LibreOffice => "LibreOffice",
            Tool::Pdftoppm | Tool::Pdftohtml => "Poppler utilities (poppler-utils)",
            Tool::HeifConvert => "libheif tools (libheif-tools)",
        }
    }
}

/// Directories searched for tools, inside and outside the sandbox.
/// `/app/office/bin` is the LibreOffice Flatpak extension (spec 9.7).
pub const TOOL_DIRS: &[&str] = &["/app/bin", "/app/office/bin", "/usr/local/bin", "/usr/bin"];

/// Finds the first existing executable for `tool` in `dirs`.
pub fn find_in(tool: Tool, dirs: &[&str]) -> Option<PathBuf> {
    dirs.iter().find_map(|dir| {
        tool.executables()
            .iter()
            .map(|exe| Path::new(dir).join(exe))
            .find(|p| is_executable(p))
    })
}

/// Finds `tool` in the standard [`TOOL_DIRS`].
pub fn find(tool: Tool) -> Option<PathBuf> {
    find_in(tool, TOOL_DIRS)
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Which tools are installed, looked up once.
#[derive(Debug, Clone, Default)]
pub struct ToolSet {
    found: Vec<Tool>,
}

impl ToolSet {
    /// Looks up every tool in [`TOOL_DIRS`].
    pub fn detect() -> Self {
        ToolSet {
            found: Tool::ALL
                .iter()
                .copied()
                .filter(|t| find(*t).is_some())
                .collect(),
        }
    }

    /// A tool set with exactly these tools, for tests and previews.
    pub fn with(tools: &[Tool]) -> Self {
        ToolSet {
            found: tools.to_vec(),
        }
    }

    /// Whether `tool` is installed.
    pub fn has(&self, tool: Tool) -> bool {
        self.found.contains(&tool)
    }

    /// The first tool in `needed` that is missing, if any.
    pub fn first_missing(&self, needed: &[Tool]) -> Option<Tool> {
        needed.iter().copied().find(|t| !self.has(*t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_executables() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap().to_owned();
        assert_eq!(find_in(Tool::Pandoc, &[&d]), None);
        let p = dir.path().join("pandoc");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        assert_eq!(find_in(Tool::Pandoc, &[&d]), None, "not executable yet");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_in(Tool::Pandoc, &[&d]), Some(p));
    }

    #[test]
    fn tool_set_reports_missing() {
        let set = ToolSet::with(&[Tool::Ffmpeg]);
        assert_eq!(
            set.first_missing(&[Tool::Ffmpeg, Tool::Ffprobe]),
            Some(Tool::Ffprobe)
        );
        assert_eq!(set.first_missing(&[Tool::Ffmpeg]), None);
    }
}
