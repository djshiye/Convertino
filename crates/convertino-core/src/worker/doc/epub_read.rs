//! EPUB books to the document model: the chapters listed in the book's
//! reading order (its spine) are read as HTML, one after another, each
//! starting a new page. Pictures come from inside the book only; links to
//! anything outside it are never followed.

use std::io::{Cursor, Read};

use super::html_read;
use super::model::{Block, Document, MAX_PICTURE_BYTES, MAX_PICTURES};
use super::xml::{Ev, parse, part, part_bytes};
use crate::protocol::WorkerError;

/// Most chapters read from one book.
const MAX_CHAPTERS: usize = 5_000;

/// Most bytes unpacked from one book, chapters and pictures together. A
/// book past it is refused as too large before it can fill memory.
const MAX_BOOK_BYTES: u64 = 128 << 20;

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// Reads an EPUB 2 or 3 book.
pub fn read(data: &[u8], title: &str) -> Result<Document, WorkerError> {
    read_within(data, title, MAX_BOOK_BYTES)
}

/// Reads a book, unpacking at most `budget` bytes of it.
fn read_within(data: &[u8], title: &str, budget: u64) -> Result<Document, WorkerError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| WorkerError::Damaged)?;
    let opf_path = rootfile(&mut zip)?;
    let opf = part(&mut zip, &opf_path)?.ok_or(WorkerError::Damaged)?;
    let chapters = spine(&opf, dir_of(&opf_path))?;
    if chapters.is_empty() {
        return Err(WorkerError::Damaged);
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut pictures = 0usize;
    let mut left = budget.saturating_sub(opf.len() as u64);
    for path in chapters.iter().take(MAX_CHAPTERS) {
        let Some(html) = chapter_text(&mut zip, path, &mut left)? else {
            continue;
        };
        let dir = dir_of(path).to_owned();
        let mut resolve = |src: &str| -> Option<Vec<u8>> {
            if pictures >= MAX_PICTURES {
                return None;
            }
            let target = resolve_path(&dir, src)?;
            let max = MAX_PICTURE_BYTES.min(usize::try_from(left).unwrap_or(usize::MAX));
            let bytes = part_bytes(&mut zip, &target, max)?;
            left = left.saturating_sub(bytes.len() as u64);
            pictures += 1;
            Some(bytes)
        };
        let chapter = html_read::read_with(&html, title, &mut resolve)?;
        if chapter.blocks.is_empty() {
            continue;
        }
        if !blocks.is_empty() {
            blocks.push(Block::PageBreak);
        }
        blocks.extend(chapter.blocks);
    }
    Ok(Document {
        title: title.to_owned(),
        blocks,
    })
}

/// One chapter's text, counted against the book's budget `left`. A chapter
/// that would overrun it makes the whole book too large.
fn chapter_text(
    zip: &mut Zip<'_>,
    path: &str,
    left: &mut u64,
) -> Result<Option<String>, WorkerError> {
    let Ok(file) = zip.by_name(path) else {
        return Ok(None);
    };
    let limit = (*left).min(super::xml::MAX_PART);
    let mut buf = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|_| WorkerError::Damaged)?;
    if buf.len() as u64 > limit {
        return Err(WorkerError::TooLarge);
    }
    *left -= buf.len() as u64;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// The package document's path, from `META-INF/container.xml`.
fn rootfile(zip: &mut Zip<'_>) -> Result<String, WorkerError> {
    let xml = part(zip, "META-INF/container.xml")?.ok_or(WorkerError::Damaged)?;
    let mut found = None;
    parse(&xml, |ev| {
        if let Ev::Start(e) = ev
            && e.name == "rootfile"
            && found.is_none()
        {
            found = e.attr("full-path").map(str::to_owned);
        }
    })?;
    found.ok_or(WorkerError::Damaged)
}

/// The chapters in reading order, as paths inside the book.
fn spine(opf: &str, base: &str) -> Result<Vec<String>, WorkerError> {
    let mut items: Vec<(String, String, String)> = Vec::new();
    let mut order: Vec<String> = Vec::new();
    parse(opf, |ev| {
        if let Ev::Start(e) = ev {
            match e.name.as_str() {
                "item" => {
                    if let (Some(id), Some(href)) = (e.attr("id"), e.attr("href")) {
                        let mime = e.attr("media-type").unwrap_or("").to_owned();
                        items.push((id.to_owned(), href.to_owned(), mime));
                    }
                }
                "itemref" if e.attr("linear") != Some("no") => {
                    if let Some(id) = e.attr("idref") {
                        order.push(id.to_owned());
                    }
                }
                _ => {}
            }
        }
    })?;
    let items: std::collections::HashMap<String, (String, String)> = items
        .into_iter()
        .map(|(id, href, mime)| (id, (href, mime)))
        .collect();
    // Each chapter is read once, however often the spine lists it: a book
    // that repeats one large chapter thousands of times is refused work,
    // not thousands of copies.
    let mut seen = std::collections::HashSet::new();
    Ok(order
        .iter()
        .filter_map(|id| items.get(id))
        .filter(|(_, mime)| {
            matches!(
                mime.as_str(),
                "application/xhtml+xml" | "text/html" | "application/x-dtbook+xml" | ""
            )
        })
        .filter_map(|(href, _)| resolve_path(base, href))
        .filter(|path| seen.insert(path.clone()))
        .collect())
}

/// The folder part of a path inside the book ("OEBPS/" for "OEBPS/a.opf").
fn dir_of(path: &str) -> &str {
    path.rfind('/').and_then(|i| path.get(..=i)).unwrap_or("")
}

