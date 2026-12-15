//! The preferences Convertino keeps.
//!
//! With the GSettings schema installed (a package or Flatpak install) they
//! live in dconf. Without it, for example under `cargo run`, they live in a
//! small key file under the user's config folder. Neither route can fail the
//! app: a missing or damaged store means defaults. Nothing else is stored,
//! and `last-targets` holds format ids only, never file names.
//!
//! The ring and the Preferences window each keep a copy, so every change is
//! a read-modify-write of the store ([`Settings::modify`]): saving a whole
//! old copy would undo what the other one changed since.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use convertino_core::Options;
pub use convertino_core::Quality;
use gtk::prelude::*;
use gtk::{gio, glib};

/// The GSettings schema ID (the application ID).
const SCHEMA: &str = "io.github.djshiye.Convertino";

/// Where converted files go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputPlace {
    /// The Downloads folder (default).
    #[default]
    Downloads,
    /// The folder the source file is in.
    NextToOriginal,
}

/// What to do when a file with the new name already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnConflict {
    /// Pick a new name such as "photo (1).jpg" (default).
    #[default]
    KeepBoth,
    /// Ask first.
    Ask,
}

/// Stored preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Where converted files go. With `ask_output` set, this is the place
    /// offered first in the question.
    pub output: OutputPlace,
    /// "Ask Every Time": ask where to save instead of using `output`.
    pub ask_output: bool,
    /// What to do when the name is taken.
    pub on_conflict: OnConflict,
    /// Remove location data from photos and videos (on by default).
    pub strip_location: bool,
    /// Image and video quality.
    pub quality: Quality,
    /// Whether the first-run dialog was shown.
    pub welcomed: bool,
    last_targets: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            output: OutputPlace::default(),
            ask_output: false,
            on_conflict: OnConflict::default(),
            strip_location: true,
            quality: Quality::default(),
            welcomed: false,
            last_targets: BTreeMap::new(),
        }
    }
}

/// Most format pairs remembered; far above the number of formats there are.
const MAX_TARGETS: usize = 64;

/// A format id is a short lowercase token such as "heic" or "jpg".
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 16
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

const GROUP: &str = "Convertino";
const TARGETS: &str = "LastTargets";

fn path() -> PathBuf {
    glib::user_config_dir()
        .join("convertino")
        .join("settings.ini")
}

/// The installed schema, when there is one.
fn schema_settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    Some(gio::Settings::new_full(
        &schema,
        None::<&gio::SettingsBackend>,
        None,
    ))
}

/// The file that stands in for `shortcut-bound` when no schema is installed.
fn bound_marker() -> PathBuf {
    glib::user_config_dir()
        .join("convertino")
        .join("shortcut-bound")
}

/// True once the user has approved the global shortcut. Kept apart from
/// [`Settings`] so a stale copy can never clear it.
pub fn shortcut_bound() -> bool {
    match schema_settings() {
        Some(s) if has_key(&s, "shortcut-bound") => s.boolean("shortcut-bound"),
        Some(_) => false,
        None => bound_marker().exists(),
    }
}

/// Remembers that the user approved the global shortcut.
pub fn set_shortcut_bound() {
    match schema_settings() {
        Some(s) if has_key(&s, "shortcut-bound") => {
            let _ = s.set_boolean("shortcut-bound", true);
            gio::Settings::sync();
        }
        Some(_) => {}
        None => {
            let m = bound_marker();
            if let Some(dir) = m.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(m, b"");
        }
    }
}

fn has_key(s: &gio::Settings, key: &str) -> bool {
    s.settings_schema().is_some_and(|sc| sc.has_key(key))
}

impl Settings {
    /// Loads the settings, or defaults when there are none yet.
    pub fn load() -> Self {
        match schema_settings() {
            Some(s) => Self::from_gsettings(&s),
            None => Self::from_keyfile(&path()),
        }
    }

    /// Saves the settings. Failure is not fatal: defaults apply next time.
    fn save(&self) {
        match schema_settings() {
            Some(s) => self.to_gsettings(&s),
            None => self.to_keyfile(&path()),
        }
    }

