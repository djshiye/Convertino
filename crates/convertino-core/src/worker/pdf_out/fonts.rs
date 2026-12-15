//! Finding and loading system fonts.
//!
//! Fonts are found at run time under the usual font folders. Only the
//! `name` table of a candidate is read to classify it; whole files are read
//! only for the fonts that are used.

use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::info::{self, Info};

/// Where system fonts live, on the host and inside Flatpak.
pub const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    "/app/share/fonts",
];

/// Preferred sans families, best first.
const SANS: &[&str] = &[
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Liberation Sans",
    "Inter",
    "Open Sans",
    "Roboto",
    "Arimo",
    "Arial",
    "FreeSans",
    "Carlito",
];
/// Preferred monospace families, best first.
const MONO: &[&str] = &[
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Cousine",
    "Source Code Pro",
    "Courier New",
    "FreeMono",
];
/// Families tried first when a glyph is missing from the main fonts.
const FALLBACKS: &[&str] = &["dejavusans", "notosans", "freesans", "unifont", "symbola"];

/// Most files looked at when classifying fonts.
const MAX_CANDIDATES: usize = 20_000;
/// Largest font file read.
const MAX_FONT_BYTES: u64 = 48 * 1024 * 1024;
/// Most fallback files read in full for one document.
const MAX_FALLBACK_READS: usize = 48;
const MAX_DEPTH: usize = 8;

/// One font file read into memory.
pub struct FontFile {
    pub data: Arc<Vec<u8>>,
    pub index: u32,
    pub info: Info,
    pub hb: harfrust::Font,
}

impl FontFile {
    /// The glyph that draws `c`, if the font has one.
    pub fn glyph(&self, c: char) -> Option<u16> {
        let g = self.hb.charmap().map_unicode(c as u32)?;
        u16::try_from(g.to_u32()).ok()
    }
}

/// A candidate font on disk, classified by its name table.
#[derive(Debug, Clone)]
struct Candidate {
    path: PathBuf,
    family: String,
    bold: bool,
    italic: bool,
}

/// The fonts chosen for a document.
pub struct FontSet {
    pub files: Vec<FontFile>,
    /// Sans regular, bold, italic, bold italic: indexes into `files`.
    pub sans: [usize; 4],
    /// The same for monospace.
    pub mono: [usize; 4],
    /// Fonts consulted, in order, for glyphs the main fonts lack.
    pub fallbacks: Vec<usize>,
}

/// Which of the four styles of a family.
pub fn slot(bold: bool, italic: bool) -> usize {
    usize::from(bold) + 2 * usize::from(italic)
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_CANDIDATES {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            collect(&p, depth + 1, out);
        } else if (t.is_file() || t.is_symlink())
            && p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
        {
            out.push(p);
        }
    }
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    let s = b.get(at..at + 2)?;
    Some(usize::from(u16::from_be_bytes([*s.first()?, *s.get(1)?])))
}

fn be32(b: &[u8], at: usize) -> Option<u64> {
    let s: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
    Some(u64::from(u32::from_be_bytes(s)))
}

/// The raw `name` table of the first face in a file, read without loading
/// the glyph data.
fn read_name_table(path: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    if f.metadata().ok()?.len() > MAX_FONT_BYTES {
        return None;
    }
    let mut head = vec![0u8; 12];
    f.read_exact(&mut head).ok()?;
    if head.get(..4)? == b"ttcf" {
        let mut off = [0u8; 16];
        f.read_exact(&mut off).ok()?;
        f.seek(SeekFrom::Start(be32(&off, 4)?)).ok()?;
        f.read_exact(&mut head).ok()?;
    }
    let n = be16(&head, 4)?.min(64);
    let mut dir = vec![0u8; n * 16];
    f.read_exact(&mut dir).ok()?;
    for i in 0..n {
        if dir.get(i * 16..i * 16 + 4)? == b"name" {
            let off = be32(&dir, i * 16 + 8)?;
            let len = be32(&dir, i * 16 + 12)?;
            if len > 1 << 20 {
                return None;
            }
            f.seek(SeekFrom::Start(off)).ok()?;
            let mut t = vec![0u8; usize::try_from(len).ok()?];
            f.read_exact(&mut t).ok()?;
            return Some(t);
        }
    }
    None
}

