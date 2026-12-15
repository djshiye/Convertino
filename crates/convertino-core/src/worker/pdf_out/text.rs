//! Shaping text into positioned glyphs and breaking it into lines.

use std::collections::HashMap;

use harfrust::{Buffer, Direction, ShapeOptions, ShaperFont};
use unicode_bidi::BidiInfo;
use unicode_linebreak::linebreaks;

use super::fonts::{FontSet, slot};

/// No link.
pub const NO_LINK: u32 = u32::MAX;

/// A piece of text with one look.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    /// Raised and small, like a footnote marker.
    pub sup: bool,
    /// Struck through.
    pub strike: bool,
    /// Index of the link target, or [`NO_LINK`].
    pub link: u32,
}

/// One glyph, placed by its advance. Lengths are in points.
#[derive(Debug, Clone, Copy)]
pub struct Glyph {
    pub font: u16,
    pub gid: u16,
    pub adv: f32,
    pub dx: f32,
    pub dy: f32,
    pub size: f32,
    pub link: u32,
    /// Drawn with a line through it.
    pub strike: bool,
    /// The text this glyph stands for (up to three characters, then NUL).
    pub chars: [char; 3],
    /// A line may end before this glyph.
    pub brk: bool,
    pub space: bool,
    /// A forced line break; draws nothing.
    pub hard: bool,
    /// Bidi embedding level: odd is right to left.
    pub level: u8,
}

/// Shaped text.
#[derive(Debug, Default)]
pub struct Para {
    pub text: String,
    pub glyphs: Vec<Glyph>,
    /// The paragraph reads right to left (its first strong letter is
    /// Hebrew, Arabic and the like), so its lines sit at the right edge.
    pub rtl: bool,
}

impl Para {
    /// Where a line `width` wide starts in a column at `x`, `w` wide:
    /// right-to-left paragraphs sit at the right edge, unless a list marker
    /// on the left starts them.
    pub fn line_x(&self, x: f32, w: f32, width: f32, marker: bool) -> f32 {
        if self.rtl && !marker {
            x + (w - width).max(0.0)
        } else {
            x
        }
    }
}

/// A line: a range of glyphs and its width without trailing spaces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub start: usize,
    pub end: usize,
    pub width: f32,
}

/// Shapes text with the chosen fonts.
pub struct Shaper<'a> {
    set: &'a FontSet,
    cache: HashMap<(u8, char), usize>,
    /// Size of inline code relative to the text around it.
    pub mono_scale: f32,
}

fn chars_of(s: &str) -> [char; 3] {
    let mut out = ['\0'; 3];
    for (o, c) in out.iter_mut().zip(s.chars()) {
        *o = c;
    }
    out
}

fn drop_char(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}' | '\u{ad}' | '\r')
        || (c.is_control() && c != '\n' && c != '\t')
}

