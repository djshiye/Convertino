//! Previews made in the sandbox (design spec 5.6), checked strictly here.
//!
//! The worker sends raw RGBA8 pixels after a fixed header, so the app never
//! decodes untrusted bytes: it only checks sizes and copies pixels.

use crate::format::{Family, Format};
use crate::worker::thumbnail::MAX_SIDE;

/// A preview picture: `width × height` RGBA8 pixels, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// Width in pixels, 1 to 256.
    pub width: u32,
    /// Height in pixels, 1 to 256.
    pub height: u32,
    /// Exactly `width × height × 4` bytes.
    pub rgba: Vec<u8>,
}

/// Largest valid message from the worker.
pub const MAX_WIRE_BYTES: usize = 8 + (MAX_SIDE as usize) * (MAX_SIDE as usize) * 4;

impl Preview {
    /// Parses the worker's message. Anything but a header with both sides
    /// from 1 to 256 followed by exactly the right number of bytes is refused.
    pub fn from_wire(bytes: &[u8]) -> Option<Preview> {
        let (head, rgba) = bytes.split_at_checked(8)?;
        let word = |i: usize| -> Option<u32> {
            Some(u32::from_le_bytes(head.get(i..i + 4)?.try_into().ok()?))
        };
        let (width, height) = (word(0)?, word(4)?);
        let ok_side = |s: u32| (1..=MAX_SIDE).contains(&s);
        if !ok_side(width) || !ok_side(height) {
            return None;
        }
        let expected = (width as usize) * (height as usize) * 4;
        (rgba.len() == expected).then(|| Preview {
            width,
            height,
            rgba: rgba.to_vec(),
        })
    }
}

/// Whether files of format `f` get a preview: pictures, video, audio (its
/// cover art) and PDF. Documents and sheets keep their icon.
pub fn previewable(f: Format) -> bool {
    matches!(f.family(), Family::Image | Family::Video | Family::Audio) || f == Format::Pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(w: u32, h: u32, n: usize) -> Vec<u8> {
        let mut v = w.to_le_bytes().to_vec();
        v.extend_from_slice(&h.to_le_bytes());
        v.resize(8 + n, 9);
        v
    }

    #[test]
    fn accepts_only_exact_messages() {
        let p = Preview::from_wire(&wire(2, 3, 24)).unwrap();
        assert_eq!((p.width, p.height, p.rgba.len()), (2, 3, 24));
        assert!(Preview::from_wire(&wire(256, 256, 256 * 256 * 4)).is_some());
        for bad in [
            wire(2, 3, 23),
            wire(2, 3, 25),
            wire(0, 3, 0),
            wire(3, 0, 0),
            wire(257, 1, 257 * 4),
            wire(u32::MAX, u32::MAX, 16),
            vec![1, 0, 0],
            vec![],
        ] {
            assert_eq!(Preview::from_wire(&bad), None);
        }
        assert_eq!(MAX_WIRE_BYTES, 262_152);
    }

    #[test]
    fn previewable_formats() {
        assert!(previewable(Format::Jpeg));
        assert!(previewable(Format::Mp4));
        assert!(previewable(Format::Mp3));
        assert!(previewable(Format::Pdf));
        assert!(!previewable(Format::Docx));
        assert!(!previewable(Format::Csv));
        assert!(!previewable(Format::Markdown));
    }
}