fn classify(path: &Path) -> Option<Candidate> {
    let raw = read_name_table(path)?;
    let all = info::names(&raw);
    let get = |id: u16| {
        all.iter()
            .find(|(i, s)| *i == id && !s.is_empty())
            .map(|(_, s)| s.clone())
    };
    let family = get(16).or_else(|| get(1))?;
    let sub = get(17)
        .or_else(|| get(2))
        .unwrap_or_default()
        .to_lowercase();
    let mut bold = false;
    let mut italic = false;
    for tok in sub.split_whitespace() {
        match tok {
            "regular" | "book" | "roman" | "normal" => {}
            "bold" => bold = true,
            "italic" | "oblique" => italic = true,
            _ => return None,
        }
    }
    Some(Candidate {
        path: path.to_owned(),
        family,
        bold,
        italic,
    })
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The four styles of `family`, regular first, by looking at files whose
/// names start like the family.
fn family_slots(paths: &[PathBuf], family: &str) -> Option<[Option<Candidate>; 4]> {
    let key = norm(family);
    let mut slots: [Option<Candidate>; 4] = [None, None, None, None];
    for p in paths {
        let stem = norm(p.file_stem().and_then(|s| s.to_str()).unwrap_or(""));
        if !stem.starts_with(&key) {
            continue;
        }
        let Some(c) = classify(p) else { continue };
        if !c.family.eq_ignore_ascii_case(family) {
            continue;
        }
        let s = slot(c.bold, c.italic);
        if let Some(cell) = slots.get_mut(s) {
            cell.get_or_insert(c);
        }
    }
    slots[0].is_some().then_some(slots)
}

fn load(path: &Path) -> Option<FontFile> {
    if std::fs::metadata(path).ok()?.len() > MAX_FONT_BYTES {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let info = Info::parse(&data, 0)?;
    let data = Arc::new(data);
    let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = data.clone();
    let hb = harfrust::Font::new(blob, 0)?;
    Some(FontFile {
        data,
        index: 0,
        info,
        hb,
    })
}

/// Picks the first family of `wanted` that has a regular face (preferring
/// complete ones) and loads its four slots.
fn pick(paths: &[PathBuf], wanted: &[&str], files: &mut Vec<FontFile>) -> Option<[usize; 4]> {
    let mut best: Option<([Option<Candidate>; 4], usize)> = None;
    for w in wanted {
        let Some(slots) = family_slots(paths, w) else {
            continue;
        };
        let have = slots.iter().flatten().count();
        if have == 4 {
            best = Some((slots, have));
            break;
        }
        if best.as_ref().is_none_or(|(_, h)| have > *h) {
            best = Some((slots, have));
        }
    }
    let (slots, _) = best?;
    let mut idx = [usize::MAX; 4];
    for (i, s) in slots.iter().enumerate() {
        if let Some(f) = s.as_ref().and_then(|c| load(&c.path)) {
            files.push(f);
            if let Some(cell) = idx.get_mut(i) {
                *cell = files.len() - 1;
            }
        }
    }
    let regular = *idx.first()?;
    if regular == usize::MAX {
        return None;
    }
    for i in 1..4 {
        // A missing bold or italic face falls back to the closest one.
        let alt = match i {
            3 => idx
                .get(1)
                .copied()
                .filter(|v| *v != usize::MAX)
                .or_else(|| idx.get(2).copied()),
            _ => None,
        };
        if let Some(cell) = idx.get_mut(i).filter(|c| **c == usize::MAX) {
            *cell = alt.filter(|v| *v != usize::MAX).unwrap_or(regular);
        }
    }
    Some(idx)
}

fn covers(file: &FontFile, c: char) -> bool {
    file.glyph(c).is_some()
}

impl FontSet {
    /// Chooses fonts for text that uses the characters `chars`. `None` when
    /// the system has no usable font at all.
    pub fn find(dirs: &[&str], chars: &BTreeSet<char>) -> Option<FontSet> {
        let mut paths = Vec::new();
        for d in dirs {
            collect(Path::new(d), 0, &mut paths);
        }
        paths.sort();
        let mut files = Vec::new();
        let sans = match pick(&paths, SANS, &mut files) {
            Some(s) => s,
            None => Self::any_font(&paths, &mut files)?,
        };
        let mono = pick(&paths, MONO, &mut files).unwrap_or(sans);
        let mut set = FontSet {
            files,
            sans,
            mono,
            fallbacks: Vec::new(),
        };
        set.add_fallbacks(&paths, chars);
        Some(set)
    }

    /// The first loadable face, when no preferred family exists.
    fn any_font(paths: &[PathBuf], files: &mut Vec<FontFile>) -> Option<[usize; 4]> {
        for p in paths.iter().take(400) {
            if let Some(f) = load(p) {
                files.push(f);
                let i = files.len() - 1;
                return Some([i; 4]);
            }
        }
        None
    }

    fn lacks(&self, c: char) -> bool {
        // Only the body font counts: a monospaced font that happens to
        // hold a script (DejaVu Sans Mono has unjoined Arabic) must not stop
        // a proper font for it from being loaded.
        !std::iter::once(&self.sans[0])
            .chain(self.fallbacks.iter())
            .any(|i| self.files.get(*i).is_some_and(|f| covers(f, c)))
    }

    /// Loads extra fonts for characters the main fonts cannot draw.
    fn add_fallbacks(&mut self, paths: &[PathBuf], chars: &BTreeSet<char>) {
        let mut missing: Vec<char> = chars
            .iter()
            .copied()
            .filter(|c| !c.is_control() && self.lacks(*c))
            .collect();
        if missing.is_empty() {
            return;
        }
        let mut order: Vec<&PathBuf> = paths.iter().collect();
        // Preferred families first, and within each the plain upright face
        // before bold, italic, condensed or monospaced ones.
        let rank = |p: &PathBuf| {
            let s = norm(p.file_stem().and_then(|s| s.to_str()).unwrap_or(""));
            let family = FALLBACKS
                .iter()
                .position(|f| s.starts_with(f))
                .unwrap_or(FALLBACKS.len());
            let styled = ["bold", "italic", "oblique", "condensed", "mono", "light"]
                .iter()
                .filter(|w| s.contains(*w))
                .count();
            (family, styled)
        };
        order.sort_by_key(|p| rank(p));
        for p in order.into_iter().take(MAX_FALLBACK_READS) {
            if missing.is_empty() {
                break;
            }
            let Some(f) = load(p) else { continue };
            let before = missing.len();
            missing.retain(|c| !covers(&f, *c));
            if missing.len() < before {
                self.files.push(f);
                self.fallbacks.push(self.files.len() - 1);
            }
        }
    }
}