impl<'a> Shaper<'a> {
    pub fn new(set: &'a FontSet) -> Option<Shaper<'a>> {
        Some(Shaper {
            set,
            cache: HashMap::new(),
            mono_scale: 1.0,
        })
    }

    /// The font index to draw `c` in, plus whether any font has it.
    fn font_for(&mut self, s: &Span, c: char) -> (usize, bool) {
        let key = (
            u8::from(s.bold) | u8::from(s.italic) << 1 | u8::from(s.mono) << 2,
            c,
        );
        if let Some(&i) = self.cache.get(&key) {
            return (i, self.has(i, c));
        }
        let main = if s.mono {
            &self.set.mono
        } else {
            &self.set.sans
        };
        let first = main.get(slot(s.bold, s.italic)).copied().unwrap_or(0);
        let (head, tail) = if s.mono {
            ([first, self.set.mono[0]], self.set.sans[0])
        } else {
            ([first, self.set.sans[0]], self.set.mono[0])
        };
        // Body text tries proper fallback fonts before the monospaced one.
        let found = head
            .iter()
            .chain(self.set.fallbacks.iter())
            .chain(std::iter::once(&tail))
            .copied()
            .find(|&i| self.has(i, c));
        let i = found.unwrap_or(first);
        self.cache.insert(key, i);
        (i, found.is_some())
    }

    fn has(&self, font: usize, c: char) -> bool {
        self.set
            .files
            .get(font)
            .is_some_and(|f| f.glyph(c).is_some())
    }

    /// Shapes `spans` at `size` points.
    pub fn shape(&mut self, spans: &[Span], size: f32) -> Para {
        let mut para = Para::default();
        // Runs of one font and look: (font, span index, start, end) in `text`.
        let mut runs: Vec<(usize, usize, usize, usize)> = Vec::new();
        for (si, s) in spans.iter().enumerate() {
            for c in s.text.chars() {
                if drop_char(c) {
                    continue;
                }
                let c = if c == '\t' { ' ' } else { c };
                let start = para.text.len();
                let (font, found) = if c == '\n' {
                    (0, true)
                } else {
                    self.font_for(s, c)
                };
                if !found && matches!(c, '\u{200b}'..='\u{200f}') {
                    continue;
                }
                para.text.push(c);
                if c == '\n' {
                    runs.push((usize::MAX, si, start, para.text.len()));
                    continue;
                }
                match runs.last_mut() {
                    Some(r) if r.0 == font && r.1 == si && r.3 == start => r.3 = para.text.len(),
                    _ => runs.push((font, si, start, para.text.len())),
                }
            }
        }
        let opps: Vec<usize> = linebreaks(&para.text).map(|(o, _)| o).collect();
        let levels = bidi_levels(&para.text);
        para.rtl =
            unicode_bidi::get_base_direction(para.text.as_str()) == unicode_bidi::Direction::Rtl;
        for (font, si, a, b) in split_levels(&runs, &levels) {
            let Some(span) = spans.get(si) else { continue };
            if font == usize::MAX {
                para.glyphs.push(Glyph {
                    font: 0,
                    gid: 0,
                    adv: 0.0,
                    dx: 0.0,
                    dy: 0.0,
                    size,
                    link: span.link,
                    strike: false,
                    chars: ['\n', '\0', '\0'],
                    brk: false,
                    space: false,
                    hard: true,
                    level: 0,
                });
                continue;
            }
            let level = levels.get(a).copied().unwrap_or(0);
            self.shape_run(&mut para, font, span, size, (a, b, level), &opps);
        }
        para
    }

    fn shape_run(
        &self,
        para: &mut Para,
        font: usize,
        span: &Span,
        size: f32,
        (a, b, level): (usize, usize, u8),
        opps: &[usize],
    ) {
        let Some(file) = self.set.files.get(font) else {
            return;
        };
        let Some(run) = para.text.get(a..b) else {
            return;
        };
        let sf = ShaperFont::new(&file.hb);
        let mut buf = Buffer::new();
        buf.push_str(run);
        let rtl = level % 2 == 1;
        buf.set_direction(if rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        });
        buf.guess_segment_properties();
        if harfrust::shape(&sf, &mut buf, ShapeOptions::new()).is_err() {
            return;
        }
        let size = if span.mono {
            size * self.mono_scale
        } else {
            size
        };
        let rise = if span.sup { size * 0.36 } else { 0.0 };
        let size = if span.sup { size * 0.65 } else { size };
        let scale = size / f32::from(file.info.units_per_em.max(1));
        let infos = buf.glyph_infos();
        let out_pos = buf.glyph_positions();
        let mut clusters: Vec<u32> = infos.iter().map(|i| i.cluster).collect();
        clusters.sort_unstable();
        clusters.dedup();
        let mut prev_cluster = u32::MAX;
        // Right-to-left output comes in visual order: keep glyphs in
        // logical order here, so lines break correctly; [`visual`] turns
        // each line back.
        let mut order: Vec<usize> = (0..infos.len()).collect();
        if rtl {
            order.reverse();
        }
        for (info, pos) in order
            .into_iter()
            .filter_map(|i| infos.get(i).zip(out_pos.get(i)))
        {
            let c0 = info.cluster as usize;
            // `clusters` is sorted: a binary search keeps long runs linear
            // (a linear scan here made one long unbroken line quadratic).
            let next = clusters
                .get(clusters.partition_point(|&c| c <= info.cluster))
                .map_or(b - a, |&c| c as usize);
            let start = a + c0;
            let ch = para.text.get(start..).and_then(|t| t.chars().next());
            let new_cluster = info.cluster != prev_cluster;
            prev_cluster = info.cluster;
            para.glyphs.push(Glyph {
                font: font as u16,
                gid: info.glyph_id as u16,
                adv: pos.x_advance as f32 * scale,
                dx: pos.x_offset as f32 * scale,
                dy: pos.y_offset as f32 * scale + rise,
                size,
                link: span.link,
                strike: span.strike,
                chars: chars_of(para.text.get(start..a + next).unwrap_or_default()),
                brk: new_cluster && opps.binary_search(&start).is_ok(),
                space: ch.is_some_and(|c| c == ' ' || c == '\u{a0}' || c == '\u{3000}'),
                hard: false,
                level,
            });
        }
    }
}

