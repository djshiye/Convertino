//! The global shortcut, set up as a GNOME custom keyboard shortcut that runs
//! `convertino --toggle`. This works on Wayland and X11, needs no root and
//! grabs no input; GNOME passes an activation token to the command, so the
//! ring opens focused and on top.

use gtk::prelude::*;
use gtk::{gio, glib};

const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/convertino/";

/// The shortcut offered by default.
pub const DEFAULT_BINDING: &str = "<Super><Alt>c";

/// Why the shortcut could not be set up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutError {
    /// GNOME's keyboard settings are not installed (not a GNOME session).
    NotGnome,
    /// Another custom shortcut already uses these keys.
    Taken(String),
    /// Writing the settings failed.
    Failed,
}

impl std::fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShortcutError::NotGnome => {
                f.write_str("Shortcuts can only be set up automatically on GNOME.")
            }
            ShortcutError::Taken(by) => {
                write!(f, "These keys are already used by \u{201c}{by}\u{201d}.")
            }
            ShortcutError::Failed => f.write_str("The shortcut couldn't be saved."),
        }
    }
}

fn schemas_present() -> bool {
    gio::SettingsSchemaSource::default()
        .is_some_and(|s| s.lookup(MEDIA_KEYS, true).is_some() && s.lookup(CUSTOM, true).is_some())
}

/// The command GNOME should run for the shortcut.
pub fn command() -> String {
    if std::path::Path::new("/.flatpak-info").exists() {
        return "flatpak run io.github.djshiye.Convertino --toggle".to_owned();
    }
    let exe = std::env::current_exe()
        .ok()
        .filter(|p| !p.starts_with("/usr/bin") && !p.starts_with("/usr/local/bin"))
        .map_or_else(
            || "convertino".to_owned(),
            |p| glib::shell_quote(p).to_string_lossy().into_owned(),
        );
    format!("{exe} --toggle")
}

/// The keys currently set for Convertino, if any.
pub fn current() -> Option<String> {
    if !schemas_present() {
        return None;
    }
    let media = gio::Settings::new(MEDIA_KEYS);
    if !media.strv("custom-keybindings").iter().any(|p| p == PATH) {
        return None;
    }
    let b = gio::Settings::with_path(CUSTOM, PATH).string("binding");
    (!b.is_empty()).then(|| b.to_string())
}

/// Sets up (or updates) the custom shortcut with `binding`.
pub fn install(binding: &str) -> Result<(), ShortcutError> {
    if !schemas_present() {
        return Err(ShortcutError::NotGnome);
    }
    let media = gio::Settings::new(MEDIA_KEYS);
    let mut list: Vec<String> = media
        .strv("custom-keybindings")
        .iter()
        .map(|s| s.to_string())
        .collect();
    for other in list.iter().filter(|p| p.as_str() != PATH) {
        let s = gio::Settings::with_path(CUSTOM, other);
        if s.string("binding").eq_ignore_ascii_case(binding) {
            return Err(ShortcutError::Taken(s.string("name").to_string()));
        }
    }
    if !list.iter().any(|p| p == PATH) {
        list.push(PATH.to_owned());
        let refs: Vec<&str> = list.iter().map(String::as_str).collect();
        media
            .set_strv("custom-keybindings", refs.as_slice())
            .map_err(|_| ShortcutError::Failed)?;
    }
    let c = gio::Settings::with_path(CUSTOM, PATH);
    c.set_string("name", "Convertino")
        .map_err(|_| ShortcutError::Failed)?;
    c.set_string("command", &command())
        .map_err(|_| ShortcutError::Failed)?;
    c.set_string("binding", binding)
        .map_err(|_| ShortcutError::Failed)?;
    gio::Settings::sync();
    Ok(())
}

/// "Super+Alt+C" for display.
pub fn label(binding: &str) -> String {
    gtk::accelerator_parse(binding)
        .map(|(key, mods)| gtk::accelerator_get_label(key, mods).to_string())
        .unwrap_or_else(|| binding.to_owned())
}
