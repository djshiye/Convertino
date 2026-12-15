//! Per-conversion choices from Preferences: quality and location data.
//!
//! They travel from the app to the sandboxed worker as command-line
//! options (see [`Options::worker_args`] and `worker::cli`).

use std::ffi::OsString;

/// The quality preset for pictures and video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    /// Smaller files.
    Smaller,
    /// A balance (default).
    #[default]
    Balanced,
    /// Best quality.
    Best,
}

impl Quality {
    /// Stable identifier, used on the worker command line and in settings.
    pub fn id(self) -> &'static str {
        match self {
            Quality::Smaller => "smaller",
            Quality::Balanced => "balanced",
            Quality::Best => "best",
        }
    }

    /// Looks a preset up by its [`Quality::id`].
    pub fn from_id(id: &str) -> Option<Quality> {
        [Quality::Smaller, Quality::Balanced, Quality::Best]
            .into_iter()
            .find(|q| q.id() == id)
    }

    /// Lossy picture quality on a 0-100 scale (JPEG, and JPEG pages in PDF).
    pub fn jpeg(self) -> u8 {
        match self {
            Quality::Smaller => 80,
            Quality::Balanced => 92,
            Quality::Best => 97,
        }
    }

    /// Lossy WebP quality, 0-100.
    pub fn webp(self) -> f32 {
        match self {
            Quality::Smaller => 75.0,
            Quality::Balanced => 88.0,
            Quality::Best => 95.0,
        }
    }

    /// AVIF quality, 0-100.
    pub fn avif(self) -> u8 {
        match self {
            Quality::Smaller => 65,
            Quality::Balanced => 82,
            Quality::Best => 92,
        }
    }

    /// H.264 constant rate factor: lower is better.
    pub fn x264_crf(self) -> &'static str {
        match self {
            Quality::Smaller => "26",
            Quality::Balanced => "20",
            Quality::Best => "16",
        }
    }

    /// VP9 constant rate factor: lower is better.
    pub fn vp9_crf(self) -> &'static str {
        match self {
            Quality::Smaller => "38",
            Quality::Balanced => "32",
            Quality::Best => "24",
        }
    }

    /// VP8 quality and bit-rate ceiling.
    pub fn vp8(self) -> (&'static str, &'static str) {
        match self {
            Quality::Smaller => ("20", "1M"),
            Quality::Balanced => ("10", "2M"),
            Quality::Best => ("6", "4M"),
        }
    }

    /// OpenH264 bit rate (it has no quality mode).
    pub fn openh264_rate(self) -> &'static str {
        match self {
            Quality::Smaller => "4M",
            Quality::Balanced => "8M",
            Quality::Best => "16M",
        }
    }
}

/// The choices one conversion is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Quality preset for pictures and video.
    pub quality: Quality,
    /// Keep location data (GPS) where the target format can hold it.
    /// Off by default: Preferences' "Remove location" is on.
    pub keep_location: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            quality: Quality::Balanced,
            keep_location: false,
        }
    }
}

/// Worker option that carries [`Options::quality`].
pub const QUALITY_FLAG: &str = "--quality";
/// Worker option that turns [`Options::keep_location`] on.
pub const KEEP_LOCATION_FLAG: &str = "--keep-location";

impl Options {
    /// The worker command-line options for these choices.
    pub fn worker_args(&self) -> Vec<OsString> {
        let mut a = vec![OsString::from(format!(
            "{QUALITY_FLAG}={}",
            self.quality.id()
        ))];
        if self.keep_location {
            a.push(KEEP_LOCATION_FLAG.into());
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for q in [Quality::Smaller, Quality::Balanced, Quality::Best] {
            assert_eq!(Quality::from_id(q.id()), Some(q));
        }
        assert_eq!(Quality::from_id("ultra"), None);
    }

    #[test]
    fn presets_are_ordered() {
        let [s, b, x] = [Quality::Smaller, Quality::Balanced, Quality::Best];
        assert!(s.jpeg() < b.jpeg() && b.jpeg() < x.jpeg());
        assert!(s.webp() < b.webp() && b.webp() < x.webp());
        assert!(s.avif() < b.avif() && b.avif() < x.avif());
        let crf = |v: &str| v.parse::<u8>().unwrap();
        assert!(crf(s.x264_crf()) > crf(b.x264_crf()) && crf(b.x264_crf()) > crf(x.x264_crf()));
        assert!(crf(s.vp9_crf()) > crf(b.vp9_crf()) && crf(b.vp9_crf()) > crf(x.vp9_crf()));
        // Balanced is what Convertino always used, so defaults don't change.
        assert_eq!((b.jpeg(), b.avif(), b.x264_crf()), (92, 82, "20"));
    }

    #[test]
    fn worker_args() {
        assert_eq!(
            Options::default().worker_args(),
            vec![OsString::from("--quality=balanced")]
        );
        let keep = Options {
            quality: Quality::Best,
            keep_location: true,
        };
        assert_eq!(
            keep.worker_args(),
            vec![
                OsString::from("--quality=best"),
                OsString::from("--keep-location")
            ]
        );
    }
}
