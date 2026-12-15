//! Preferences reach the sandboxed worker: quality, and whether location
//! data is removed. Also where "next to the original" is for a link.

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};

use common::{engine, fixture, sample_png, try_sh};
use convertino_core::{CancelToken, Format, Options, Quality, Request};
use image::{ImageDecoder, ImageEncoder};

fn convert(input: &Path, to: Format, folder: Option<&Path>, options: Options) -> PathBuf {
    let req = Request {
        input: input.to_owned(),
        to,
        folder: folder.map(Path::to_owned),
        replace: false,
        options,
    };
    engine()
        .convert(&req, &mut |_| {}, &CancelToken::new())
        .unwrap()
        .output
}

const KEEP: Options = Options {
    quality: Quality::Balanced,
    keep_location: true,
};

/// A JPEG photo whose EXIF holds a GPS folder (tag 0x8825).
fn gps_photo(dir: &Path) -> PathBuf {
    let mut t = b"II*\0".to_vec();
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&0x8825u16.to_le_bytes());
    t.extend_from_slice(&4u16.to_le_bytes());
    t.extend_from_slice(&1u32.to_le_bytes());
    t.extend_from_slice(&26u32.to_le_bytes());
    t.extend_from_slice(&0u32.to_le_bytes());
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&0x0001u16.to_le_bytes());
    t.extend_from_slice(&2u16.to_le_bytes());
    t.extend_from_slice(&2u32.to_le_bytes());
    t.extend_from_slice(&[b'N', 0, 0, 0]);
    t.extend_from_slice(&0u32.to_le_bytes());
    let img = image::RgbImage::from_fn(8, 8, |x, y| image::Rgb([x as u8 * 30, y as u8 * 30, 99]));
    let mut data = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90);
    enc.set_exif_metadata(t).unwrap();
    enc.write_image(img.as_raw(), 8, 8, image::ExtendedColorType::Rgb8)
        .unwrap();
    let p = dir.join("beach.jpg");
    std::fs::write(&p, data).unwrap();
    p
}

fn exif_of(path: &Path) -> Option<Vec<u8>> {
    image::ImageReader::open(path)
        .unwrap()
        .with_guessed_format()
        .unwrap()
        .into_decoder()
        .unwrap()
        .exif_metadata()
        .unwrap()
}

fn has_gps(exif: &[u8]) -> bool {
    exif.windows(2).any(|w| w == 0x8825u16.to_le_bytes())
}

#[test]
fn photo_location_follows_the_preference() {
    let dir = tempfile::tempdir().unwrap();
    let src = gps_photo(dir.path());
    assert!(exif_of(&src).is_some_and(|e| has_gps(&e)), "fixture");
    for to in [Format::Png, Format::Jpeg, Format::Webp, Format::Avif] {
        if to == Format::Jpeg {
            // JPEG to JPEG is not offered; go through PNG with EXIF kept.
            let png = convert(&src, Format::Png, None, KEEP);
            let out = convert(&png, Format::Jpeg, None, Options::default());
            assert_eq!(exif_of(&out), None, "PNG -> JPEG, removed");
            let out = convert(&png, Format::Jpeg, None, KEEP);
            assert!(
                exif_of(&out).is_some_and(|e| has_gps(&e)),
                "PNG -> JPEG, kept"
            );
            continue;
        }
        let out = convert(&src, to, None, Options::default());
        if to != Format::Avif {
            assert_eq!(exif_of(&out), None, "{to:?}: removed by default");
        }
        let raw = std::fs::read(&out).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"Exif\0\0"), "{to:?}");
        let kept = convert(&src, to, None, KEEP);
        let raw = std::fs::read(&kept).unwrap();
        assert!(
            raw.windows(2).any(|w| w == 0x8825u16.to_le_bytes()),
            "{to:?}: kept on request"
        );
    }
    // Into a PDF, the JPEG data goes in whole, but without its EXIF.
    let pdf = convert(&src, Format::Pdf, None, Options::default());
    let raw = std::fs::read(&pdf).unwrap();
    assert!(!raw.windows(6).any(|w| w == b"Exif\0\0"), "PDF");
}

/// JPEG XL follows the same rule: a photo's GPS position is dropped by
/// default and kept only on request. The fixture is a JPEG with a GPS
/// folder, recompressed losslessly by cjxl, which keeps its EXIF box.
#[test]
fn jpeg_xl_location_follows_the_preference() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("beach.jxl");
    std::fs::copy(fixture("gps.jxl"), &src).unwrap();
    for to in [Format::Png, Format::Jpeg, Format::Webp] {
        let out = convert(&src, to, None, Options::default());
        let raw = std::fs::read(&out).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"Exif\0\0"), "{to:?}: removed");
        assert_eq!(exif_of(&out), None, "{to:?}: removed by default");
        let kept = convert(&src, to, None, KEEP);
        assert!(
            exif_of(&kept).is_some_and(|e| has_gps(&e)),
            "{to:?}: kept on request"
        );
    }
}

fn ffprobe_tags(path: &Path) -> String {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format_tags:stream_tags",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn video_location_follows_the_preference() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("walk.mov");
    let made = try_sh(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=d=1:s=64x64:r=10",
            "-metadata",
            "location=+52.3700+004.8900/",
            "-metadata",
            "title=Canal walk",
            "-c:v",
            "mpeg4",
            src.to_str().unwrap(),
        ],
    );
    if !made {
        eprintln!("skipped: ffmpeg can't make the sample");
        return;
    }
    assert!(ffprobe_tags(&src).contains("+52.3700"), "fixture");
    for to in [Format::Mkv, Format::Mp4] {
        let out = convert(&src, to, None, Options::default());
        let tags = ffprobe_tags(&out);
        assert!(!tags.contains("+52.3700"), "{to:?}: removed: {tags}");
        assert!(tags.contains("Canal walk"), "{to:?}: title kept: {tags}");
        let kept = convert(&src, to, None, KEEP);
        assert!(ffprobe_tags(&kept).contains("+52.3700"), "{to:?}: kept");
    }
}

#[test]
fn quality_reaches_the_worker() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("noise.png");
    image::RgbImage::from_fn(128, 128, |x, y| {
        image::Rgb([
            (x * 7 % 251) as u8,
            (y * 13 % 241) as u8,
            ((x ^ y) * 3) as u8,
        ])
    })
    .save(&png)
    .unwrap();
    let size = |quality| {
        let out = tempfile::tempdir_in(dir.path()).unwrap();
        let o = Options {
            quality,
            keep_location: false,
        };
        let f = convert(&png, Format::Jpeg, Some(out.path()), o);
        std::fs::metadata(f).unwrap().len()
    };
    let (s, b, x) = (
        size(Quality::Smaller),
        size(Quality::Balanced),
        size(Quality::Best),
    );
    assert!(s < b && b < x, "{s} < {b} < {x}");
}

#[test]
fn next_to_the_original_means_next_to_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("Pictures");
    let desk = dir.path().join("Desktop");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::create_dir_all(&desk).unwrap();
    let target = sample_png(&real, "holiday.png");
    let link = desk.join("trip.png");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let out = convert(&link, Format::Jpeg, None, Options::default());
    assert_eq!(out, desk.join("trip.jpg"));
    assert!(out.is_file());
    assert!(!real.join("trip.jpg").exists() && !real.join("holiday.jpg").exists());
}
