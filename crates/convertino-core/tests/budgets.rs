//! Spec 12 performance budgets for the engine. Slow and machine-dependent,
//! so ignored by default; run on the machine being measured with:
//!
//! `cargo test --release -p convertino-core --test budgets -- --ignored --nocapture`
//!
//! Each case runs 20 times (after one warm-up, except where the spec asks
//! for a cold number) and prints the median and 95th percentile as a
//! Markdown table. `CONVERTINO_SANDBOX=bwrap|landlock` forces a backend.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{engine, sh, try_sh};
use convertino_core::{CancelToken, Engine, Format, Request};

const RUNS: usize = 20;

struct Row {
    name: &'static str,
    budget_ms: u64,
    p50: Duration,
    p95: Duration,
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn measure(mut f: impl FnMut(), warm_up: bool) -> (Duration, Duration) {
    if warm_up {
        f();
    }
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    times.sort();
    (percentile(&times, 0.5), percentile(&times, 0.95))
}

fn convert(eng: &Engine, input: &Path, to: Format, out: &Path) {
    let req = Request {
        input: input.to_path_buf(),
        to,
        folder: Some(out.to_path_buf()),
        replace: true,
        options: Default::default(),
    };
    eng.convert(&req, &mut |_| {}, &CancelToken::new())
        .unwrap_or_else(|e| panic!("{input:?} -> {to:?}: {e:?}"));
}

/// About ten pages of plain prose.
fn ten_pages(dir: &Path) -> PathBuf {
    let para = "Convertino turns one file into another without leaving the desktop. \
                Every conversion runs in its own sandbox, and nothing is uploaded. "
        .repeat(6);
    let mut md = String::from("# Quarterly report\n\n");
    for page in 1..=10 {
        let _ = write!(md, "## Section {page}\n\n");
        for _ in 0..5 {
            md.push_str(&para);
            md.push_str("\n\n");
        }
    }
    let p = dir.join("report.md");
    std::fs::write(&p, md).unwrap();
    p
}

#[test]
#[ignore = "slow; run by hand on the machine being measured"]
fn spec_12_budgets() {
    let eng = engine();
    assert!(eng.sandbox_ready(), "no sandbox available");
    let kind = eng.sandbox_kind();
    let caps = eng.probe_capabilities();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let d = dir.path();
    let mut rows = Vec::new();
    let mut skipped = Vec::new();

    // Sandbox start-up: a job that only reports that it is confined.
    let (p50, p95) = measure(
        || {
            assert_eq!(eng.selftest(&[OsString::from("confined")]), Ok(true));
        },
        true,
    );
    rows.push(Row {
        name: "Sandbox job round trip (start, report, exit)",
        budget_ms: 150,
        p50,
        p95,
    });

    // 12 MP JPEG.
    let jpeg = d.join("photo.jpg");
    sh(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=4000x3000",
            "-frames:v",
            "1",
            "-q:v",
            "3",
            jpeg.to_str().unwrap(),
        ],
    );
    let (p50, p95) = measure(|| convert(&eng, &jpeg, Format::Png, &out), true);
    rows.push(Row {
        name: "12 MP JPEG → PNG",
        budget_ms: 1500,
        p50,
        p95,
    });

    let (p50, p95) = measure(
        || {
            assert!(eng.preview(&jpeg, &CancelToken::new()).is_some());
        },
        true,
    );
    rows.push(Row {
        name: "Preview of a 12 MP JPEG (job only)",
        budget_ms: 300,
        p50,
        p95,
    });

