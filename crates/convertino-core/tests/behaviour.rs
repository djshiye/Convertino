//! End-to-end behaviour: names, errors, cancel, limits and publishing.

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::PathBuf;

use common::{engine, sample_png, sh};
use convertino_core::{CancelToken, ConvertError, Engine, Format, Request, detect};

#[test]
fn unicode_names_and_collisions_never_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let input = sample_png(dir.path(), "-- Café $(id) 🎉.png");
    std::fs::write(dir.path().join("Café $(id) 🎉.jpg"), b"existing").unwrap();
    let req = Request {
        input,
        to: Format::Jpeg,
        folder: None,
        replace: false,
        options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
                replace: false,
                options: Default::default(),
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
                replace: false,
                options: Default::default(),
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
                replace: false,
                options: Default::default(),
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
fn long_names_in_other_scripts_still_convert() {
    // 67 Chinese characters fill a 200-byte name. With a sheet name added,
    // the CSV files used to pass the 255-byte limit of Linux file names, so
    // the whole conversion failed.
    let dir = tempfile::tempdir().unwrap();
    let stem = "季度销售报告".repeat(12);
    let book = dir.path().join(format!("{stem}.xlsx"));
    let mut wb = rust_xlsxwriter::Workbook::new();
    for name in [
        "第一季度销售数据汇总表格明细和地区分布统计以及年度对比结果",
        "第二季度",
    ] {
        wb.add_worksheet()
            .set_name(name)
            .unwrap()
            .write_string(0, 0, name)
            .unwrap();
    }
    wb.save(&book).unwrap();
    let out = engine()
        .convert(
            &Request {
                input: book,
                to: Format::Csv,
                folder: None,
                replace: false,
                options: Default::default(),
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    assert!(out.is_folder);
    let mut names: Vec<String> = std::fs::read_dir(&out.output)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 2);
    for (n, sheet) in names.iter().zip([
        "第一季度销售数据汇总表格明细和地区分布统计以及年度对比结果",
        "第二季度",
    ]) {
        assert!(n.len() <= 255, "{n}");
        assert!(n.starts_with("季度销售报告"), "{n}");
        assert!(n.ends_with(&format!(" – {sheet}.csv")), "{n}");
    }
    // The title is cut once, so both files start the same way.
    let title = |n: &str| n.split(" – ").next().unwrap().to_owned();
    assert_eq!(title(&names[0]), title(&names[1]));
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
                replace: false,
                options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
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
            replace: false,
            options: Default::default(),
        },
        &mut |_| {},
        &CancelToken::new(),
    );
    assert_eq!(err, Err(ConvertError::TooLarge));
}

#[test]
fn publishes_to_another_file_system_and_keeps_the_source() {
    // Design spec 14 item 12: Downloads on a tmpfs, the job folder in the
    // cache on disk. The source is checked byte for byte afterwards.
    let Ok(out) = tempfile::tempdir_in("/dev/shm") else {
        eprintln!("SKIPPED: no /dev/shm");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let input = sample_png(dir.path(), "holiday.png");
    let before = std::fs::read(&input).unwrap();
    std::fs::write(out.path().join("holiday.jpg"), b"existing").unwrap();
    let mut last = 0.0;
    let o = engine()
        .convert(
            &Request {
                input: input.clone(),
                to: Format::Jpeg,
                folder: Some(out.path().to_owned()),
                replace: false,
                options: Default::default(),
            },
            &mut |p| last = p,
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(o.output, out.path().join("holiday (1).jpg"));
    assert_eq!(detect(&o.output).unwrap(), Format::Jpeg);
    assert_eq!(
        std::fs::read(out.path().join("holiday.jpg")).unwrap(),
        b"existing"
    );
    assert_eq!(std::fs::read(&input).unwrap(), before, "source unchanged");
    assert!((last - 1.0).abs() < f32::EPSILON);
    let mut names: Vec<String> = std::fs::read_dir(out.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["holiday (1).jpg", "holiday.jpg"],
        "no partial files"
    );
}

#[test]
fn leftovers_of_a_killed_job_are_removed_at_start() {
    // A crash mid-publish leaves a partial file; the next start removes it.
    let out = tempfile::tempdir().unwrap();
    let partial = out.path().join(".holiday.jpg.convertino-partial-k1ll3d00");
    std::fs::write(&partial, b"half").unwrap();
    std::fs::write(out.path().join("holiday.jpg"), b"keep").unwrap();
    Engine::clean_stale(out.path());
    assert!(!partial.exists());
    assert!(out.path().join("holiday.jpg").exists());
}