    /// Applies `change` to the settings as stored now, saves them if that
    /// changed anything, and returns them.
    pub fn modify(change: impl FnOnce(&mut Settings)) -> Settings {
        Self::modify_in(Self::load, Self::save, change)
    }

    fn modify_in(
        load: impl FnOnce() -> Settings,
        save: impl FnOnce(&Settings),
        change: impl FnOnce(&mut Settings),
    ) -> Settings {
        let mut s = load();
        let before = s.clone();
        change(&mut s);
        if s != before {
            save(&s);
        }
        s
    }

    /// The choices a conversion is made with.
    pub fn options(&self) -> Options {
        Options {
            quality: self.quality,
            keep_location: !self.strip_location,
        }
    }

    /// The target format last chosen for files of format `from`.
    pub fn last_target(&self, from: &str) -> Option<String> {
        self.last_targets.get(from).cloned()
    }

    /// Remembers that `from` was converted to `to` (save with
    /// [`Settings::modify`]). Ids that are not plain format ids are
    /// ignored, so no file name can end up here.
    pub fn set_last_target(&mut self, from: &str, to: &str) {
        if !valid_id(from) || !valid_id(to) {
            return;
        }
        if !self.last_targets.contains_key(from) && self.last_targets.len() >= MAX_TARGETS {
            return;
        }
        self.last_targets.insert(from.to_owned(), to.to_owned());
    }

    // ----- GSettings ------------------------------------------------------

    fn from_gsettings(s: &gio::Settings) -> Self {
        let (output, ask_output) = match s.string("output").as_str() {
            "next-to-original" => (OutputPlace::NextToOriginal, false),
            "ask" => (OutputPlace::Downloads, true),
            _ => (OutputPlace::Downloads, false),
        };
        let last_targets = s
            .value("last-targets")
            .get::<HashMap<String, String>>()
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, v)| valid_id(k) && valid_id(v))
            .take(MAX_TARGETS)
            .collect();
        Settings {
            output,
            ask_output,
            on_conflict: conflict_from(s.string("on-conflict").as_str()),
            strip_location: s.boolean("strip-location"),
            quality: quality_from(s.string("quality").as_str()),
            welcomed: s.boolean("welcomed"),
            last_targets,
        }
    }

    fn to_gsettings(&self, s: &gio::Settings) {
        // A failed write (read-only dconf, say) is not fatal.
        let _ = s.set_string("output", self.output_id());
        let _ = s.set_string("on-conflict", conflict_id(self.on_conflict));
        let _ = s.set_boolean("strip-location", self.strip_location);
        let _ = s.set_string("quality", quality_id(self.quality));
        let _ = s.set_boolean("welcomed", self.welcomed);
        let map: HashMap<String, String> = self.last_targets.clone().into_iter().collect();
        let _ = s.set_value("last-targets", &map.to_variant());
    }

    // ----- key file fallback ---------------------------------------------

    fn from_keyfile(file: &Path) -> Self {
        let kf = glib::KeyFile::new();
        if kf.load_from_file(file, glib::KeyFileFlags::NONE).is_err() {
            return Settings::default();
        }
        let get = |key: &str| kf.string(GROUP, key).ok();
        let (output, ask_output) = match get("output").as_deref() {
            Some("next-to-original") => (OutputPlace::NextToOriginal, false),
            Some("ask") => (OutputPlace::Downloads, true),
            _ => (OutputPlace::Downloads, false),
        };
        let last_targets = kf
            .keys(TARGETS)
            .map(|keys| {
                keys.iter()
                    .filter_map(|k| {
                        let v = kf.string(TARGETS, k).ok()?;
                        (valid_id(k) && valid_id(&v)).then(|| (k.to_string(), v.to_string()))
                    })
                    .take(MAX_TARGETS)
                    .collect()
            })
            .unwrap_or_default();
        Settings {
            output,
            ask_output,
            on_conflict: conflict_from(get("on-conflict").as_deref().unwrap_or("")),
            strip_location: kf.boolean(GROUP, "strip-location").unwrap_or(true),
            quality: quality_from(get("quality").as_deref().unwrap_or("")),
            welcomed: kf.boolean(GROUP, "welcomed").unwrap_or(false),
            last_targets,
        }
    }

    fn to_keyfile(&self, file: &Path) {
        let kf = glib::KeyFile::new();
        kf.set_string(GROUP, "output", self.output_id());
        kf.set_string(GROUP, "on-conflict", conflict_id(self.on_conflict));
        kf.set_boolean(GROUP, "strip-location", self.strip_location);
        kf.set_string(GROUP, "quality", quality_id(self.quality));
        kf.set_boolean(GROUP, "welcomed", self.welcomed);
        for (from, to) in &self.last_targets {
            kf.set_string(TARGETS, from, to);
        }
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = kf.save_to_file(file);
    }

    fn output_id(&self) -> &'static str {
        if self.ask_output {
            "ask"
        } else {
            match self.output {
                OutputPlace::Downloads => "downloads",
                OutputPlace::NextToOriginal => "next-to-original",
            }
        }
    }
}

