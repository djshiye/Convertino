//! Fixed slots (design spec 9.8): every target format has one compass angle
//! and one number key within its family, whatever the input. Also the pure
//! rules that work on slots: sectors, hit-testing with magnetism (6.5),
//! arrow keys (6.1) and default focus. No GTK here, so it is all tested.

use convertino_core::Format;

/// Degrees between a hit and a neighbouring boundary before the highlight
/// moves (selection magnetism, spec 6.5).
pub const HYSTERESIS_DEG: f32 = 8.0;

/// One place on the ring: a format, its compass angle and its number key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    /// The target format.
    pub format: Format,
    /// Compass angle in degrees, 0 at 12 o'clock, clockwise.
    pub angle: f32,
    /// Number key, 1 to 8, clockwise from 12 o'clock.
    pub key: u8,
    /// The plain second line ("Photos, small").
    pub hint: &'static str,
}

const fn slot(format: Format, angle: f32, key: u8, hint: &'static str) -> Slot {
    Slot {
        format,
        angle,
        key,
        hint,
    }
}

/// Images (spec 9.1).
pub const IMAGES: &[Slot] = &[
    slot(Format::Jpeg, 0.0, 1, "Photos, small"),
    slot(Format::Avif, 45.0, 2, "Smallest"),
    slot(Format::Png, 90.0, 3, "Lossless"),
    slot(Format::Gif, 135.0, 4, "Animation"),
    slot(Format::Pdf, 180.0, 5, "Document"),
    slot(Format::Tiff, 225.0, 6, "Print"),
    slot(Format::Webp, 270.0, 7, "For the web"),
    slot(Format::Bmp, 315.0, 8, "Legacy apps"),
];

/// Audio (spec 9.2).
pub const AUDIO: &[Slot] = &[
    slot(Format::Mp3, 0.0, 1, "Plays anywhere"),
    slot(Format::Opus, 45.0, 2, "Small, modern"),
    slot(Format::M4a, 90.0, 3, "Apple devices"),
    slot(Format::Flac, 180.0, 4, "Lossless"),
    slot(Format::Wav, 270.0, 5, "Uncompressed"),
];

/// Video (spec 9.3).
pub const VIDEO: &[Slot] = &[
    slot(Format::Mp4, 0.0, 1, "Plays anywhere"),
    slot(Format::Webm, 45.0, 2, "For the web"),
    slot(Format::Mkv, 90.0, 3, "Keeps all tracks"),
    slot(Format::Mov, 135.0, 4, "Apple apps"),
    slot(Format::Gif, 180.0, 5, "Short clip"),
    slot(Format::M4a, 225.0, 6, "Audio only"),
    slot(Format::Mp3, 270.0, 7, "Audio only"),
];

/// Text documents: DOCX, ODT, Markdown, and HTML and plain text, which
/// offer a subset (spec 9.4).
pub const DOCUMENTS: &[Slot] = &[
    slot(Format::Docx, 0.0, 1, "Microsoft Word"),
    slot(Format::Html, 45.0, 2, "Web page"),
    slot(Format::Markdown, 90.0, 3, "For notes"),
    slot(Format::Pdf, 180.0, 4, "Share, print"),
    slot(Format::Odt, 270.0, 5, "Open standard"),
    slot(Format::Txt, 315.0, 6, "Just the words"),
];

/// PDF input (spec 9.4). Slot 3 is PDF itself, so it is always a notch.
/// Text sits at 10:30 as in the document family; it is the last slot, so
/// the keys of version 0.1 stay as they were.
pub const PDF: &[Slot] = &[
    slot(Format::Docx, 0.0, 1, "Text, not layout"),
    slot(Format::Png, 90.0, 2, "One per page"),
    slot(Format::Pdf, 180.0, 3, ""),
    slot(Format::Jpeg, 270.0, 4, "One per page"),
    slot(Format::Txt, 315.0, 5, "Just the words"),
];

/// Spreadsheets (spec 9.5).
pub const SHEETS: &[Slot] = &[
    slot(Format::Xlsx, 0.0, 1, "Excel"),
    slot(Format::Csv, 90.0, 2, "Plain data"),
    slot(Format::Pdf, 180.0, 3, "Print"),
    slot(Format::Ods, 270.0, 4, "Open standard"),
];

