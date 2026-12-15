//! What the ring shows, as plain data: menu entries, wording and the rules
//! for names. Kept free of GTK so it can be tested directly.

use std::path::{Path, PathBuf};

use convertino_core::{Family, Format, Target};

/// The ring's states (design spec section 4).
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Waiting for a file.
    Idle,
    /// A file is being dragged over the window.
    DragOver,
    /// Files are loaded and their targets are shown.
    Menu,
    /// A conversion is running.
    Converting {
        /// The chosen target.
        target: Format,
        /// Fraction done, if known.
        progress: Option<f32>,
        /// 1-based index of the file being converted, for batches.
        current: usize,
    },
    /// Every file converted.
    Success,
    /// The conversion failed, or some files in a batch did.
    Error,
}

/// A family wedge shown while idle; each opens a filtered file chooser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FamilyEntry {
    /// Wedge label.
    pub label: &'static str,
    /// Symbolic icon name.
    pub icon: &'static str,
    /// Accessible name and tooltip.
    pub action: &'static str,
    /// Formats the chooser filter accepts.
    pub formats: &'static [Format],
}

/// The seven idle wedges, clockwise from 12 o'clock (design spec 4, 01).
pub const FAMILIES: &[FamilyEntry] = &[
    FamilyEntry {
        label: "Images",
        icon: "image-x-generic-symbolic",
        action: "Choose an image…",
        formats: &[
            Format::Png,
            Format::Jpeg,
            Format::Webp,
            Format::Avif,
            Format::Heic,
            Format::Gif,
            Format::Bmp,
            Format::Tiff,
            Format::Ico,
            Format::Svg,
        ],
    },
    FamilyEntry {
        label: "Video",
        icon: "video-x-generic-symbolic",
        action: "Choose a video…",
        formats: &[
            Format::Mp4,
            Format::Webm,
            Format::Mkv,
            Format::Mov,
            Format::Avi,
        ],
    },
    FamilyEntry {
        label: "Audio",
        icon: "audio-x-generic-symbolic",
        action: "Choose a sound file…",
        formats: &[
            Format::Mp3,
            Format::M4a,
            Format::Ogg,
            Format::Opus,
            Format::Flac,
            Format::Wav,
        ],
    },
    FamilyEntry {
        label: "PDF",
        icon: "x-office-document-symbolic",
        action: "Choose a PDF…",
        formats: &[Format::Pdf],
    },
    FamilyEntry {
        label: "Documents",
        icon: "x-office-document-symbolic",
        action: "Choose a document…",
        formats: &[Format::Docx, Format::Odt, Format::Html, Format::Txt],
    },
    FamilyEntry {
        label: "Markdown",
        icon: "text-x-generic-symbolic",
        action: "Choose a Markdown file…",
        formats: &[Format::Markdown],
    },
    FamilyEntry {
        label: "Sheets",
        icon: "x-office-spreadsheet-symbolic",
        action: "Choose a spreadsheet…",
        formats: &[Format::Csv, Format::Xlsx, Format::Xls, Format::Ods],
    },
];

/// One loaded file.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    /// Where the file is.
    pub path: PathBuf,
    /// Its detected format.
    pub format: Format,
    /// Its size in bytes.
    pub size: u64,
}

/// Most files accepted in one drop (design spec 2.3).
pub const MAX_FILES: usize = 100;

/// Targets every loaded file can become, in the first file's order.
pub fn shared_targets(
    files: &[Loaded],
    targets_for: impl Fn(Format) -> Vec<Target>,
) -> Vec<Target> {
    let Some(first) = files.first() else {
        return vec![];
    };
    let mut shared = targets_for(first.format);
    for f in files.iter().skip(1) {
        let theirs = targets_for(f.format);
        shared.retain(|t| theirs.iter().any(|o| o.format == t.format));
    }
    // Only offer what works now: a target with a missing tool is left out.
    shared.retain(|t| t.missing.is_none());
    shared
}

/// "4.2 MB", "312 KB": sizes in decimal units, as GNOME Files shows them.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64 / 1000.0;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    let u = UNITS.get(unit).copied().unwrap_or("TB");
    if v < 10.0 {
        format!("{v:.1} {u}")
    } else {
        format!("{v:.0} {u}")
    }
}

