//! The few font facts the writer needs, read straight from the tables of
//! an OpenType file (sfnt) with bounds-checked slicing.

/// Reads a big-endian u16 at `at`.
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([*s.first()?, *s.get(1)?]))
}

fn i16_at(b: &[u8], at: usize) -> Option<i16> {
    u16_at(b, at).map(|v| v as i16)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let s: [u8; 4] = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(s))
}

/// The bytes of table `tag` of the font at `index` in `data`.
pub fn table<'a>(data: &'a [u8], index: u32, tag: &[u8; 4]) -> Option<&'a [u8]> {
    let mut base = 0usize;
    if data.get(..4)? == b"ttcf" {
        let count = u32_at(data, 8)?;
        if index >= count {
            return None;
        }
        base = u32_at(data, 12usize.checked_add((index as usize).checked_mul(4)?)?)? as usize;
    }
    let n = usize::from(u16_at(data, base.checked_add(4)?)?);
    for i in 0..n.min(128) {
        let rec = base.checked_add(12 + i * 16)?;
        if data.get(rec..rec + 4)? == tag {
            let off = u32_at(data, rec + 8)? as usize;
            let len = u32_at(data, rec + 12)? as usize;
            return data.get(off..off.checked_add(len)?);
        }
    }
    None
}

/// Name strings (id, text) from a `name` table.
pub fn names(t: &[u8]) -> Vec<(u16, String)> {
    let mut out = Vec::new();
    let (Some(count), Some(str_off)) = (u16_at(t, 2), u16_at(t, 4)) else {
        return out;
    };
    for i in 0..usize::from(count).min(512) {
        let r = 6 + i * 12;
        let (Some(plat), Some(id), Some(len), Some(off)) = (
            u16_at(t, r),
            u16_at(t, r + 6),
            u16_at(t, r + 8),
            u16_at(t, r + 10),
        ) else {
            break;
        };
        let start = usize::from(str_off) + usize::from(off);
        let Some(raw) = t.get(start..start + usize::from(len)) else {
            continue;
        };
        let s = match plat {
            0 | 3 => {
                let units: Vec<u16> = (0..raw.len() / 2)
                    .filter_map(|i| u16_at(raw, i * 2))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            1 => raw.iter().map(|b| char::from(*b)).collect(),
            _ => continue,
        };
        out.push((id, s));
    }
    out
}

/// What the PDF writer needs to know about a font.
#[derive(Debug, Clone)]
pub struct Info {
    pub units_per_em: u16,
    pub bbox: [i16; 4],
    pub ascender: i16,
    pub descender: i16,
    pub cap_height: i16,
    pub italic_angle: f32,
    pub mono: bool,
    pub italic: bool,
    pub truetype: bool,
    pub ps_name: String,
    hmtx: (usize, usize),
    num_h_metrics: usize,
}

impl Info {
    /// Reads the facts, or `None` when the font lacks a needed table.
    pub fn parse(data: &[u8], index: u32) -> Option<Info> {
        let head = table(data, index, b"head")?;
        let hhea = table(data, index, b"hhea")?;
        let hmtx = table(data, index, b"hmtx")?;
        let units_per_em = u16_at(head, 18)?;
        if units_per_em == 0 {
            return None;
        }
        let hmtx_start = hmtx.as_ptr() as usize - data.as_ptr() as usize;
        let ascender = i16_at(hhea, 4)?;
        let post = table(data, index, b"post");
        let os2 = table(data, index, b"OS/2");
        let cap = os2
            .filter(|o| u16_at(o, 0).is_some_and(|v| v >= 2))
            .and_then(|o| i16_at(o, 88))
            .filter(|c| *c > 0)
            .unwrap_or(ascender);
        let ps_name = table(data, index, b"name")
            .map(names)
            .unwrap_or_default()
            .into_iter()
            .find(|(id, s)| *id == 6 && !s.is_empty())
            .map(|(_, s)| {
                s.chars()
                    .filter(char::is_ascii_alphanumeric)
                    .take(40)
                    .collect()
            })
            .unwrap_or_default();
        Some(Info {
            units_per_em,
            bbox: [
                i16_at(head, 36)?,
                i16_at(head, 38)?,
                i16_at(head, 40)?,
                i16_at(head, 42)?,
            ],
            ascender,
            descender: i16_at(hhea, 6)?,
            cap_height: cap,
            italic_angle: post
                .and_then(|p| u32_at(p, 4))
                .map_or(0.0, |v| (v as i32) as f32 / 65536.0),
            mono: post.and_then(|p| u32_at(p, 12)).is_some_and(|v| v != 0),
            italic: u16_at(head, 44).is_some_and(|m| m & 2 != 0),
            truetype: table(data, index, b"glyf").is_some(),
            ps_name,
            hmtx: (hmtx_start, hmtx.len()),
            num_h_metrics: usize::from(u16_at(hhea, 34)?),
        })
    }

    /// Advance width of glyph `gid` in font units.
    pub fn advance(&self, data: &[u8], gid: u16) -> Option<u16> {
        let n = self.num_h_metrics;
        if n == 0 {
            return None;
        }
        let i = usize::from(gid).min(n - 1);
        let (start, len) = self.hmtx;
        if i * 4 + 2 > len {
            return None;
        }
        u16_at(data, start + i * 4)
    }
}