/// The slot map for an input format.
pub fn layout(from: Format) -> &'static [Slot] {
    use Format::*;
    match from {
        Png | Jpeg | Webp | Avif | Heic | Gif | Bmp | Tiff | Ico | Svg | Jxl => IMAGES,
        Mp3 | M4a | Ogg | Opus | Flac | Wav | Aiff | Wma => AUDIO,
        Mp4 | Webm | Mkv | Mov | Avi | Wmv | Mpeg | Mts | ThreeGp | Flv => VIDEO,
        Pdf => PDF,
        Docx | Odt | Markdown | Html | Txt | Epub => DOCUMENTS,
        Csv | Xlsx | Xls | Ods => SHEETS,
    }
}

/// A slot as shown for one input: its sector and whether it holds a wedge
/// (offered) or a notch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// The slot.
    pub slot: Slot,
    /// Sector start, degrees (may be negative).
    pub start: f32,
    /// Sector end, degrees, greater than `start`.
    pub end: f32,
    /// A wedge (true) or a notch (false).
    pub offered: bool,
}

/// Lays out a family for one input: each slot's sector reaches halfway to
/// its neighbours, and a slot is offered when `offered` lists its format.
pub fn arrange(layout: &[Slot], offered: &[Format]) -> Vec<Shown> {
    let n = layout.len();
    (0..n)
        .filter_map(|i| {
            let s = *layout.get(i)?;
            let prev = layout.get((i + n - 1) % n)?.angle;
            let next = layout.get((i + 1) % n)?.angle;
            let back = (s.angle - prev).rem_euclid(360.0);
            let fwd = (next - s.angle).rem_euclid(360.0);
            let (back, fwd) = if n == 1 { (360.0, 360.0) } else { (back, fwd) };
            Some(Shown {
                slot: s,
                start: s.angle - back / 2.0,
                end: s.angle + fwd / 2.0,
                offered: offered.contains(&s.format),
            })
        })
        .collect()
}

/// Evenly spaced sectors for the Idle ring's family wedges.
pub fn even(count: usize) -> Vec<(f32, f32, f32)> {
    let step = 360.0 / count.max(1) as f32;
    (0..count)
        .map(|i| {
            let a = i as f32 * step;
            (a - step / 2.0, a + step / 2.0, a)
        })
        .collect()
}

/// Smallest angle between two compass angles, 0 to 180.
pub fn distance(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Whether compass angle `a` lies in the sector `start..end`, widened by
/// `margin` degrees on each side.
pub fn within(a: f32, start: f32, end: f32, margin: f32) -> bool {
    let width = end - start + 2.0 * margin;
    (a - (start - margin)).rem_euclid(360.0) < width
}

/// The slot whose sector holds angle `a` (no dead gaps: every angle maps
/// to exactly one slot).
pub fn slot_at(shown: &[Shown], a: f32) -> Option<usize> {
    shown.iter().position(|s| within(a, s.start, s.end, 0.0))
}

/// Pointer selection with magnetism (spec 6.5). `current` keeps the
/// highlight until the pointer is `HYSTERESIS_DEG` past its boundary.
/// Returns the highlighted slot, which is never a notch.
pub fn magnet(shown: &[Shown], current: Option<usize>, a: f32) -> Option<usize> {
    if let Some(c) = current
        && let Some(s) = shown.get(c)
        && s.offered
        && within(a, s.start, s.end, HYSTERESIS_DEG)
    {
        return Some(c);
    }
    slot_at(shown, a).filter(|&i| shown.get(i).is_some_and(|s| s.offered))
}

/// An arrow key's direction (spec 6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    /// 12 o'clock; steps anticlockwise.
    Up,
    /// 3 o'clock; steps clockwise.
    Right,
    /// 6 o'clock; steps clockwise.
    Down,
    /// 9 o'clock; steps anticlockwise.
    Left,
}

impl Arrow {
    fn angle(self) -> f32 {
        match self {
            Arrow::Up => 0.0,
            Arrow::Right => 90.0,
            Arrow::Down => 180.0,
            Arrow::Left => 270.0,
        }
    }

    fn clockwise(self) -> bool {
        matches!(self, Arrow::Right | Arrow::Down)
    }
}

