//! A small event view of XML, and reading parts out of ZIP packages.
//! Entities other than the five built-in ones are never expanded.

use std::io::{Read, Seek};

use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::reader::Reader;

use crate::protocol::WorkerError;

/// Largest XML part read from a package, in bytes.
pub const MAX_PART: u64 = 96 << 20;

/// An opening tag with its attributes (names without prefixes).
#[derive(Debug, Default)]
pub struct Elem {
    /// Tag name without prefix.
    pub name: String,
    /// Attributes as (name without prefix, value).
    pub attrs: Vec<(String, String)>,
}

impl Elem {
    /// The value of an attribute, by name without prefix.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// What the parser saw.
#[derive(Debug)]
pub enum Ev {
    /// An element opened (empty elements open and close).
    Start(Elem),
    /// An element closed.
    End(String),
    /// Text, with entities resolved.
    Text(String),
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or_default().to_owned()
}

/// Runs `f` on every event of `xml`. Fails on malformed XML.
pub fn parse(xml: &str, mut f: impl FnMut(Ev)) -> Result<(), WorkerError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    loop {
        let ev = reader.read_event().map_err(|_| WorkerError::Damaged)?;
        match ev {
            Event::Start(e) => {
                let mut el = Elem {
                    name: local(e.name().as_ref()),
                    attrs: Vec::new(),
                };
                for a in e.attributes().flatten() {
                    let v = a
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map(|c| c.into_owned())
                        .unwrap_or_default();
                    el.attrs.push((local(a.key.as_ref()), v));
                }
                f(Ev::Start(el));
            }
            Event::End(e) => f(Ev::End(local(e.name().as_ref()))),
            Event::Text(t) => f(Ev::Text(
                t.xml_content(XmlVersion::Implicit1_0).into_owned(),
            )),
            Event::CData(t) => f(Ev::Text(
                t.xml_content(XmlVersion::Implicit1_0).into_owned(),
            )),
            Event::GeneralRef(r) => {
                let s = match &*r {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => r.resolve_char_ref().ok().flatten(),
                };
                if let Some(c) = s {
                    f(Ev::Text(c.to_string()));
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// Reads one part of a ZIP package as text, if present. Parts over
/// [`MAX_PART`] are refused.
pub fn part<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<Option<String>, WorkerError> {
    let Ok(file) = zip.by_name(name) else {
        return Ok(None);
    };
    let mut buf = Vec::new();
    file.take(MAX_PART + 1)
        .read_to_end(&mut buf)
        .map_err(|_| WorkerError::Damaged)?;
    if buf.len() as u64 > MAX_PART {
        return Err(WorkerError::TooLarge);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// Reads one part of a ZIP package as bytes, if present and at most `max`
/// bytes long. A larger part reads as absent.
pub fn part_bytes<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    max: usize,
) -> Option<Vec<u8>> {
    let file = zip.by_name(name).ok()?;
    if file.size() > max as u64 {
        return None;
    }
    let mut buf = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut buf).ok()?;
    (buf.len() <= max).then_some(buf)
}
