//! Writing laid-out pages as a PDF with embedded, subsetted fonts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use pdf_writer::types::{ActionType, AnnotationType, CidFontType, FontFlags, SystemInfo};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use subsetter::GlyphRemapper;

use super::fonts::{FontFile, FontSet};
use super::image::{PdfImage, Samples};
use super::page::{BLACK, LINK_RGB, Op, Page};
use super::text::{Glyph, NO_LINK};
use crate::protocol::WorkerError;

/// A font as used by the pages.
struct Used<'a> {
    file: &'a FontFile,
    remap: GlyphRemapper,
    /// New glyph number to the text it stands for.
    unicode: BTreeMap<u16, [char; 3]>,
    /// Original glyph number to the text it stands for here.
    by_gid: HashMap<u16, [char; 3]>,
}

/// Copies of one font, each with its own text map. A glyph drawn for two
/// different texts (a bracket mirrored in right-to-left text is the other
/// bracket's glyph) goes into another copy, so copied text stays right.
const MAX_COPIES: u32 = 4;

/// The font file behind a font key (the low 16 bits; the rest is the copy).
fn file_of(key: u32) -> usize {
    (key & 0xFFFF) as usize
}

pub(super) fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::fast());
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

fn fin(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// Percent-encodes what a PDF URI string cannot hold.
fn uri_bytes(u: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for b in u.bytes() {
        if b.is_ascii_graphic() {
            out.push(b);
        } else {
            out.extend(format!("%{b:02X}").bytes());
        }
    }
    out
}

fn tag(n: usize) -> String {
    let mut n = n + 1;
    let mut s = String::new();
    for _ in 0..6 {
        s.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    s
}

/// Key of a run of glyphs drawn with one font, size and colour.
type SegKey = (u32, u32, u32);

struct Writer<'a> {
    used: BTreeMap<u32, Used<'a>>,
    set: &'a FontSet,
}

impl<'a> Writer<'a> {
    /// The key of the first copy of font `font` that can draw `gid` for
    /// `chars`.
    fn copy_for(&self, font: u16, gid: u16, chars: [char; 3]) -> u32 {
        let mut key = u32::from(font);
        for copy in 0..MAX_COPIES {
            key = u32::from(font) | (copy << 16);
            match self.used.get(&key).and_then(|u| u.by_gid.get(&gid)) {
                Some(c) if *c != chars => continue,
                _ => break,
            }
        }
        key
    }

    fn font(&mut self, i: u32) -> Option<&mut Used<'a>> {
        if !self.used.contains_key(&i) {
            let f = self.set.files.get(file_of(i))?;
            let mut remap = GlyphRemapper::new();
            remap.remap(0);
            self.used.insert(
                i,
                Used {
                    file: f,
                    remap,
                    unicode: BTreeMap::new(),
                    by_gid: HashMap::new(),
                },
            );
        }
        self.used.get_mut(&i)
    }

    /// The content stream of a page.
    fn content(&mut self, page: &Page) -> Vec<u8> {
        let mut c = Content::new();
        for op in page.back.iter().chain(&page.ops) {
            match op {
                Op::Rect {
                    x,
                    y,
                    w,
                    h,
                    fill,
                    stroke,
                } => {
                    c.save_state();
                    let (x, w, h) = (fin(*x), fin(*w), fin(*h));
                    let top = fin(page.h - y - h);
                    if let Some([r, g, b]) = fill {
                        c.set_fill_rgb(*r, *g, *b).rect(x, top, w, h).fill_nonzero();
                    }
                    if let Some(([r, g, b], lw)) = stroke {
                        c.set_stroke_rgb(*r, *g, *b).set_line_width(*lw);
                        if h == 0.0 {
                            c.move_to(x, top).line_to(x + w, top).stroke();
                        } else {
                            c.rect(x, top, w, h).stroke();
                        }
                    }
                    c.restore_state();
                }
                Op::Text { x, y, glyphs } => self.text(&mut c, page.h, *x, *y, glyphs),
                Op::Image { x, y, w, h, id } => {
                    let (x, w, h) = (fin(*x), fin(*w), fin(*h));
                    c.save_state();
                    c.transform([w, 0.0, 0.0, h, x, fin(page.h - y - h)]);
                    c.x_object(Name(format!("Im{id}").as_bytes()));
                    c.restore_state();
                }
                Op::Link { .. } => {}
            }
        }
        c.finish().to_vec()
    }

    fn text(&mut self, c: &mut Content, ph: f32, x: f32, y: f32, glyphs: &[Glyph]) {
        let mut cx = x;
        let mut seg: Vec<(u16, f32)> = Vec::new();
        let mut seg_key: Option<SegKey> = None;
        let (mut seg_x, mut seg_y) = (x, y);
        // Struck-through runs: where each starts and ends, size and colour.
        let mut lines: Vec<(f32, f32, f32, bool)> = Vec::new();
        let mut open: Option<f32> = None;
        for g in glyphs.iter().filter(|g| !g.hard) {
            if g.strike && open.is_none() {
                open = Some(cx);
            } else if !g.strike
                && let Some(from) = open.take()
            {
                lines.push((from, cx, g.size, g.link != NO_LINK));
            }
            let font = self.copy_for(g.font, g.gid, g.chars);
            let key = (font, g.size.to_bits(), g.link);
            let shifted = g.dx != 0.0 || g.dy != 0.0;
            if seg_key != Some(key) || shifted {
                self.flush(c, ph, &mut seg, seg_key, (seg_x, seg_y));
                seg_key = Some(key);
                seg_x = cx + g.dx;
                seg_y = y - g.dy;
            }
            let Some(u) = self.font(font) else {
                cx += g.adv;
                continue;
            };
            let new = u.remap.remap(g.gid);
            u.unicode.entry(new).or_insert(g.chars);
            u.by_gid.entry(g.gid).or_insert(g.chars);
            let em = f32::from(u.file.info.units_per_em.max(1));
            let nominal = u
                .file
                .info
                .advance(&u.file.data, g.gid)
                .map_or(g.adv, |a| f32::from(a) * g.size / em);
            let adj = -(g.adv - nominal) / g.size.max(0.1) * 1000.0;
            seg.push((new, if adj.abs() > 0.4 { adj } else { 0.0 }));
            cx += g.adv;
            if shifted {
                self.flush(c, ph, &mut seg, seg_key, (seg_x, seg_y));
                seg_key = None;
            }
        }
        self.flush(c, ph, &mut seg, seg_key, (seg_x, seg_y));
        if let (Some(from), Some(last)) = (open, glyphs.iter().rfind(|g| !g.hard)) {
            lines.push((from, cx, last.size, last.link != NO_LINK));
        }
        for (from, to, size, link) in lines {
            // A thin rule at about mid x-height, in the text's colour.
            let [r, g, b] = if link { LINK_RGB } else { BLACK };
            let at = fin(ph - y + size * 0.28);
            c.save_state()
                .set_stroke_rgb(r, g, b)
                .set_line_width((size * 0.06).max(0.4))
                .move_to(fin(from), at)
                .line_to(fin(to), at)
                .stroke();
            c.restore_state();
        }
    }

    fn flush(
        &mut self,
        c: &mut Content,
        ph: f32,
        seg: &mut Vec<(u16, f32)>,
        key: Option<SegKey>,
        (x, y): (f32, f32),
    ) {
        let Some((font, size, link)) = key else {
            seg.clear();
            return;
        };
        if seg.is_empty() {
            return;
        }
        let name = format!("F{font}");
        let [r, g, b] = if link == NO_LINK { BLACK } else { LINK_RGB };
        c.begin_text()
            .set_font(Name(name.as_bytes()), f32::from_bits(size))
            .set_fill_rgb(r, g, b)
            .set_text_matrix([1.0, 0.0, 0.0, 1.0, fin(x), fin(ph - y)]);
        {
            let mut sp = c.show_positioned();
            let mut items = sp.items();
            let mut buf: Vec<u8> = Vec::new();
            for (gid, adj) in seg.iter() {
                buf.extend(gid.to_be_bytes());
                if *adj != 0.0 {
                    items.show(Str(&buf));
                    buf.clear();
                    items.adjust(*adj);
                }
            }
            if !buf.is_empty() {
                items.show(Str(&buf));
            }
        }
        c.end_text();
        seg.clear();
    }
}