    // Documents.
    let md = ten_pages(d);
    // The DOCX is made by Convertino itself.
    convert(&eng, &md, Format::Docx, &out);
    let docx = out.join("report.docx");
    if eng
        .targets(Format::Docx)
        .iter()
        .any(|t| t.format == Format::Pdf)
    {
        // Cold: the very first document job of this run.
        let t = Instant::now();
        convert(&eng, &docx, Format::Pdf, &out);
        let cold = t.elapsed();
        rows.push(Row {
            name: "10-page DOCX → PDF, cold (first job)",
            budget_ms: 5000,
            p50: cold,
            p95: cold,
        });
        let (p50, p95) = measure(|| convert(&eng, &docx, Format::Pdf, &out), false);
        rows.push(Row {
            name: "10-page DOCX → PDF, warm",
            budget_ms: 2000,
            p50,
            p95,
        });
    } else {
        skipped.push("DOCX → PDF (not offered with this backend)");
    }
    if eng
        .targets(Format::Markdown)
        .iter()
        .any(|t| t.format == Format::Pdf)
    {
        let (p50, p95) = measure(|| convert(&eng, &md, Format::Pdf, &out), true);
        rows.push(Row {
            name: "10-page Markdown → PDF",
            budget_ms: 1500,
            p50,
            p95,
        });
    } else {
        skipped.push("Markdown → PDF (not offered with this backend)");
    }

    // The same ten pages read back: every page drawn at 150 dpi.
    if out.join("report.pdf").is_file() {
        let pdf = out.join("report.pdf");
        let (p50, p95) = measure(|| convert(&eng, &pdf, Format::Png, &out), true);
        rows.push(Row {
            name: "10-page PDF → PNG",
            budget_ms: 3000,
            p50,
            p95,
        });
        let (p50, p95) = measure(|| convert(&eng, &pdf, Format::Docx, &out), true);
        rows.push(Row {
            name: "10-page PDF → DOCX",
            budget_ms: 1500,
            p50,
            p95,
        });
    }

    // 100 MB MP4, remuxed.
    let mp4 = d.join("clip.mp4");
    let made = try_sh(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1920x1080:rate=30",
            "-t",
            "40",
            "-c:v",
            "mpeg4",
            "-b:v",
            "20M",
            mp4.to_str().unwrap(),
        ],
    );
    assert!(made, "could not make the MP4 sample");
    let mb = std::fs::metadata(&mp4).unwrap().len() / 1_000_000;
    let (p50, p95) = measure(|| convert(&eng, &mp4, Format::Mkv, &out), true);
    rows.push(Row {
        name: "100 MB MP4 → MKV (remux)",
        budget_ms: 2000,
        p50,
        p95,
    });

    // 5-minute MP3.
    let mp3 = d.join("talk.mp3");
    sh(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=300",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "192k",
            mp3.to_str().unwrap(),
        ],
    );
    let (p50, p95) = measure(|| convert(&eng, &mp3, Format::Opus, &out), true);
    rows.push(Row {
        name: "5-minute MP3 → Opus",
        // Raised from 3 s by Dino (2026-12-15) to keep full Opus quality.
        budget_ms: 4000,
        p50,
        p95,
    });

    // 10,000-row CSV.
    let csv = d.join("rows.csv");
    let mut text = String::from("id,name,amount,date\n");
    for i in 0..10_000 {
        let _ = writeln!(
            text,
            "{i},Item {i},{}.{:02},2026-12-{:02}",
            i * 3,
            i % 100,
            i % 28 + 1
        );
    }
    std::fs::write(&csv, text).unwrap();
    let (p50, p95) = measure(|| convert(&eng, &csv, Format::Xlsx, &out), true);
    rows.push(Row {
        name: "10,000-row CSV → XLSX",
        budget_ms: 1000,
        p50,
        p95,
    });

    let mut report = format!(
        "Sandbox: {kind:?}. Failed capability checks: {:?}. {RUNS} runs each (MP4 sample {mb} MB).\n\n\
         | Budget | Target | p50 | p95 | Met |\n|---|---:|---:|---:|:-:|\n",
        caps.failed
    );
    for r in &rows {
        let met = if r.p95.as_millis() <= u128::from(r.budget_ms) {
            "yes"
        } else {
            "**no**"
        };
        let _ = writeln!(
            report,
            "| {} | ≤ {} ms | {} ms | {} ms | {met} |",
            r.name,
            r.budget_ms,
            r.p50.as_millis(),
            r.p95.as_millis()
        );
    }
    for s in &skipped {
        let _ = writeln!(report, "\nSkipped: {s}.");
    }
    println!("\n{report}");
    if let Some(path) = std::env::var_os("CONVERTINO_BUDGETS_OUT") {
        std::fs::write(path, &report).unwrap();
    }
}