/// Resolves a relative link against `dir` inside the book. Web addresses,
/// absolute paths and links that climb out of the book give `None`.
fn resolve_path(dir: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next()?.trim();
    if href.is_empty() || href.contains(':') || href.starts_with('/') || href.contains('\\') {
        return None;
    }
    let href = percent_decode(href)?;
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in href.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(c);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use crate::worker::doc::model::{Inline, inline_text};
    use std::io::Write;

    /// A small book: two chapters in spine order (listed in the other order
    /// in the manifest), a picture in a sibling folder, a non-linear page,
    /// and links that try to leave the book.
    pub(crate) fn book(png: &[u8]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let stored = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            z.start_file("mimetype", stored).unwrap();
            z.write_all(b"application/epub+zip").unwrap();
            let opt = zip::write::SimpleFileOptions::default();
            let mut put = |name: &str, data: &[u8]| {
                z.start_file(name, opt).unwrap();
                z.write_all(data).unwrap();
            };
            put(
                "META-INF/container.xml",
                br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            );
            put(
                "OEBPS/content.opf",
                br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest>
<item id="c2" href="text/ch%202.xhtml" media-type="application/xhtml+xml"/>
<item id="c1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="notes" href="text/notes.xhtml" media-type="application/xhtml+xml"/>
<item id="pic" href="images/pic.png" media-type="image/png"/>
</manifest><spine><itemref idref="c1"/><itemref idref="notes" linear="no"/><itemref idref="c2"/></spine></package>"#,
            );
            put(
                "OEBPS/text/ch1.xhtml",
                "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>Chapter One</h1><p>Zoë opens the <em>book</em>.</p><img src=\"../images/pic.png\" alt=\"A map\"/><img src=\"../../../etc/passwd\" alt=\"Escape\"/><img src=\"https://example.com/x.png\" alt=\"Web\"/></body></html>".as_bytes(),
            );
            put(
                "OEBPS/text/ch 2.xhtml",
                br#"<html><body><h1>Chapter Two</h1><ul><li>first</li><li>second</li></ul></body></html>"#,
            );
            put(
                "OEBPS/text/notes.xhtml",
                br#"<html><body><p>Not in the reading order.</p></body></html>"#,
            );
            put("OEBPS/images/pic.png", png);
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::from_pixel(12, 12, image::Rgb([200, 30, 30]))
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn chapters_follow_the_spine_with_pictures_from_the_book() {
        let doc = read(&book(&png()), "Book").unwrap();
        let heads: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Heading(1, i) => Some(inline_text(i)),
                _ => None,
            })
            .collect();
        assert_eq!(heads, ["Chapter One", "Chapter Two"]);
        assert_eq!(
            doc.blocks
                .iter()
                .filter(|b| matches!(b, Block::PageBreak))
                .count(),
            1,
            "each chapter starts a page"
        );
        let pics: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Image(p) => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(pics.len(), 3, "{pics:?}");
        assert!(pics[0].data.is_some() && pics[0].alt == "A map");
        assert!(pics[1].data.is_none(), "no climbing out of the book");
        assert!(pics[2].data.is_none(), "nothing is fetched");
        let text = format!("{:?}", doc.blocks);
        assert!(!text.contains("Not in the reading order"));
        assert!(doc.blocks.iter().any(|b| matches!(b,
            Block::Paragraph(i) if i.iter().any(|x| matches!(x, Inline::Emph(_))))));
    }

    #[test]
    fn paths_stay_inside_the_book() {
        assert_eq!(
            resolve_path("OEBPS/text/", "../images/a%20b.png").as_deref(),
            Some("OEBPS/images/a b.png")
        );
        assert_eq!(resolve_path("", "a.xhtml#top").as_deref(), Some("a.xhtml"));
        assert_eq!(resolve_path("OEBPS/", "../../x"), None);
        assert_eq!(resolve_path("OEBPS/", "/etc/passwd"), None);
        assert_eq!(resolve_path("OEBPS/", "file:///etc/passwd"), None);
        assert_eq!(resolve_path("OEBPS/", "bad%zz"), None);
    }

    #[test]
    fn broken_books_are_refused_cleanly() {
        assert_eq!(read(b"not a zip", "t"), Err(WorkerError::Damaged));
        let mut b = book(&png());
        // Damage every byte after the first entries: never a panic.
        for i in (200..b.len()).step_by(97) {
            b[i] ^= 0x5a;
            let _ = read(&b, "t");
        }
    }

    #[test]
    fn a_repeated_chapter_is_read_once() {
        let refs = "<itemref idref=\"c\"/><itemref idref=\"d\"/>".repeat(20_000);
        let opf = format!(
            "<package><manifest><item id=\"c\" href=\"big.xhtml\" media-type=\"application/xhtml+xml\"/><item id=\"d\" href=\"./big.xhtml\" media-type=\"application/xhtml+xml\"/></manifest><spine>{refs}</spine></package>"
        );
        let t = std::time::Instant::now();
        assert_eq!(spine(&opf, "").unwrap(), ["big.xhtml"]);
        assert!(t.elapsed().as_millis() < 500, "{:?}", t.elapsed());
    }

    #[test]
    fn a_book_past_its_byte_budget_is_too_large() {
        let b = book(&png());
        let whole = b.len() as u64 * 4;
        assert!(read_within(&b, "Book", whole).is_ok());
        // The package document fits, the chapters do not.
        assert_eq!(read_within(&b, "Book", 1_000), Err(WorkerError::TooLarge));
    }
}