/// Writes the finished PDF.
pub fn write(
    pages: &[Page],
    links: &[String],
    set: &FontSet,
    title: &str,
    images: &[PdfImage],
) -> Result<Vec<u8>, WorkerError> {
    let mut w = Writer {
        used: BTreeMap::new(),
        set,
    };
    let streams: Vec<Vec<u8>> = pages.iter().map(|p| deflate(&w.content(p))).collect();

    let mut pdf = Pdf::new();
    let (catalog, tree, info) = (Ref::new(1), Ref::new(2), Ref::new(3));
    let mut next = 4;
    let mut alloc = || {
        next += 1;
        Ref::new(next - 1)
    };
    let mut font_refs: HashMap<u32, Ref> = HashMap::new();
    for (idx, used) in &w.used {
        let r = embed_font(&mut pdf, &mut alloc, *idx, used, set)?;
        font_refs.insert(*idx, r);
    }

    let mut image_refs: HashMap<usize, Ref> = HashMap::new();
    let used_images: BTreeSet<usize> = pages
        .iter()
        .flat_map(|p| p.ops.iter())
        .filter_map(|op| match op {
            Op::Image { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    for id in used_images {
        if let Some(img) = images.get(id) {
            image_refs.insert(id, embed_image(&mut pdf, &mut alloc, img));
        }
    }

    let page_refs: Vec<Ref> = pages.iter().map(|_| alloc()).collect();
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree)
        .kids(page_refs.iter().copied())
        .count(page_refs.len() as i32);
    pdf.document_info(info)
        .title(TextStr(title))
        .producer(TextStr("Convertino"));
    for ((page, &pref), stream) in pages.iter().zip(&page_refs).zip(&streams) {
        let content = alloc();
        let mut annots = Vec::new();
        for op in &page.ops {
            if let Op::Link {
                x,
                y,
                w: lw,
                h,
                link,
            } = op
            {
                let Some(url) = links.get(*link as usize) else {
                    continue;
                };
                let a = alloc();
                let (x0, y0) = (fin(*x), fin(page.h - y - h));
                let mut an = pdf.annotation(a);
                an.subtype(AnnotationType::Link)
                    .rect(Rect::new(x0, y0, fin(x0 + lw), fin(y0 + h)))
                    .border(0.0, 0.0, 0.0, None);
                an.action()
                    .action_type(ActionType::Uri)
                    .uri(Str(&uri_bytes(url)));
                an.finish();
                annots.push(a);
            }
        }
        let mut p = pdf.page(pref);
        p.parent(tree)
            .media_box(Rect::new(0.0, 0.0, page.w, page.h))
            .contents(content);
        if !annots.is_empty() {
            p.annotations(annots.iter().copied());
        }
        let mut res = p.resources();
        let mut fonts = res.fonts();
        for (idx, r) in &font_refs {
            fonts.pair(Name(format!("F{idx}").as_bytes()), *r);
        }
        fonts.finish();
        let on_page: BTreeSet<usize> = page
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Image { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        if !on_page.is_empty() {
            let mut xo = res.x_objects();
            for id in on_page {
                if let Some(r) = image_refs.get(&id) {
                    xo.pair(Name(format!("Im{id}").as_bytes()), *r);
                }
            }
            xo.finish();
        }
        res.finish();
        p.finish();
        pdf.stream(content, stream).filter(Filter::FlateDecode);
    }
    Ok(pdf.finish())
}

/// Writes a picture (and its soft mask) as image XObjects.
fn embed_image(pdf: &mut Pdf, alloc: &mut impl FnMut() -> Ref, img: &PdfImage) -> Ref {
    let id = alloc();
    let (w, h) = (img.w as i32, img.h as i32);
    match &img.samples {
        Samples::Jpeg { bytes, gray } => {
            let mut x = pdf.image_xobject(id, bytes);
            x.width(w).height(h);
            x.filter(Filter::DctDecode);
            if *gray {
                x.color_space().device_gray();
            } else {
                x.color_space().device_rgb();
            }
            x.bits_per_component(8);
        }
        Samples::Flate { rgb, alpha } => {
            let mask = alpha.as_ref().map(|a| {
                let m = alloc();
                let mut x = pdf.image_xobject(m, a);
                x.width(w).height(h);
                x.filter(Filter::FlateDecode);
                x.color_space().device_gray();
                x.bits_per_component(8);
                x.finish();
                m
            });
            let mut x = pdf.image_xobject(id, rgb);
            x.width(w).height(h);
            x.filter(Filter::FlateDecode);
            x.color_space().device_rgb();
            x.bits_per_component(8);
            if let Some(m) = mask {
                x.s_mask(m);
            }
        }
    }
    id
}

fn embed_font(
    pdf: &mut Pdf,
    alloc: &mut impl FnMut() -> Ref,
    idx: u32,
    used: &Used<'_>,
    set: &FontSet,
) -> Result<Ref, WorkerError> {
    let file = set.files.get(file_of(idx)).ok_or(WorkerError::Failed)?;
    let subset =
        subsetter::subset(&file.data, file.index, &used.remap).map_err(|_| WorkerError::Failed)?;
    let info = &used.file.info;
    let truetype = info.truetype;
    let ps = &info.ps_name;
    let base = format!(
        "{}+{}",
        tag(idx as usize),
        if ps.is_empty() { "Font" } else { ps }
    );
    let (type0, cid, desc, ff, cmap) = (alloc(), alloc(), alloc(), alloc(), alloc());

    let k = 1000.0 / f32::from(info.units_per_em.max(1));
    let bb = info.bbox;
    let mut d = pdf.font_descriptor(desc);
    let mut flags = FontFlags::NON_SYMBOLIC;
    if info.mono {
        flags |= FontFlags::FIXED_PITCH;
    }
    if info.italic {
        flags |= FontFlags::ITALIC;
    }
    d.name(Name(base.as_bytes()))
        .flags(flags)
        .bbox(Rect::new(
            f32::from(bb[0]) * k,
            f32::from(bb[1]) * k,
            f32::from(bb[2]) * k,
            f32::from(bb[3]) * k,
        ))
        .italic_angle(info.italic_angle)
        .ascent(f32::from(info.ascender) * k)
        .descent(f32::from(info.descender) * k)
        .cap_height(f32::from(info.cap_height) * k)
        .stem_v(80.0);
    if truetype {
        d.font_file2(ff);
    } else {
        d.font_file3(ff);
    }
    d.finish();
    // CFF outlines go in as the bare CFF table (`CIDFontType0C`), not the
    // OpenType wrapper: Poppler (GNOME's viewer) scales wrapped CFF fonts
    // whose units per em are not 1000 wrongly, drawing glyphs many times too
    // large.
    let program = if truetype {
        subset.as_slice()
    } else {
        sfnt_table(&subset, *b"CFF ").ok_or(WorkerError::Failed)?
    };
    let packed = deflate(program);
    let mut stream = pdf.stream(ff, &packed);
    stream.filter(Filter::FlateDecode);
    if truetype {
        stream.pair(Name(b"Length1"), program.len() as i32);
    } else {
        stream.pair(Name(b"Subtype"), Name(b"CIDFontType0C"));
    }
    stream.finish();

    let sys = SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    };
    let mut c = pdf.cid_font(cid);
    c.subtype(if truetype {
        CidFontType::Type2
    } else {
        CidFontType::Type0
    })
    .base_font(Name(base.as_bytes()))
    .system_info(sys)
    .font_descriptor(desc)
    .default_width(0.0);
    if truetype {
        c.cid_to_gid_map_predefined(Name(b"Identity"));
    }
    let widths: Vec<f32> = used
        .remap
        .remapped_gids()
        .map(|old| {
            info.advance(&file.data, old)
                .map_or(0.0, |a| f32::from(a) * k)
        })
        .collect();
    c.widths().consecutive(0, widths);
    c.finish();

    let mut t = pdf.type0_font(type0);
    t.base_font(Name(base.as_bytes()))
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid)
        .to_unicode(cmap);
    t.finish();

    let mut um = pdf_writer::types::UnicodeCmap::new(Name(b"Adobe-Identity-UCS"), sys);
    for (gid, chars) in &used.unicode {
        let s: Vec<char> = chars.iter().copied().take_while(|c| *c != '\0').collect();
        if !s.is_empty() && *gid != 0 {
            um.pair_with_multiple(*gid, s);
        }
    }
    pdf.cmap(cmap, &um.finish());
    Ok(type0)
}

/// One table of an OpenType (sfnt) font file, found through its table
/// directory.
fn sfnt_table(font: &[u8], tag: [u8; 4]) -> Option<&[u8]> {
    let be16 = |at: usize| -> Option<usize> {
        let b = font.get(at..at + 2)?;
        Some(usize::from(u16::from_be_bytes([*b.first()?, *b.get(1)?])))
    };
    let be32 = |at: usize| -> Option<usize> {
        let b: [u8; 4] = font.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(b)).ok()
    };
    let tables = be16(4)?;
    (0..tables).find_map(|i| {
        let rec = 12 + 16 * i;
        if font.get(rec..rec + 4)? != tag {
            return None;
        }
        let (off, len) = (be32(rec + 8)?, be32(rec + 12)?);
        font.get(off..off.checked_add(len)?)
    })
}

#[cfg(test)]
mod sfnt_tests {
    use super::sfnt_table;

    #[test]
    fn tables_are_found_and_bounds_checked() {
        // Header with two records: "CFF " at 44 (4 bytes), "head" past the end.
        let mut f = vec![0u8; 48];
        f[4..6].copy_from_slice(&2u16.to_be_bytes());
        f[12..16].copy_from_slice(b"CFF ");
        f[20..24].copy_from_slice(&44u32.to_be_bytes());
        f[24..28].copy_from_slice(&4u32.to_be_bytes());
        f[28..32].copy_from_slice(b"head");
        f[36..40].copy_from_slice(&40u32.to_be_bytes());
        f[40..44].copy_from_slice(&100u32.to_be_bytes());
        f[44..48].copy_from_slice(b"abcd");
        assert_eq!(sfnt_table(&f, *b"CFF "), Some(&b"abcd"[..]));
        assert_eq!(sfnt_table(&f, *b"head"), None);
        assert_eq!(sfnt_table(&f, *b"glyf"), None);
        assert_eq!(sfnt_table(&[], *b"CFF "), None);
    }
}