/// Shortens `name` to at most `max` characters by cutting the middle and
/// always keeping the last 12 characters, which hold the extension
/// (design spec 7.2): "2026 Annual Bu…Draft v3.jpg".
pub fn middle_ellipsis(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        return name.to_owned();
    }
    let tail = 12.min(chars.len());
    let head = max.saturating_sub(tail + 1);
    let start: String = chars.iter().take(head).collect();
    let end: String = chars.iter().skip(chars.len() - tail).collect();
    format!("{}…{end}", start.trim_end())
}

/// Middle-ellipsises `name` to fit `max` pixels as measured by `width`,
/// always keeping the last 12 characters (spec 7.2). A name that fits is
/// returned whole.
pub fn fit_middle(name: &str, max: f32, width: impl Fn(&str) -> f32) -> String {
    if width(name) <= max {
        return name.to_owned();
    }
    let chars: Vec<char> = name.chars().collect();
    let tail_len = 12.min(chars.len());
    let tail: String = chars.iter().skip(chars.len() - tail_len).collect();
    let head_max = chars.len() - tail_len;
    let make = |h: usize| {
        let head: String = chars.iter().take(h).collect();
        format!("{}…{tail}", head.trim_end())
    };
    // The longest head that still fits.
    let (mut lo, mut hi) = (0, head_max);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&make(mid)) <= max {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    make(lo)
}

/// The file's name for display, never its folder.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// "3 images", "2 videos": what a batch holds.
pub fn batch_label(files: &[Loaded]) -> String {
    let n = files.len();
    let family = files.first().map(|f| f.format.family());
    let same = files.iter().all(|f| Some(f.format.family()) == family);
    let noun = match (same, family) {
        (true, Some(Family::Image)) => "images",
        (true, Some(Family::Video)) => "videos",
        (true, Some(Family::Audio)) => "sound files",
        (true, Some(Family::Document)) => "documents",
        (true, Some(Family::Table)) => "spreadsheets",
        _ => "files",
    };
    format!("{n} {noun}")
}

/// Rough time left from elapsed seconds and progress: "About 6 s left".
pub fn time_left(elapsed_secs: f64, progress: f32) -> Option<String> {
    if !(0.05..1.0).contains(&progress) || elapsed_secs < 1.0 {
        return None;
    }
    let left = elapsed_secs * f64::from(1.0 - progress) / f64::from(progress);
    Some(if left < 60.0 {
        format!("About {} s left", left.round().max(1.0) as u64)
    } else {
        format!("About {} min left", (left / 60.0).ceil() as u64)
    })
}

/// Where results went, in words: "Saved in Downloads".
pub fn saved_in(folder: &Path, downloads: Option<&Path>) -> String {
    if downloads.is_some_and(|d| d == folder) {
        "Saved in Downloads".to_owned()
    } else {
        format!("Saved in {}", file_name(folder))
    }
}

/// Whether number keys act in this state, so the rim may show them: in
/// Idle (open a family's chooser) and Menu (convert). While converting
/// or dragging they do nothing, so their numbers stay hidden (spec 6.1).
pub fn number_keys_work(phase: &Phase) -> bool {
    matches!(phase, Phase::Idle | Phase::Menu)
}

