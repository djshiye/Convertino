//! DOCX package parts: styles, numbering, relationships, and the details
//! of a picture while its `w:drawing` streams by.

use std::collections::{HashMap, HashSet};

use super::picture::css_points;
use super::xml::{Elem, Ev, parse};
use crate::protocol::WorkerError;

/// Heading level from a style id or name such as `Heading2` or `heading 2`.
pub(super) fn heading_level(style: &str) -> Option<u8> {
    let s = style.to_ascii_lowercase().replace([' ', '-', '_'], "");
    if s == "title" {
        return Some(1);
    }
    let n: u8 = s.strip_prefix("heading")?.parse().ok()?;
    (1..=6).contains(&n).then_some(n)
}

/// Style id to heading level, from styles.xml (names may differ from ids).
pub(super) fn styles(xml: &str) -> Result<HashMap<String, u8>, WorkerError> {
    let mut map = HashMap::new();
    let mut id = None;
    parse(xml, |ev| match ev {
        Ev::Start(e) if e.name == "style" => id = e.attr("styleId").map(str::to_owned),
        Ev::Start(e) if e.name == "name" => {
            if let (Some(i), Some(l)) = (&id, e.attr("val").and_then(heading_level)) {
                map.insert(i.clone(), l);
            }
        }
        _ => {}
    })?;
    Ok(map)
}

/// Ids of the styles whose paragraphs start a new page.
pub(super) fn break_styles(xml: &str) -> Result<HashSet<String>, WorkerError> {
    let mut set = HashSet::new();
    let mut id = None;
    parse(xml, |ev| match ev {
        Ev::Start(e) if e.name == "style" => id = e.attr("styleId").map(str::to_owned),
        Ev::End(name) if name == "style" => id = None,
        Ev::Start(e) if e.name == "pageBreakBefore" => {
            if let Some(i) = &id
                && !matches!(e.attr("val"), Some("0" | "false" | "off"))
            {
                set.insert(i.clone());
            }
        }
        _ => {}
    })?;
    Ok(set)
}

/// What a numbering id means at one level: whether it is numbered (not
/// bulleted) and the number it starts at.
pub(super) type NumLevel = (bool, u32);