/// The bidi embedding level of each byte of `text` (Unicode UAX 9).
fn bidi_levels(text: &str) -> Vec<u8> {
    let info = BidiInfo::new(text, None);
    if !info.has_rtl() {
        return vec![0; text.len()];
    }
    info.levels.iter().map(|l| l.number()).collect()
}

/// `runs` split wherever the bidi level changes.
fn split_levels(
    runs: &[(usize, usize, usize, usize)],
    levels: &[u8],
) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::with_capacity(runs.len());
    for &(font, si, a, b) in runs {
        let mut start = a;
        let mut prev = levels.get(a).copied();
        for i in a..b {
            let l = levels.get(i).copied();
            if l != prev {
                out.push((font, si, start, i));
                start = i;
                prev = l;
            }
        }
        out.push((font, si, start, b));
    }
    out
}

/// One line's glyphs in the order they are drawn, left to right (UAX 9 L2):
/// from the highest level down to the lowest odd one, every run at that
/// level or above is reversed.
pub fn visual(g: &[Glyph]) -> Vec<Glyph> {
    let mut out = g.to_vec();
    let max = out.iter().map(|x| x.level).max().unwrap_or(0);
    let Some(low) = out.iter().map(|x| x.level).filter(|l| l % 2 == 1).min() else {
        return out;
    };
    for lvl in (low..=max).rev() {
        let mut i = 0;
        while i < out.len() {
            if out.get(i).is_some_and(|x| x.level >= lvl) {
                let s = i;
                while out.get(i).is_some_and(|x| x.level >= lvl) {
                    i += 1;
                }
                if let Some(run) = out.get_mut(s..i) {
                    run.reverse();
                }
            } else {
                i += 1;
            }
        }
    }
    out
}

/// Greedy line breaking at `width` points. Spaces may hang past the edge.
/// Text with no break opportunity is split between glyphs.
pub fn break_lines(g: &[Glyph], width: f32) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut w = 0f32;
    let mut opp: Option<usize> = None;
    let mut i = 0usize;
    let finish = |lines: &mut Vec<Line>, s: usize, e: usize| {
        let mut end = e;
        while end > s && g.get(end - 1).is_some_and(|x| x.space) {
            end -= 1;
        }
        let width = g
            .get(s..end)
            .unwrap_or_default()
            .iter()
            .map(|x| x.adv)
            .sum();
        lines.push(Line {
            start: s,
            end,
            width,
        });
    };
    while let Some(gl) = g.get(i) {
        if gl.hard {
            finish(&mut lines, start, i);
            start = i + 1;
            w = 0.0;
            opp = None;
            i += 1;
            continue;
        }
        if gl.brk && i > start {
            opp = Some(i);
        }
        if !gl.space && w + gl.adv > width + 0.01 && i > start {
            let at = opp.filter(|o| *o > start).unwrap_or(i);
            finish(&mut lines, start, at);
            start = at;
            opp = None;
            w = g
                .get(start..i)
                .unwrap_or_default()
                .iter()
                .map(|x| x.adv)
                .sum();
        }
        w += gl.adv;
        i += 1;
    }
    if start < g.len() {
        finish(&mut lines, start, g.len());
    }
    lines
}

/// Width of the text set on one line (hard breaks still split it).
pub fn natural_width(g: &[Glyph]) -> f32 {
    break_lines(g, f32::INFINITY)
        .iter()
        .map(|l| l.width)
        .fold(0.0, f32::max)
}

/// Width of the longest piece that cannot be split at a break opportunity.
pub fn min_width(g: &[Glyph]) -> f32 {
    let mut best = 0f32;
    let mut cur = 0f32;
    let mut spaces = 0f32;
    for gl in g {
        if gl.brk || gl.hard {
            best = best.max(cur);
            cur = 0.0;
            spaces = 0.0;
        }
        if gl.space {
            spaces += gl.adv;
        } else {
            cur += spaces + gl.adv;
            spaces = 0.0;
        }
    }
    best.max(cur)
}
