//! Convertino: hold a file, press a shortcut, pick a format.

mod geometry;
mod hub;
mod model;
mod prefs;
mod ring;
#[cfg(feature = "screenshots")]
mod screenshots;
mod settings;
mod shortcut;
mod stage;
mod wedge;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use convertino_core::Engine;
use gtk::{gio, glib};

/// The application ID (design spec section 13).
pub const APP_ID: &str = "io.github.djshiye.Convertino";

const HELP: &str = "Usage: convertino [OPTION] [FILE…]

Open the Convertino ring, optionally with files loaded.

Options:
  --toggle            Open the ring, or close it if it is open
  --set-up-shortcut   Set up the Super+Alt+C keyboard shortcut in GNOME
  --version           Show the version
  --help              Show this help";

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--help" | "-h") => {
            println!("{HELP}");
            return glib::ExitCode::SUCCESS;
        }
        Some("--version") => {
            println!("Convertino {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        Some("--set-up-shortcut") => {
            return match shortcut::install(shortcut::DEFAULT_BINDING) {
                Ok(()) => {
                    println!(
                        "Press {} to open Convertino.",
                        shortcut::label(shortcut::DEFAULT_BINDING)
                    );
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    glib::ExitCode::FAILURE
                }
            };
        }
        _ => {}
    }

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let ring: Rc<RefCell<Option<ring::Ring>>> = Rc::default();

    app.connect_startup(|app| {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        Engine::clean_stale(&settings::downloads());
        // Stay resident with the window hidden, so the next open is instant.
        std::mem::forget(app.hold());
    });

    let get_ring = {
        let ring = ring.clone();
        move |app: &adw::Application| -> ring::Ring {
            ring.borrow_mut()
                .get_or_insert_with(|| {
                    let worker = Engine::locate_worker()
                        .unwrap_or_else(|| PathBuf::from("/usr/libexec/convertino-worker"));
                    ring::Ring::new(app, Engine::new(worker))
                })
                .clone()
        }
    };

    let show = gio::SimpleAction::new("show", None);
    show.connect_activate({
        let app = app.clone();
        let get_ring = get_ring.clone();
        move |_, _| get_ring(&app).show(vec![])
    });
    app.add_action(&show);
    let quit = gio::SimpleAction::new("quit", None);
    quit.connect_activate({
        let app = app.clone();
        move |_, _| app.quit()
    });
    app.add_action(&quit);

    app.connect_command_line(move |app, cmd| {
        let args = cmd.arguments();
        let mut toggle = false;
        let mut files = Vec::new();
        for a in args.iter().skip(1) {
            match a.to_str() {
                Some("--toggle") => toggle = true,
                Some(s) if s.starts_with("--") => {}
                _ => {
                    if let Some(p) = cmd.create_file_for_arg(a).path() {
                        files.push(p);
                    }
                }
            }
        }
        let r = get_ring(app);
        #[cfg(feature = "screenshots")]
        if std::env::var_os("CONVERTINO_SCREENSHOTS").is_some() {
            screenshots::run(r, app.clone());
            return glib::ExitCode::SUCCESS;
        }
        if toggle && files.is_empty() {
            r.toggle();
        } else {
            r.show(files);
        }
        glib::ExitCode::SUCCESS
    });

    app.run()
}