/// Each numbering id's kind and first number at every level. A number
/// instance may override the first number of the abstract list it uses.
pub(super) fn numbering(xml: &str) -> Result<HashMap<(String, u8), NumLevel>, WorkerError> {
    let mut abstract_fmt: HashMap<(String, u8), NumLevel> = HashMap::new();
    let mut num_to_abs: HashMap<String, String> = HashMap::new();
    let mut overrides: HashMap<(String, u8), u32> = HashMap::new();
    let (mut abs, mut lvl, mut num) = (None::<String>, 0u8, None::<String>);
    let mut over_lvl = None::<u8>;
    parse(xml, |ev| match ev {
        Ev::End(name) if name == "abstractNum" => abs = None,
        Ev::End(name) if name == "num" => num = None,
        Ev::End(name) if name == "lvlOverride" => over_lvl = None,
        Ev::Start(e) => match e.name.as_str() {
            "abstractNum" => abs = e.attr("abstractNumId").map(str::to_owned),
            "lvl" if abs.is_some() => {
                lvl = e.attr("ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            "start" => {
                if let (Some(a), Some(v)) = (&abs, e.attr("val").and_then(|v| v.parse().ok())) {
                    abstract_fmt.entry((a.clone(), lvl)).or_insert((false, 1)).1 = v;
                }
            }
            "numFmt" => {
                if let Some(a) = &abs {
                    let ordered = e.attr("val").is_some_and(|v| v != "bullet" && v != "none");
                    abstract_fmt.entry((a.clone(), lvl)).or_insert((false, 1)).0 = ordered;
                }
            }
            "num" => num = e.attr("numId").map(str::to_owned),
            "lvlOverride" if num.is_some() => {
                over_lvl = e.attr("ilvl").and_then(|v| v.parse().ok());
            }
            "startOverride" => {
                if let (Some(n), Some(l), Some(v)) =
                    (&num, over_lvl, e.attr("val").and_then(|v| v.parse().ok()))
                {
                    overrides.insert((n.clone(), l), v);
                }
            }
            "abstractNumId" if num.is_some() => {
                if let (Some(n), Some(v)) = (&num, e.attr("val")) {
                    num_to_abs.insert(n.clone(), v.to_owned());
                }
            }
            _ => {}
        },
        _ => {}
    })?;
    let mut out = HashMap::new();
    for (n, a) in num_to_abs {
        for l in 0..9u8 {
            if let Some((o, st)) = abstract_fmt.get(&(a.clone(), l)) {
                let st = overrides.get(&(n.clone(), l)).copied().unwrap_or(*st);
                out.insert((n.clone(), l), (*o, st));
            }
        }
    }
    Ok(out)
}

/// Relationship targets by id: external ones (links) and part names inside
/// the package (pictures). External pictures are never fetched.
#[derive(Default)]
pub(super) struct Rels {
    pub(super) external: HashMap<String, String>,
    pub(super) internal: HashMap<String, String>,
}

pub(super) fn relationships(xml: &str) -> Result<Rels, WorkerError> {
    let mut rels = Rels::default();
    parse(xml, |ev| {
        if let Ev::Start(e) = ev
            && e.name == "Relationship"
            && let (Some(id), Some(t)) = (e.attr("Id"), e.attr("Target"))
        {
            let map = if e.attr("TargetMode") == Some("External") {
                &mut rels.external
            } else {
                &mut rels.internal
            };
            map.insert(id.to_owned(), t.to_owned());
        }
    })?;
    Ok(rels)
}

/// The package part a relationship target names, relative to `word/`.
pub(super) fn part_name(target: &str) -> Option<String> {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        vec!["word"]
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A picture's details while its `w:drawing` or `w:pict` streams by.
#[derive(Default)]
pub(super) struct Draw {
    pub(super) embed: Option<String>,
    pub(super) alt: Option<String>,
    pub(super) cx: Option<f32>,
    pub(super) cy: Option<f32>,
}

impl Draw {
    pub(super) fn element(&mut self, e: &Elem) {
        match e.name.as_str() {
            "extent" => {
                let emu = |k| e.attr(k).and_then(|v| v.parse::<f32>().ok());
                self.cx = self.cx.or(emu("cx"));
                self.cy = self.cy.or(emu("cy"));
            }
            "docPr" => {
                let pick = |k| e.attr(k).map(str::trim).filter(|v| !v.is_empty());
                if self.alt.is_none() {
                    self.alt = pick("descr")
                        .or(pick("title"))
                        .or(pick("name"))
                        .map(str::to_owned);
                }
            }
            "blip" => {
                if self.embed.is_none() {
                    self.embed = e.attr("embed").map(str::to_owned);
                }
            }
            // VML: `v:imagedata r:id` inside `v:shape style="width:..;height:.."`.
            "imagedata" => {
                if self.embed.is_none() {
                    self.embed = e.attr("id").map(str::to_owned);
                }
                if self.alt.is_none() {
                    self.alt = e.attr("title").map(str::to_owned);
                }
            }
            "shape" => {
                let style = e.attr("style").unwrap_or_default();
                let find = |key: &str| {
                    style
                        .split(';')
                        .filter_map(|kv| kv.split_once(':'))
                        .find(|(k, _)| k.trim() == key)
                        .and_then(|(_, v)| css_points(v))
                };
                self.cx = self.cx.or(find("width").map(|p| p * 12700.0));
                self.cy = self.cy.or(find("height").map(|p| p * 12700.0));
                if self.alt.is_none() {
                    self.alt = e.attr("alt").map(str::to_owned);
                }
            }
            _ => {}
        }
    }
}
