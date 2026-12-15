//! Previews (design spec 5.6, 14 item 16) and capability checks (only
//! offer what really works).

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{engine, sh, worker};
use convertino_core::{CancelToken, Capability, Engine, Format, Preview};

fn preview(e: &Engine, p: &Path) -> (Option<Preview>, Duration) {
    let t = Instant::now();
    let r = e.preview(p, &CancelToken::new());
    (r, t.elapsed())
}

fn check(p: &Preview) {
    assert!(p.width >= 1 && p.width <= 256 && p.height >= 1 && p.height <= 256);
    assert_eq!(p.rgba.len(), (p.width * p.height * 4) as usize);
}

/// A PNG header claiming 100000 × 100000 pixels.
fn bomb_png(path: &Path) {
    let mut ihdr = b"IHDR".to_vec();
    ihdr.extend_from_slice(&100_000u32.to_be_bytes());
    ihdr.extend_from_slice(&100_000u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let crc = crc32fast_like(&ihdr);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(&ihdr);
    png.extend_from_slice(&crc.to_be_bytes());
    // A little compressed data, so decoders get going.
    let mut idat = b"IDAT".to_vec();
    idat.extend_from_slice(&[0x78, 0x9c, 0x63, 0, 0, 0, 1, 0, 1]);
    png.extend_from_slice(&((idat.len() - 4) as u32).to_be_bytes());
    png.extend_from_slice(&idat);
    png.extend_from_slice(&crc32fast_like(&idat).to_be_bytes());
    std::fs::write(path, png).unwrap();
}

fn crc32fast_like(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for b in data {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

#[test]
fn a_normal_jpeg_gives_a_small_preview() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("photo.jpg");
    image::RgbImage::from_fn(1200, 800, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    })
    .save(&p)
    .unwrap();
    let (r, took) = preview(&engine(), &p);
    let r = r.expect("a preview");
    check(&r);
    assert_eq!((r.width, r.height), (256, 171));
    eprintln!("12 MP-ish preview took {took:?}");
}

#[test]
fn hostile_files_give_no_preview_quickly() {
    let dir = tempfile::tempdir().unwrap();
    let bomb = dir.path().join("bomb.png");
    bomb_png(&bomb);
    let truncated = dir.path().join("cut.jpg");
    let full = dir.path().join("full.jpg");
    image::RgbImage::from_pixel(400, 300, image::Rgb([10, 200, 30]))
        .save(&full)
        .unwrap();
    let bytes = std::fs::read(&full).unwrap();
    std::fs::write(&truncated, &bytes[..bytes.len() / 3]).unwrap();
    let mp4 = dir.path().join("broken.mp4");
    let mut junk = b"\0\0\0\x18ftypisom\0\0\0\0isomiso2".to_vec();
    junk.extend_from_slice(b"\0\0\x10\0moov");
    junk.extend((0..4000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
    std::fs::write(&mp4, junk).unwrap();
    let e = engine();
    for p in [&bomb, &truncated, &mp4] {
        let (r, took) = preview(&e, p);
        // A truncated JPEG may still decode its top rows; if so, the
        // preview must be well formed. The bomb and the broken MP4 give none.
        if let Some(pv) = &r {
            assert_eq!(p, &truncated, "{p:?} gave a preview");
            check(pv);
        }
        assert!(took < Duration::from_secs(10), "{p:?} took {took:?}");
    }
    assert_eq!(preview(&e, &bomb).0, None);
    assert_eq!(preview(&e, &mp4).0, None);
}

#[test]
fn video_pdf_and_audio_previews() {
    let dir = tempfile::tempdir().unwrap();
    let p = |n: &str| dir.path().join(n);
    let s = |p: PathBuf| p.to_str().unwrap().to_owned();
    sh(
        "ffmpeg",
        &[
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:rate=10",
            "-t",
            "2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            &s(p("clip.mp4")),
        ],
    );
    image::RgbImage::from_pixel(300, 300, image::Rgb([200, 0, 0]))
        .save(p("cover.png"))
        .unwrap();
    sh(
        "ffmpeg",
        &[
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
            "-i",
            &s(p("cover.png")),
            "-map",
            "0",
            "-map",
            "1",
            "-c:a",
            "libmp3lame",
            "-c:v",
            "png",
            "-disposition:v",
            "attached_pic",
            &s(p("song.mp3")),
        ],
    );
    sh(
        "ffmpeg",
        &[
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
            &s(p("bare.mp3")),
        ],
    );
    let e = engine();
    let pdf = e
        .convert(
            &convertino_core::Request {
                input: p("cover.png"),
                to: Format::Pdf,
                folder: None,
                replace: false,
                options: Default::default(),
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap()
        .output;
    for (file, size) in [(p("clip.mp4"), (256, 144)), (p("song.mp3"), (256, 256))] {
        let r = preview(&e, &file).0.unwrap_or_else(|| panic!("{file:?}"));
        check(&r);
        assert_eq!((r.width, r.height), size, "{file:?}");
    }
    let r = preview(&e, &pdf).0.expect("a PDF preview");
    check(&r);
    assert_eq!(preview(&e, &p("bare.mp3")).0, None, "no cover, no preview");
    std::fs::write(p("doc.md"), "# Hi").unwrap();
    assert_eq!(
        preview(&e, &p("doc.md")).0,
        None,
        "documents keep their icon"
    );
}

#[test]
fn cancelled_previews_stop() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.png");
    image::RgbImage::new(50, 50).save(&p).unwrap();
    let c = CancelToken::new();
    c.cancel();
    assert_eq!(engine().preview(&p, &c), None);
}

#[test]
fn heic_is_hidden_when_its_decoder_is_missing() {
    let have_decoder = engine().probe_capabilities();
    let hidden = Engine::new(worker()).with_worker_env("LIBHEIF_PLUGIN_PATH", "/nonexistent");
    let caps = hidden.probe_capabilities();
    assert!(caps.failed.contains(&Capability::HeicDecode), "{caps:?}");
    assert!(
        hidden.targets(Format::Heic).is_empty(),
        "HEIC is not offered"
    );
    assert!(hidden.targets(Format::Avif).is_empty(), "nor AVIF");
    assert!(!hidden.targets(Format::Png).is_empty(), "PNG still is");
    let dir = tempfile::tempdir().unwrap();
    let heic = dir.path().join("x.heic");
    std::fs::write(&heic, include_bytes!("../src/worker/samples/tiny.heic")).unwrap();
    assert_eq!(hidden.preview(&heic, &CancelToken::new()), None);
    let err = hidden.convert(
        &convertino_core::Request {
            input: heic.clone(),
            to: Format::Jpeg,
            folder: None,
            replace: false,
            options: Default::default(),
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert!(matches!(
        err,
        Err(convertino_core::ConvertError::Unsupported { .. })
    ));
    // With the plugins, HEIC is offered (where they are installed).
    if have_decoder.passed.contains(&Capability::HeicDecode) {
        let normal = engine();
        normal.probe_capabilities();
        assert!(!normal.targets(Format::Heic).is_empty());
        assert!(normal.preview(&heic, &CancelToken::new()).is_some());
    } else {
        eprintln!("note: no HEVC decoder plugin here, so HEIC is never offered");
    }
}