fn conflict_from(id: &str) -> OnConflict {
    if id == "ask" {
        OnConflict::Ask
    } else {
        OnConflict::KeepBoth
    }
}

fn conflict_id(c: OnConflict) -> &'static str {
    match c {
        OnConflict::KeepBoth => "keep-both",
        OnConflict::Ask => "ask",
    }
}

fn quality_from(id: &str) -> Quality {
    Quality::from_id(id).unwrap_or_default()
}

fn quality_id(q: Quality) -> &'static str {
    q.id()
}

/// The Downloads folder, created if needed; the home folder as a last resort.
pub fn downloads() -> PathBuf {
    let dir = glib::user_special_dir(glib::UserDirectory::Downloads)
        .unwrap_or_else(|| glib::home_dir().join("Downloads"));
    if std::fs::create_dir_all(&dir).is_ok() {
        dir
    } else {
        glib::home_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("convertino-test-{}-{name}.ini", std::process::id()))
    }

    #[test]
    fn keyfile_round_trip() {
        let file = temp_file("round-trip");
        let mut s = Settings {
            output: OutputPlace::NextToOriginal,
            on_conflict: OnConflict::Ask,
            strip_location: false,
            quality: Quality::Best,
            welcomed: true,
            ..Settings::default()
        };
        s.last_targets.insert("heic".into(), "jpg".into());
        s.to_keyfile(&file);
        assert_eq!(Settings::from_keyfile(&file), s);

        s.ask_output = true;
        s.output = OutputPlace::Downloads;
        s.to_keyfile(&file);
        assert_eq!(Settings::from_keyfile(&file), s);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn missing_or_damaged_file_gives_defaults() {
        let missing = temp_file("missing");
        assert_eq!(Settings::from_keyfile(&missing), Settings::default());
        let bad = temp_file("bad");
        let _ = std::fs::write(&bad, b"\x00\xff not a key file [[[");
        assert_eq!(Settings::from_keyfile(&bad), Settings::default());
        let _ = std::fs::remove_file(&bad);
        assert!(Settings::default().strip_location);
    }

    #[test]
    fn unknown_values_fall_back() {
        let file = temp_file("unknown");
        let _ = std::fs::write(
            &file,
            "[Convertino]\noutput=sideways\nquality=ultra\non-conflict=x\n",
        );
        assert_eq!(Settings::from_keyfile(&file), Settings::default());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn last_targets_keep_ids_only() {
        let mut s = Settings::default();
        s.last_targets.insert("png".into(), "webp".into());
        assert_eq!(s.last_target("png").as_deref(), Some("webp"));
        assert_eq!(s.last_target("gif"), None);
        // Anything that is not a plain format id is refused (no file names).
        s.set_last_target("/home/me/photo.png", "jpg");
        s.set_last_target("png", "My Holiday.jpg");
        assert_eq!(s.last_targets.len(), 1);
        assert!(valid_id("heic") && valid_id("x-y_1"));
        assert!(!valid_id("") && !valid_id("A") && !valid_id("a.b"));
    }

    /// The real schema, compiled into a temp folder and exercised on GIO's
    /// in-memory backend in a child run of this test binary (the backend is
    /// chosen by an environment variable read at start-up). Skipped where
    /// `glib-compile-schemas` is missing.
    #[test]
    fn gsettings_round_trip() {
        let dir = std::env::temp_dir().join(format!("convertino-schema-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let xml = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/io.github.djshiye.Convertino.gschema.xml"
        );
        let ready = std::fs::copy(xml, dir.join("io.github.djshiye.Convertino.gschema.xml"))
            .is_ok()
            && std::process::Command::new("glib-compile-schemas")
                .arg(&dir)
                .status()
                .is_ok_and(|s| s.success());
        if !ready {
            eprintln!("skipped: glib-compile-schemas not available");
        } else if let Ok(exe) = std::env::current_exe() {
            let out = std::process::Command::new(exe)
                .args(["--exact", "settings::tests::gsettings_inner", "--nocapture"])
                .env("GSETTINGS_BACKEND", "memory")
                .env("CONVERTINO_TEST_SCHEMA_DIR", &dir)
                .output();
            let out = out.expect("child test runs");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{text}");
            assert!(text.contains("gsettings-inner-ran"), "{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gsettings_inner() {
        let Some(dir) = std::env::var_os("CONVERTINO_TEST_SCHEMA_DIR") else {
            return;
        };
        let source = gio::SettingsSchemaSource::from_directory(&dir, None, false).expect("source");
        let schema = source.lookup(SCHEMA, false).expect("schema");
        let store = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
        // Defaults first: location is stripped unless the user says no.
        assert_eq!(Settings::from_gsettings(&store), Settings::default());
        let mut s = Settings {
            output: OutputPlace::NextToOriginal,
            on_conflict: OnConflict::Ask,
            strip_location: false,
            quality: Quality::Smaller,
            welcomed: true,
            ..Settings::default()
        };
        s.last_targets.insert("heic".into(), "jpg".into());
        s.to_gsettings(&store);
        assert_eq!(Settings::from_gsettings(&store), s);
        s.ask_output = true;
        s.output = OutputPlace::Downloads;
        s.to_gsettings(&store);
        assert_eq!(Settings::from_gsettings(&store), s);
        println!("gsettings-inner-ran");
    }

    /// The ring and the Preferences window each hold a copy. A change made
    /// through one must never undo a change made through the other.
    #[test]
    fn copies_never_undo_each_other() {
        let file = temp_file("modify");
        let _ = std::fs::remove_file(&file);
        let load = || Settings::from_keyfile(&file);
        let save = |s: &Settings| s.to_keyfile(&file);
        // Both windows open with the same settings.
        let ring_copy = load();
        let prefs_copy = load();
        // The ring learns a last target.
        Settings::modify_in(load, save, |s| s.set_last_target("heic", "jpeg"));
        // Preferences then changes the quality.
        let after = Settings::modify_in(load, save, |s| s.quality = Quality::Best);
        assert_eq!(after.last_target("heic").as_deref(), Some("jpeg"));
        assert_eq!(load().quality, Quality::Best);
        // And the ring's next target keeps the new quality.
        Settings::modify_in(load, save, |s| s.set_last_target("png", "webp"));
        let now = load();
        assert_eq!(now.quality, Quality::Best);
        assert_eq!(now.last_target("heic").as_deref(), Some("jpeg"));
        assert_eq!(now.last_target("png").as_deref(), Some("webp"));
        assert_ne!(now, ring_copy);
        assert_ne!(now, prefs_copy);
        // No change, no write.
        let wrote = std::cell::Cell::new(false);
        Settings::modify_in(load, |_| wrote.set(true), |s| s.quality = Quality::Best);
        assert!(!wrote.get());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn preferences_become_conversion_options() {
        let mut s = Settings::default();
        assert_eq!(s.options(), Options::default(), "location removed");
        s.strip_location = false;
        s.quality = Quality::Smaller;
        let o = s.options();
        assert!(o.keep_location);
        assert_eq!(o.quality, Quality::Smaller);
    }

    #[test]
    fn damaged_target_entries_are_dropped() {
        let file = temp_file("targets");
        let _ = std::fs::write(
            &file,
            "[LastTargets]\nheic=jpg\nbad name=jpg\npng=../../etc\n",
        );
        let s = Settings::from_keyfile(&file);
        assert_eq!(s.last_targets.len(), 1);
        let _ = std::fs::remove_file(&file);
    }
}
