//! End-to-end tests: real sample files, every conversion the menu offers,
//! run through the real sandbox, with each result opened and checked.
//!
//! Needs bubblewrap, FFmpeg, Pandoc, LibreOffice, Poppler and libheif tools
//! (see README "Development"). Sample files are generated, not committed.

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use convertino_core::{CancelToken, ConvertError, Engine, Family, Format, Request, detect};

fn engine() -> Engine {
    Engine::new(PathBuf::from(env!("CARGO_BIN_EXE_convertino-worker")))
}

const MARKER: &str = "Hello Convertino";

fn sh(program: &str, args: &[&str]) {
    let ok = Command::new(program)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    assert!(ok, "fixture step failed: {program} {args:?}");
}

/// Writes one sample file per source format into `dir`.
fn make_fixtures(dir: &Path) -> Vec<(Format, PathBuf)> {
    let p = |name: &str| dir.join(name);
    let s = |p: &Path| p.to_str().unwrap().to_owned();
    let mut out = Vec::new();

    // Pictures: a gradient with transparency.
    let img = image::RgbaImage::from_fn(96, 64, |x, y| {
        image::Rgba([
            (x * 2) as u8,
            (y * 3) as u8,
            128,
            if x < 8 { 0 } else { 255 },
        ])
    });
    let dynimg = image::DynamicImage::ImageRgba8(img);
    // An animated GIF: ten frames of 100 ms, one second in all.
    {
        let file = std::fs::File::create(p("anim.gif")).unwrap();
        let mut enc = image::codecs::gif::GifEncoder::new(file);
        enc.set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for i in 0..10u8 {
            let frame = image::RgbaImage::from_pixel(32, 32, image::Rgba([i * 25, 80, 160, 255]));
            enc.encode_frame(image::Frame::from_parts(
                frame,
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
        }
    }
    out.push((Format::Gif, p("anim.gif")));
    for (f, name) in [
        (Format::Png, "picture.png"),
        (Format::Bmp, "picture.bmp"),
        (Format::Tiff, "picture.tiff"),
        (Format::Ico, "picture.ico"),
        (Format::Webp, "picture.webp"),
    ] {
        dynimg.save(p(name)).unwrap();
        out.push((f, p(name)));
    }
    image::DynamicImage::ImageRgb8(dynimg.to_rgb8())
        .save(p("photo.jpg"))
        .unwrap();
    out.push((Format::Jpeg, p("photo.jpg")));
    sh(
        "heif-enc",
        &["-q", "80", &s(&p("photo.jpg")), "-o", &s(&p("photo.heic"))],
    );
    out.push((Format::Heic, p("photo.heic")));
    sh(
        "heif-enc",
        &["-A", &s(&p("photo.jpg")), "-o", &s(&p("photo.avif"))],
    );
    out.push((Format::Avif, p("photo.avif")));
    std::fs::write(
        p("drawing.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#3584e4"/><image href="/etc/passwd" width="1" height="1"/></svg>"##,
    )
    .unwrap();
    out.push((Format::Svg, p("drawing.svg")));

    // Media: one second of colour bars and a tone.
    let ff = |args: &[&str], name: &str| {
        let mut a = vec!["-loglevel", "error", "-y"];
        a.extend_from_slice(args);
        let path = s(&p(name));
        a.push(&path);
        sh("ffmpeg", &a);
    };
    let av = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x120:rate=15",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440",
        "-t",
        "1",
    ];
    let tone = [
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100",
        "-t",
        "1",
    ];
    for (f, name, extra) in [
        (
            Format::Mp4,
            "clip.mp4",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"][..],
        ),
        (
            Format::Webm,
            "clip.webm",
            &[
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "realtime",
                "-c:a",
                "libopus",
            ][..],
        ),
        (
            Format::Mkv,
            "clip.mkv",
            &["-c:v", "libx264", "-c:a", "flac"][..],
        ),
        (
            Format::Mov,
            "clip.mov",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"][..],
        ),
        (
            Format::Avi,
            "clip.avi",
            &["-c:v", "mpeg4", "-c:a", "mp3"][..],
        ),
    ] {
        let mut a = av.to_vec();
        a.extend_from_slice(extra);
        ff(&a, name);
        out.push((f, p(name)));
    }
    for (f, name) in [
        (Format::Mp3, "tone.mp3"),
        (Format::M4a, "tone.m4a"),
        (Format::Ogg, "tone.ogg"),
        (Format::Opus, "tone.opus"),
        (Format::Flac, "tone.flac"),
        (Format::Wav, "tone.wav"),
    ] {
        ff(&tone, name);
        out.push((f, p(name)));
    }

    // Documents.
    let md =
        format!("# {MARKER}\n\nZoë met **Łukasz** in Zürich.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
    std::fs::write(p("notes.md"), &md).unwrap();
    out.push((Format::Markdown, p("notes.md")));
    std::fs::write(p("page.html"), format!("<!DOCTYPE html><html><head><title>t</title></head><body><h1>{MARKER}</h1><p>Zoë</p></body></html>")).unwrap();
    out.push((Format::Html, p("page.html")));
    std::fs::write(p("plain.txt"), format!("{MARKER}\nZoë\n")).unwrap();
    out.push((Format::Txt, p("plain.txt")));
    sh("pandoc", &[&s(&p("notes.md")), "-o", &s(&p("report.docx"))]);
    out.push((Format::Docx, p("report.docx")));
    sh("pandoc", &[&s(&p("notes.md")), "-o", &s(&p("report.odt"))]);
    out.push((Format::Odt, p("report.odt")));
    let lo_dir = s(dir);
    let profile = format!("-env:UserInstallation=file://{}/lo-profile", lo_dir);
    sh(
        "soffice",
        &[
            "--headless",
            &profile,
            "--convert-to",
            "pdf",
            "--outdir",
            &lo_dir,
            &s(&p("report.odt")),
        ],
    );
    out.push((Format::Pdf, p("report.pdf")));

    // Tables: unicode, a quoted comma, a leading-zero code, two sheets in the workbook.
    std::fs::write(
        p("people.csv"),
        "name,city,code,amount\nZoë,\"Paris, FR\",007,12.5\nBob,Łódź,42,3\n",
    )
    .unwrap();
    out.push((Format::Csv, p("people.csv")));
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet().set_name("People").unwrap();
    ws.write_string(0, 0, "name").unwrap();
    ws.write_string(0, 1, "amount").unwrap();
    ws.write_string(1, 0, "Zoë").unwrap();
    ws.write_number(1, 1, 12.5).unwrap();
    let ws2 = wb.add_worksheet().set_name("Totals").unwrap();
    ws2.write_string(0, 0, "total").unwrap();
    ws2.write_number(1, 0, 12.5).unwrap();
    wb.save(p("book.xlsx")).unwrap();
    out.push((Format::Xlsx, p("book.xlsx")));
    sh(
        "soffice",
        &[
            "--headless",
            &profile,
            "--convert-to",
            "ods",
            "--outdir",
            &lo_dir,
            &s(&p("book.xlsx")),
        ],
    );
    out.push((Format::Ods, p("book.ods")));
    sh(
        "soffice",
        &[
            "--headless",
            &profile,
            "--convert-to",
            "xls",
            "--outdir",
            &lo_dir,
            &s(&p("book.xlsx")),
        ],
    );
    out.push((Format::Xls, p("book.xls")));
    out
}

fn tool_output(program: &str, args: &[&str]) -> String {
    let o = Command::new(program).args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn duration(path: &Path) -> f64 {
    tool_output(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            path.to_str().unwrap(),
        ],
    )
    .trim()
    .parse()
    .unwrap_or(0.0)
}

fn stream_types(path: &Path) -> String {
    tool_output(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            path.to_str().unwrap(),
        ],
    )
}

fn office_text(path: &Path) -> String {
    tool_output("pandoc", &[path.to_str().unwrap(), "-t", "plain"])
}

/// Opens one produced file and checks that it is a faithful `to` file.
fn check_file(from: Format, to: Format, path: &Path) -> Result<(), String> {
    let fail = |why: &str| Err(format!("{from:?} -> {to:?}: {why} ({})", path.display()));
    let detected = detect(path).map_err(|e| format!("{from:?} -> {to:?}: {e}"))?;
    let text_like = matches!(
        to,
        Format::Markdown | Format::Txt | Format::Html | Format::Csv
    );
    if !text_like && detected != to {
        return fail(&format!("detected as {detected:?}"));
    }
    let text = || std::fs::read_to_string(path).unwrap_or_default();
    let doc_source = matches!(
        from,
        Format::Markdown | Format::Html | Format::Txt | Format::Docx | Format::Odt | Format::Pdf
    );
    match to.family() {
        Family::Image => {
            if !matches!(to, Format::Avif) {
                let img = image::open(path).map_err(|e| format!("{from:?} -> {to:?}: {e}"))?;
                if img.width() == 0 {
                    return fail("empty picture");
                }
            }
            if to == Format::Gif
                && from.family() == Family::Video
                && image::open(path).map(|i| i.width()).unwrap_or(0) != 160
            {
                return fail("gif has the wrong size");
            }
        }
        Family::Audio | Family::Video => {
            let d = duration(path);
            if !(0.6..1.6).contains(&d) {
                return fail(&format!("duration {d}"));
            }
            let types = stream_types(path);
            let want = if to.family() == Family::Video {
                "video"
            } else {
                "audio"
            };
            if !types.contains(want) {
                return fail(&format!("no {want} stream: {types}"));
            }
            if to.family() == Family::Video
                && from.family() == Family::Video
                && !types.contains("audio")
            {
                return fail("lost the sound");
            }
        }
        Family::Document => {
            let content = match to {
                Format::Pdf => tool_output("pdftotext", &[path.to_str().unwrap(), "-"]),
                Format::Docx | Format::Odt => office_text(path),
                _ => text(),
            };
            if doc_source && !content.contains(MARKER) && !content.contains("Hello") {
                return fail("lost the text");
            }
            if from.family() == Family::Table && !content.contains("Zo") {
                return fail("lost the table");
            }
            if from.family() == Family::Image && to == Format::Pdf {
                let pages = tool_output("pdfinfo", &[path.to_str().unwrap()]);
                let one = pages
                    .lines()
                    .any(|l| l.starts_with("Pages:") && l.split_whitespace().nth(1) == Some("1"));
                if !one {
                    return fail("not one page");
                }
            }
        }
        Family::Table => {
            let content = match to {
                Format::Xlsx | Format::Ods => {
                    use calamine::Reader;
                    let mut wb = calamine::open_workbook_auto(path).map_err(|e| e.to_string())?;
                    let names = wb.sheet_names();
                    let mut all = String::new();
                    for n in names {
                        if let Ok(r) = wb.worksheet_range(&n) {
                            for row in r.rows() {
                                for c in row {
                                    all.push_str(&c.to_string());
                                    all.push('\t');
                                }
                            }
                        }
                    }
                    all
                }
                _ => text(),
            };
            if !content.contains("Zoë") {
                return fail(&format!("lost unicode text: {content:.200}"));
            }
            if from == Format::Csv && to == Format::Xlsx && !content.contains("007") {
                return fail("leading zeros were lost");
            }
        }
    }
    Ok(())
}

fn check_outcome(from: Format, to: Format, out: &Path, is_folder: bool) -> Result<(), String> {
    if !is_folder {
        return check_file(from, to, out);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(out)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("{from:?} -> {to:?}: empty folder"));
    }
    // Every file must be a valid `to` file; the content check (such as the
    // sample text) must pass on at least one of them, since a second sheet or
    // page holds other content.
    let mut errors = Vec::new();
    for f in &files {
        detect(f).map_err(|e| format!("{from:?} -> {to:?}: {e} ({})", f.display()))?;
        if let Err(e) = check_file(from, to, f) {
            errors.push(e);
        }
    }
    if errors.len() == files.len() {
        Err(errors.join("; "))
    } else {
        Ok(())
    }
}

#[test]
fn every_offered_conversion_produces_a_valid_file() {
    let eng = engine();
    assert!(
        eng.sandbox_ready(),
        "bubblewrap and the worker must be available"
    );
    let dir = tempfile::tempdir().unwrap();
    let fixtures = make_fixtures(dir.path());
    let covered: Vec<Format> = fixtures.iter().map(|(f, _)| *f).collect();
    for f in Format::ALL {
        if !eng.targets(*f).is_empty() {
            assert!(covered.contains(f), "no sample file for {f:?}");
        }
    }
    let mut jobs = Vec::new();
    for (from, path) in &fixtures {
        assert_eq!(detect(path).unwrap(), *from, "sample {path:?}");
        for t in eng.targets(*from) {
            assert!(
                t.missing.is_none(),
                "{from:?} -> {:?} needs {:?}",
                t.format,
                t.missing
            );
            jobs.push((*from, path.clone(), t.format));
        }
    }
    let total = jobs.len();
    let jobs = Arc::new(Mutex::new(jobs));
    let failures = Arc::new(Mutex::new(Vec::new()));
    let workers: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get()))
        .map(|i| {
            let (jobs, failures, eng) = (jobs.clone(), failures.clone(), eng.clone());
            let base = dir.path().join(format!("out-{i}"));
            std::thread::spawn(move || {
                loop {
                    let Some((from, input, to)) = jobs.lock().unwrap().pop() else {
                        break;
                    };
                    let folder = base.join(format!("{}-{}", from.id(), to.id()));
                    std::fs::create_dir_all(&folder).unwrap();
                    let req = Request {
                        input: input.clone(),
                        to,
                        folder: Some(folder),
                    };
                    let mut last = 0.0f32;
                    let res = eng.convert(&req, &mut |p| last = p, &CancelToken::new());
                    let check = match res {
                        Ok(o) => {
                            assert_eq!(o.from, from);
                            assert!((last - 1.0).abs() < f32::EPSILON, "progress ends at 100%");
                            check_outcome(from, to, &o.output, o.is_folder)
                        }
                        Err(e) => Err(format!("{from:?} -> {to:?}: {e:?}")),
                    };
                    if let Err(e) = check {
                        failures.lock().unwrap().push(e);
                    }
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let failures = failures.lock().unwrap();
    assert!(
        failures.is_empty(),
        "{} of {total} conversions failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(total > 120, "expected the full matrix, got {total}");
}

fn sample_png(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    image::RgbImage::from_pixel(10, 10, image::Rgb([200, 30, 30]))
        .save_with_format(&p, image::ImageFormat::Png)
        .unwrap();
    p
}

#[test]
fn unicode_names_and_collisions_never_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let input = sample_png(dir.path(), "-- Café $(id) 🎉.png");
    std::fs::write(dir.path().join("Café $(id) 🎉.jpg"), b"existing").unwrap();
    let req = Request {
        input,
        to: Format::Jpeg,
        folder: None,
    };
    let out = engine()
        .convert(&req, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert_eq!(out.output.file_name().unwrap(), "Café $(id) 🎉 (1).jpg");
    assert_eq!(
        std::fs::read(dir.path().join("Café $(id) 🎉.jpg")).unwrap(),
        b"existing"
    );
    assert_eq!(detect(&out.output).unwrap(), Format::Jpeg);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".convertino-"))
        .collect();
    assert!(leftovers.is_empty(), "temporary folders are cleaned up");
}

#[test]
fn damaged_and_empty_files_get_clear_errors() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("broken.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend_from_slice(&[0xAB; 200]);
    std::fs::write(&bad, bytes).unwrap();
    let err = engine().convert(
        &Request {
            input: bad,
            to: Format::Jpeg,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::Damaged(Format::Png)));

    let empty = dir.path().join("empty.csv");
    std::fs::write(&empty, b"").unwrap();
    let err = engine().convert(
        &Request {
            input: empty,
            to: Format::Xlsx,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::EmptyFile));

    let fake_doc = dir.path().join("fake.docx");
    std::fs::write(&fake_doc, b"PK\x03\x04 not really a zip at all").unwrap();
    let err = engine().convert(
        &Request {
            input: fake_doc,
            to: Format::Pdf,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert!(err.is_err());
}

#[test]
fn unsupported_pairs_are_refused_before_running() {
    let dir = tempfile::tempdir().unwrap();
    let input = sample_png(dir.path(), "a.png");
    let err = engine().convert(
        &Request {
            input,
            to: Format::Mp3,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(
        err,
        Err(ConvertError::Unsupported {
            from: Format::Png,
            to: Format::Mp3
        })
    );
}

#[test]
fn read_only_folder_is_reported() {
    if rustix::process::geteuid().is_root() {
        // Root ignores folder permissions; the check cannot be exercised.
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let input = sample_png(dir.path(), "a.png");
    let ro = dir.path().join("ro");
    std::fs::create_dir(&ro).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    let err = engine().convert(
        &Request {
            input,
            to: Format::Jpeg,
            folder: Some(ro),
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::FolderNotWritable));
}

#[test]
fn cancel_stops_a_long_conversion_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("long.mkv");
    sh(
        "ffmpeg",
        &[
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1280x720:rate=30",
            "-t",
            "20",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            input.to_str().unwrap(),
        ],
    );
    let cancel = CancelToken::new();
    let c2 = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        c2.cancel();
    });
    let started = std::time::Instant::now();
    let err = engine().convert(
        &Request {
            input,
            to: Format::Webm,
            folder: None,
        },
        &mut |_| {},
        &cancel,
    );
    assert_eq!(err, Err(ConvertError::Cancelled));
    assert!(started.elapsed().as_secs() < 10, "cancel is prompt");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["long.mkv".to_owned()],
        "no partial output or temp folder"
    );
}

#[test]
fn missing_worker_means_no_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let input = sample_png(dir.path(), "a.png");
    let eng = Engine::new(PathBuf::from("/nonexistent/convertino-worker"));
    let err = eng.convert(
        &Request {
            input,
            to: Format::Jpeg,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::SandboxUnavailable));
}

#[test]
fn sandbox_hides_home_and_network() {
    // An SVG that references a file outside the sandbox renders without it,
    // and the worker cannot see the folder the input came from.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secret.png"), b"top secret").unwrap();
    let svg = dir.path().join("peek.svg");
    std::fs::write(&svg, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="{}" width="10" height="10"/></svg>"#, dir.path().join("secret.png").display())).unwrap();
    let out = engine()
        .convert(
            &Request {
                input: svg,
                to: Format::Png,
                folder: None,
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    let img = image::open(&out.output).unwrap().to_rgba8();
    assert!(
        img.pixels().all(|p| p.0[3] == 0),
        "nothing from outside was drawn"
    );
}

#[test]
fn twelve_megapixel_jpeg_to_png_is_fast() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("big.jpg");
    let img = image::RgbImage::from_fn(4000, 3000, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    });
    img.save(&input).unwrap();
    let started = std::time::Instant::now();
    engine()
        .convert(
            &Request {
                input,
                to: Format::Png,
                folder: None,
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    let took = started.elapsed();
    // The budget is for release builds; debug builds get some slack.
    let budget = if cfg!(debug_assertions) { 6.0 } else { 1.5 };
    assert!(took.as_secs_f64() < budget, "took {took:?}");
}

#[test]
fn multi_file_results_are_named_folders() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("Budget 2026.xlsx");
    let mut wb = rust_xlsxwriter::Workbook::new();
    wb.add_worksheet()
        .set_name("Q1")
        .unwrap()
        .write_string(0, 0, "a")
        .unwrap();
    wb.add_worksheet()
        .set_name("Q2 & Q3")
        .unwrap()
        .write_string(0, 0, "b")
        .unwrap();
    wb.save(&book).unwrap();
    let out = engine()
        .convert(
            &Request {
                input: book,
                to: Format::Csv,
                folder: None,
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    assert!(out.is_folder);
    assert_eq!(out.output.file_name().unwrap(), "Budget 2026 sheets");
    let mut names: Vec<String> = std::fs::read_dir(&out.output)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["Budget 2026 – Q1.csv", "Budget 2026 – Q2 & Q3.csv"]
    );
}

#[test]
fn scanned_pdf_without_text_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let png = sample_png(dir.path(), "scan.png");
    let pdf = engine()
        .convert(
            &Request {
                input: png,
                to: Format::Pdf,
                folder: None,
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    let err = engine().convert(
        &Request {
            input: pdf.output,
            to: Format::Docx,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::NoText));
}

#[test]
fn folders_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let err = engine().convert(
        &Request {
            input: dir.path().to_owned(),
            to: Format::Pdf,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::Folder));
}

#[test]
fn zip_bombs_are_refused_before_conversion() {
    // A workbook whose parts claim to unpack to 3 GB.
    let dir = tempfile::tempdir().unwrap();
    let mut cd = Vec::new();
    for i in 0..3u8 {
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&[0; 20]);
        cd.extend_from_slice(&(1u32 << 30).to_le_bytes());
        cd.extend_from_slice(&1u16.to_le_bytes());
        cd.extend_from_slice(&[0; 16]);
        cd.push(b'a' + i);
    }
    let mut z = b"PK\x03\x04\x14\0\0\0\0\0".to_vec();
    z.extend_from_slice(&[0; 20]);
    let off = z.len() as u32;
    let len = cd.len() as u32;
    z.extend_from_slice(&cd);
    z.extend_from_slice(b"PK\x05\x06\0\0\0\0\x03\0\x03\0");
    z.extend_from_slice(&len.to_le_bytes());
    z.extend_from_slice(&off.to_le_bytes());
    z.extend_from_slice(&[0, 0]);
    let bomb = dir.path().join("bomb.xlsx");
    std::fs::write(&bomb, z).unwrap();
    let err = engine().convert(
        &Request {
            input: bomb,
            to: Format::Csv,
            folder: None,
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::TooLarge));
}
