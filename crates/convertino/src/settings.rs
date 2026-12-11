//! The few preferences Convertino keeps, in a small key file under the
//! user's config folder. Nothing else is stored.

use std::path::PathBuf;

use gtk::glib;

/// Where converted files go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputPlace {
    /// The Downloads folder (default).
    #[default]
    Downloads,
    /// The folder the source file is in.
    NextToOriginal,
}

/// Stored preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// Where converted files go.
    pub output: OutputPlace,
    /// Whether the welcome dialog was shown.
    pub welcomed: bool,
}

const GROUP: &str = "Convertino";

fn path() -> PathBuf {
    glib::user_config_dir()
        .join("convertino")
        .join("settings.ini")
}

impl Settings {
    /// Loads the settings, or defaults when there are none yet.
    pub fn load() -> Self {
        let kf = glib::KeyFile::new();
        if kf.load_from_file(path(), glib::KeyFileFlags::NONE).is_err() {
            return Settings::default();
        }
        Settings {
            output: match kf.string(GROUP, "output").as_deref() {
                Ok("next-to-original") => OutputPlace::NextToOriginal,
                _ => OutputPlace::Downloads,
            },
            welcomed: kf.boolean(GROUP, "welcomed").unwrap_or(false),
        }
    }

    /// Saves the settings. Failure is not fatal: defaults apply next time.
    pub fn save(&self) {
        let kf = glib::KeyFile::new();
        kf.set_string(
            GROUP,
            "output",
            match self.output {
                OutputPlace::Downloads => "downloads",
                OutputPlace::NextToOriginal => "next-to-original",
            },
        );
        kf.set_boolean(GROUP, "welcomed", self.welcomed);
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = kf.save_to_file(p);
    }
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
