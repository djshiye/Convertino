//! The document model as a PDF, laid out in-process by Typst.
//!
//! The Typst "world" gives the compiler nothing but the generated source and
//! the system fonts: every other file access is refused, there are no
//! packages and no network.

use std::path::Path;

use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_kit::fonts::{FontStore, scan};
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;

use super::model::Document;
use super::typst_markup::markup;
use crate::protocol::WorkerError;

/// Where system fonts live, on the host and inside Flatpak.
const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    "/app/share/fonts",
];

/// Preferred families for text, in order; the first installed ones are used.
const TEXT_FONTS: &[&str] = &[
    "Noto Sans",
    "Cantarell",
    "Inter",
    "DejaVu Sans",
    "Liberation Sans",
    "Open Sans",
    "Roboto",
    "Arial",
    "FreeSans",
];
/// Preferred families for code.
const MONO_FONTS: &[&str] = &[
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Source Code Pro",
    "Courier New",
    "FreeMono",
];

struct PdfWorld {
    library: LazyHash<Library>,
    fonts: FontStore,
    main: FileId,
    source: Source,
}

impl World for PdfWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }

    fn main(&self) -> FileId {
        self.main
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main {
            Ok(self.source.clone())
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main {
            Ok(Bytes::from_string(self.source.text().to_owned()))
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

fn load_fonts() -> FontStore {
    let mut store = FontStore::new();
    for dir in FONT_DIRS {
        if Path::new(dir).is_dir() {
            store.extend(scan(Path::new(dir)));
        }
    }
    store
}

/// The first of `wanted` that is installed (case-insensitive), then others.
fn pick(families: &[String], wanted: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in wanted {
        if let Some(f) = families.iter().find(|f| f.eq_ignore_ascii_case(w)) {
            out.push(f.clone());
        }
    }
    out
}

/// Lays out `doc` and returns the PDF bytes.
pub fn write(doc: &Document) -> Result<Vec<u8>, WorkerError> {
    pdf_of(&world_for(doc)?)
}

fn pdf_of(world: &PdfWorld) -> Result<Vec<u8>, WorkerError> {
    let compiled = typst::compile::<PagedDocument>(world);
    let paged = compiled.output.map_err(|errors| {
        if std::env::var_os("CONVERTINO_DEBUG").is_some() {
            for e in &errors {
                eprintln!("typst: {}", e.message);
            }
        }
        WorkerError::Failed
    })?;
    typst_pdf::pdf(&paged, &PdfOptions::default()).map_err(|_| WorkerError::Failed)
}

fn world_for(doc: &Document) -> Result<PdfWorld, WorkerError> {
    let fonts = load_fonts();
    let mut families: Vec<String> = fonts.book().families().map(|(n, _)| n.to_owned()).collect();
    families.sort();
    let first = families.first().cloned().ok_or(WorkerError::NoFonts)?;
    let mut text_fonts = pick(&families, TEXT_FONTS);
    if text_fonts.is_empty() {
        text_fonts.push(first);
    }
    let mut mono_fonts = pick(&families, MONO_FONTS);
    mono_fonts.extend(text_fonts.iter().cloned());
    let src = markup(doc, &text_fonts, &mono_fonts);
    world_with(fonts, src)
}

fn world_with(fonts: FontStore, src: String) -> Result<PdfWorld, WorkerError> {
    let path = VirtualPath::new("main.typ").map_err(|_| WorkerError::Failed)?;
    let main = RootedPath::new(VirtualRoot::Project, path).intern();
    Ok(PdfWorld {
        library: LazyHash::new(Library::default()),
        fonts,
        main,
        source: Source::new(main, src),
    })
}

/// Compiles raw Typst source in the same locked-down world (tests only).
#[cfg(test)]
pub fn compile_raw(src: &str) -> Result<Vec<u8>, WorkerError> {
    let fonts = load_fonts();
    if fonts.book().families().next().is_none() {
        return Err(WorkerError::NoFonts);
    }
    pdf_of(&world_with(fonts, src.to_owned())?)
}
