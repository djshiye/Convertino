//! Design-review screenshots of Preferences and the first-run dialog.
//! Built only with `--features screenshots`.
//!
//! `CONVERTINO_SCREENSHOTS_PREFS=<dir> convertino`

use std::path::PathBuf;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::prefs;
use crate::screenshots::capture;
use crate::settings::Settings;

/// Captures `prefs` and `first-run` as PNGs in the directory, then quits.
pub fn run(app: adw::Application) {
    let Some(dir) = std::env::var_os("CONVERTINO_SCREENSHOTS_PREFS").map(PathBuf::from) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    // Headless Weston reports no DPI, which collapses AdwClamp; use 96.
    if let Some(settings) = gtk::Settings::default().filter(|s| s.gtk_xft_dpi() <= 0) {
        settings.set_gtk_xft_dpi(96 * 1024);
    }
    glib::spawn_future_local(async move {
        let pause = |ms| glib::timeout_future(Duration::from_millis(ms));
        let win = prefs::window(&app, Settings::default(), |_: crate::prefs::Change<'_>| {});
        win.present();
        pause(800).await;
        capture(win.upcast_ref(), &dir, "prefs");
        prefs::welcome(win.upcast_ref(), || {});
        pause(800).await;
        capture(win.upcast_ref(), &dir, "first-run");
        // The same screens with the shortcut portal present and bound.
        if let Some(d) = win.visible_dialog() {
            d.force_close();
        }
        crate::portal::shared().debug_ready("Super+Alt+C");
        pause(500).await;
        capture(win.upcast_ref(), &dir, "prefs-portal");
        prefs::welcome(win.upcast_ref(), || {});
        pause(800).await;
        capture(win.upcast_ref(), &dir, "first-run-portal");
        app.quit();
    });
}
