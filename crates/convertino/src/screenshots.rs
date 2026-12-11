//! Design-review screenshots: renders each ring state to a PNG with GTK's
//! own renderer. Built only with `--features screenshots`; not in releases.
//!
//! `CONVERTINO_SCREENSHOTS=<dir> CONVERTINO_SAMPLE=<file> convertino`

use std::path::{Path, PathBuf};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{glib, graphene};

use crate::ring::Ring;

/// Saves the window's current frame as `<dir>/<name>.png`.
pub fn capture(window: &gtk::Window, dir: &Path, name: &str) {
    let (w, h) = (window.width(), window.height());
    let scale = window.scale_factor() as f32;
    let paintable = gtk::WidgetPaintable::new(Some(window));
    let snap = gtk::Snapshot::new();
    snap.scale(scale, scale);
    paintable.snapshot(&snap, f64::from(w), f64::from(h));
    let Some(node) = snap.to_node() else {
        eprintln!("screenshot {name}: nothing drawn ({w}x{h})");
        return;
    };
    let Some(renderer) = window.native().and_then(|n| n.renderer()) else {
        eprintln!("screenshot {name}: no renderer");
        return;
    };
    let viewport = graphene::Rect::new(0.0, 0.0, w as f32 * scale, h as f32 * scale);
    let texture = renderer.render_texture(node, Some(&viewport));
    if let Err(e) = texture.save_to_png(dir.join(format!("{name}.png"))) {
        eprintln!("screenshot {name}: {e}");
    }
}

/// Walks the ring through its states, capturing each, then quits.
pub fn run(ring: Ring, app: adw::Application) {
    let Some(dir) = std::env::var_os("CONVERTINO_SCREENSHOTS").map(PathBuf::from) else {
        return;
    };
    let sample = std::env::var_os("CONVERTINO_SAMPLE").map(PathBuf::from);
    let _ = std::fs::create_dir_all(&dir);
    glib::spawn_future_local(async move {
        let pause = |ms| glib::timeout_future(Duration::from_millis(ms));
        ring.show(vec![]);
        pause(800).await;
        capture(&ring.window(), &dir, "01-idle");
        ring.debug_paste_note();
        pause(600).await;
        capture(&ring.window(), &dir, "01b-paste-note");
        if let Some(s) = sample.clone() {
            ring.load(vec![s]);
            pause(800).await;
            ring.debug_drag_over(Some(1));
            pause(400).await;
            capture(&ring.window(), &dir, "02-drag-over");
            ring.load(vec![sample.clone().unwrap_or_default()]);
            pause(800).await;
            ring.debug_hover_wedge(0);
            pause(300).await;
            capture(&ring.window(), &dir, "03-menu");
            ring.debug_focus_wedge(1);
            pause(300).await;
            capture(&ring.window(), &dir, "04-menu-keyboard");
            ring.debug_converting(0.62);
            pause(300).await;
            capture(&ring.window(), &dir, "05-converting");
            // Into Downloads, as a user's conversion would; run with a
            // throwaway HOME.
            let out = crate::settings::downloads();
            let _ = std::fs::create_dir_all(&out);
            ring.debug_convert(out);
            for _ in 0..300 {
                pause(100).await;
                if !ring.debug_is_busy() {
                    break;
                }
            }
            pause(300).await;
            capture(&ring.window(), &dir, "06-success");
        }
        ring.window().remove_css_class("keys");
        // A file with notches (PDF never offers itself at 6 o'clock).
        if let Some(s) = std::env::var_os("CONVERTINO_SAMPLE2").map(PathBuf::from) {
            ring.load(vec![s]);
            pause(800).await;
            capture(&ring.window(), &dir, "03b-menu-notches");
        }
        ring.debug_error();
        pause(300).await;
        capture(&ring.window(), &dir, "07-error");
        app.quit();
    });
}