/// Where an arrow press moves focus. `wedges` are the compass angles of the
/// wedges shown (notches left out), clockwise from 12 o'clock, so a lower
/// index is a lower key. `first_of_run` is true unless the previous input
/// was the same arrow (spec 6.1 rules 1–3).
pub fn arrow(
    wedges: &[f32],
    focused: Option<usize>,
    key: Arrow,
    first_of_run: bool,
) -> Option<usize> {
    let n = wedges.len();
    if n == 0 {
        return None;
    }
    let mut nearest = 0;
    for (i, a) in wedges.iter().enumerate() {
        let best = wedges.get(nearest).copied().unwrap_or(0.0);
        // Strictly smaller, so a tie goes to the lower-numbered wedge.
        if distance(*a, key.angle()) + 1e-3 < distance(best, key.angle()) {
            nearest = i;
        }
    }
    match focused {
        Some(f) if !first_of_run || f == nearest => Some(if key.clockwise() {
            (f + 1) % n
        } else {
            (f + n - 1) % n
        }),
        _ => Some(nearest),
    }
}

/// The slot that has focus when the Menu opens (spec 6.1): the last target
/// used for this input type, else 12 o'clock, else PDF at 6 o'clock, else
/// the first wedge clockwise.
pub fn default_focus(shown: &[Shown], last: Option<Format>) -> Option<usize> {
    let offered = |i: &usize| shown.get(*i).is_some_and(|s| s.offered);
    last.and_then(|f| shown.iter().position(|s| s.slot.format == f))
        .filter(offered)
        .or_else(|| {
            shown
                .iter()
                .position(|s| s.slot.angle == 0.0)
                .filter(offered)
        })
        .or_else(|| {
            shown
                .iter()
                .position(|s| s.slot.angle == 180.0 && s.slot.format == Format::Pdf)
                .filter(offered)
        })
        .or_else(|| shown.iter().position(|s| s.offered))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[&[Slot]] = &[IMAGES, AUDIO, VIDEO, DOCUMENTS, PDF, SHEETS];

    #[test]
    fn keys_run_clockwise_and_angles_sit_on_the_compass() {
        for fam in ALL {
            for (i, s) in fam.iter().enumerate() {
                assert_eq!(usize::from(s.key), i + 1);
                assert_eq!(s.angle % 45.0, 0.0);
            }
            assert!(fam.windows(2).all(|w| w[0].angle < w[1].angle));
            assert_eq!(fam.first().map(|s| s.angle), Some(0.0));
        }
        // PDF is at 6 o'clock in every family that offers it.
        for fam in ALL {
            if let Some(p) = fam.iter().find(|s| s.format == Format::Pdf) {
                assert_eq!(p.angle, 180.0);
            }
        }
    }

    /// Spec 14 item 5: a format's angle and key are the same for every
    /// input of its family, and every offered target has a slot.
    #[test]
    fn every_input_uses_its_family_slots() {
        use convertino_core::plan;
        use convertino_core::tools::{Tool, ToolSet};
        let all = ToolSet::with(Tool::ALL);
        for from in Format::ALL {
            let fam = layout(*from);
            let targets: Vec<Format> = plan::targets(*from, &all)
                .iter()
                .map(|t| t.format)
                .collect();
            for &t in &targets {
                let s = fam.iter().find(|s| s.format == t);
                assert!(s.is_some(), "{from:?} → {t:?} has no slot");
            }
            let shown = arrange(fam, &targets);
            assert!(
                shown.iter().all(|s| s.slot.format != *from || !s.offered),
                "{from:?} offers itself"
            );
        }
    }

    #[test]
    fn sectors_reach_halfway_and_cover_the_circle() {
        let s = arrange(AUDIO, &[Format::Mp3, Format::Wav]);
        // MP3 at 0, neighbours WAV at 270 and Opus at 45.
        assert_eq!((s[0].start, s[0].end), (-45.0, 22.5));
        // FLAC at 180, neighbours M4A at 90 and WAV at 270.
        assert_eq!((s[3].start, s[3].end), (135.0, 225.0));
        // Every angle maps to exactly one slot (spec 14 item 20).
        for fam in ALL {
            let shown = arrange(fam, &[]);
            let mut a = 0.0;
            while a < 360.0 {
                let hits = shown
                    .iter()
                    .filter(|s| within(a, s.start, s.end, 0.0))
                    .count();
                assert_eq!(hits, 1, "{a}");
                a += 0.25;
            }
        }
    }

    /// What a PDF offers (plan.rs): everything but PDF itself.
    const PDF_OFFERED: &[Format] = &[Format::Docx, Format::Png, Format::Jpeg, Format::Txt];

    #[test]
    fn notches_never_highlight() {
        let shown = arrange(PDF, PDF_OFFERED);
        assert_eq!(magnet(&shown, None, 180.0), None);
        assert_eq!(magnet(&shown, None, 95.0), Some(1));
    }

    /// Spec 14 item 26.
    #[test]
    fn magnetism_holds_through_jitter() {
        let shown = arrange(IMAGES, &IMAGES.iter().map(|s| s.format).collect::<Vec<_>>());
        // JPEG spans -22.5..22.5. Jitter ±6° around the 22.5° boundary.
        let mut cur = magnet(&shown, None, 10.0);
        assert_eq!(cur, Some(0));
        for d in [-6.0, 6.0, -4.0, 5.9, 0.0, 6.0] {
            cur = magnet(&shown, cur, 22.5 + d);
            assert_eq!(cur, Some(0));
        }
        // 10° into AVIF moves it.
        assert_eq!(magnet(&shown, cur, 32.5), Some(1));
    }

    /// Spec 6.5 and 14 item 26: notch next to a highlighted wedge.
    #[test]
    fn magnetism_into_a_notch() {
        // PNG input: PNG at 90 is a notch, AVIF at 45 spans 22.5..67.5.
        let formats: Vec<_> = IMAGES
            .iter()
            .map(|s| s.format)
            .filter(|f| *f != Format::Png)
            .collect();
        let shown = arrange(IMAGES, &formats);
        let cur = magnet(&shown, None, 60.0);
        assert_eq!(cur, Some(1));
        assert_eq!(magnet(&shown, cur, 67.5 + 5.0), Some(1));
        assert_eq!(magnet(&shown, cur, 67.5 + 10.0), None);
        // No prior highlight: the plain angle rule, so a notch does nothing.
        assert_eq!(magnet(&shown, None, 70.0), None);
    }

    fn angles(fam: &[Slot], offered: &[Format]) -> Vec<f32> {
        arrange(fam, offered)
            .iter()
            .filter(|s| s.offered)
            .map(|s| s.slot.angle)
            .collect()
    }

    /// Spec 14 item 22.
    #[test]
    fn arrows_jump_then_step() {
        let all: Vec<_> = IMAGES.iter().map(|s| s.format).collect();
        let w = angles(IMAGES, &all);
        let mut f = Some(0);
        f = arrow(&w, f, Arrow::Down, true);
        assert_eq!(f, Some(4));
        f = arrow(&w, f, Arrow::Down, false);
        assert_eq!(f, Some(5));
        f = arrow(&w, f, Arrow::Down, false);
        assert_eq!(f, Some(6));
        // PDF input: ↓ goes to PNG at 3 o'clock (tie with JPEG at 9).
        let w = angles(PDF, PDF_OFFERED);
        assert_eq!(arrow(&w, Some(0), Arrow::Down, true), Some(1));
    }

    #[test]
    fn any_arrow_reaches_every_wedge() {
        for n in 2..=8 {
            let w: Vec<f32> = (0..n).map(|i| i as f32 * 360.0 / n as f32).collect();
            for key in [Arrow::Up, Arrow::Right, Arrow::Down, Arrow::Left] {
                let mut seen = vec![false; n];
                let mut f = arrow(&w, Some(0), key, true);
                for _ in 0..n * 2 {
                    if let Some(i) = f {
                        seen[i] = true;
                    }
                    f = arrow(&w, f, key, false);
                }
                assert!(seen.iter().all(|s| *s), "{n} {key:?}");
            }
        }
    }

    #[test]
    fn default_focus_order() {
        // DOCX: DOCX (12) and HTML are notches; PDF at 6 gets focus.
        let shown = arrange(DOCUMENTS, &[Format::Markdown, Format::Pdf, Format::Odt]);
        assert_eq!(
            default_focus(&shown, None).map(|i| shown[i].slot.format),
            Some(Format::Pdf)
        );
        assert_eq!(
            default_focus(&shown, Some(Format::Odt)).map(|i| shown[i].slot.format),
            Some(Format::Odt)
        );
        // A remembered target that isn't offered is ignored.
        assert_eq!(
            default_focus(&shown, Some(Format::Docx)).map(|i| shown[i].slot.format),
            Some(Format::Pdf)
        );
        let shown = arrange(IMAGES, &[Format::Png, Format::Gif]);
        assert_eq!(
            default_focus(&shown, None).map(|i| shown[i].slot.format),
            Some(Format::Png)
        );
    }
}