/// The hub's tooltip: the full name of the one loaded file while its
/// formats are shown, but only when the hub had to cut it short (`shown`
/// is the title as drawn). A tooltip that repeats the title would cover
/// it. None in every other state, so no earlier file's name lingers.
pub fn hub_tooltip(phase: &Phase, files: &[Loaded], shown: &str) -> Option<String> {
    match (phase, files) {
        (Phase::Menu, [one]) => Some(file_name(&one.path)).filter(|full| full != shown),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use convertino_core::{Tool, ToolSet};

    fn loaded(f: Format) -> Loaded {
        Loaded {
            path: PathBuf::from(format!("/x/a.{}", f.extension())),
            format: f,
            size: 1,
        }
    }

    #[test]
    fn families_cover_every_source_format() {
        for f in Format::ALL {
            assert!(FAMILIES.iter().any(|fam| fam.formats.contains(f)), "{f:?}");
        }
        assert_eq!(FAMILIES.len(), 7);
    }

    #[test]
    fn shared_targets_intersect_and_drop_missing() {
        let tools = ToolSet::with(Tool::ALL);
        let t = |f| convertino_core::plan::targets(f, &tools);
        let shared = shared_targets(&[loaded(Format::Png), loaded(Format::Jpeg)], t);
        let names: Vec<_> = shared.iter().map(|t| t.format).collect();
        assert_eq!(
            names,
            vec![
                Format::Webp,
                Format::Avif,
                Format::Gif,
                Format::Tiff,
                Format::Bmp,
                Format::Pdf
            ]
        );
        assert!(shared_targets(&[loaded(Format::Png), loaded(Format::Mp3)], t).is_empty());
        let none = ToolSet::with(&[]);
        // Documents and PDF need no tool; a HEIC photo needs libheif for
        // every target.
        let heic = shared_targets(&[loaded(Format::Heic)], |f| {
            convertino_core::plan::targets(f, &none)
        });
        assert!(heic.is_empty(), "never shown greyed out");
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(4_200_000), "4.2 MB");
        assert_eq!(human_size(312_000), "312 KB");
        assert_eq!(human_size(1_100_000_000), "1.1 GB");
    }

    #[test]
    fn long_names_keep_the_end() {
        let name = "2026 Annual Budget Review Final Draft v3.jpg";
        let short = middle_ellipsis(name, 28);
        assert!(short.chars().count() <= 28, "{short}");
        assert!(short.ends_with("Draft v3.jpg"), "{short}");
        assert!(short.starts_with("2026 Annual"), "{short}");
        assert_eq!(middle_ellipsis("a.jpg", 28), "a.jpg");
        let accented = middle_ellipsis("ééééééééééééééééééééé.png", 14);
        assert_eq!(accented.chars().count(), 14, "{accented}");
        assert!(accented.ends_with("ééééééé.png"), "{accented}");
    }

    #[test]
    fn fit_by_width_keeps_the_end() {
        let w = |t: &str| t.chars().count() as f32 * 8.0;
        assert_eq!(
            fit_middle("holiday photo.jpg", 140.0, w),
            "holiday photo.jpg"
        );
        let long = "2026 Annual Budget Review Final Draft v3.jpg";
        let fit = fit_middle(long, 200.0, w);
        assert!(w(&fit) <= 200.0, "{fit}");
        assert!(fit.ends_with("Draft v3.jpg"), "{fit}");
        assert!(fit.starts_with("2026 Annual"), "{fit}");
    }

    #[test]
    fn batches_and_times() {
        assert_eq!(
            batch_label(&[
                loaded(Format::Png),
                loaded(Format::Jpeg),
                loaded(Format::Gif)
            ]),
            "3 images"
        );
        assert_eq!(
            batch_label(&[loaded(Format::Png), loaded(Format::Mp3)]),
            "2 files"
        );
        assert_eq!(time_left(4.0, 0.4), Some("About 6 s left".into()));
        assert_eq!(time_left(0.2, 0.4), None);
        assert_eq!(time_left(100.0, 0.5), Some("About 2 min left".into()));
    }

    #[test]
    fn saved_in_words() {
        let dl = Path::new("/home/u/Downloads");
        assert_eq!(saved_in(dl, Some(dl)), "Saved in Downloads");
        assert_eq!(
            saved_in(Path::new("/home/u/Projects"), Some(dl)),
            "Saved in Projects"
        );
    }

    #[test]
    fn rim_numbers_show_only_where_number_keys_act() {
        assert!(number_keys_work(&Phase::Idle));
        assert!(number_keys_work(&Phase::Menu));
        let busy = Phase::Converting {
            target: Format::Jpeg,
            progress: Some(0.5),
            current: 1,
        };
        for p in [busy, Phase::DragOver, Phase::Success, Phase::Error] {
            assert!(!number_keys_work(&p), "{p:?}");
        }
    }

    #[test]
    fn hub_tooltip_shows_only_the_loaded_file() {
        let one = vec![Loaded {
            path: PathBuf::from("/tmp/holiday.png"),
            format: Format::Png,
            size: 1,
        }];
        // A name cut short in the hub gets its full name as a tooltip.
        assert_eq!(
            hub_tooltip(&Phase::Menu, &one, "holi…ay.png").as_deref(),
            Some("holiday.png")
        );
        // A name shown whole gets none: it would only cover the title.
        assert_eq!(hub_tooltip(&Phase::Menu, &one, "holiday.png"), None);
        // Idle and drag over keep no earlier file's name (round 7).
        for p in [Phase::Idle, Phase::DragOver, Phase::Success, Phase::Error] {
            assert_eq!(hub_tooltip(&p, &one, ""), None, "{p:?}");
        }
        let two = vec![one[0].clone(), one[0].clone()];
        assert_eq!(hub_tooltip(&Phase::Menu, &two, ""), None);
        assert_eq!(hub_tooltip(&Phase::Menu, &[], ""), None);
    }
}
