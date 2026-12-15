//! Convertino: hold a file, press a shortcut, pick a format.

mod fill;
mod geometry;
mod hub;
mod model;
mod portal;
mod prefs;
mod resident;
mod ring;
#[cfg(feature = "screenshots")]
mod screenshots;
#[cfg(feature = "screenshots")]
mod screenshots_prefs;
mod settings;
mod shortcut;
mod slots;
mod stage;
mod thumb;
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

Open the Convertino ring, optionally with files loaded. With no files and
no option, open Preferences.

Options:
  --toggle            Open the ring, or close it if it is open
  --gapplication-service
                      Run in the background with no window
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
    // The login autostart, and the state after five idle minutes: stay
    // resident without GTK (spec 12).
    if resident::is_service(&args) {
        return resident::run(APP_ID);
    }
    // A launch handed over by the light resident brings its token along.
    let env_token: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(
        std::env::var("XDG_ACTIVATION_TOKEN")
            .ok()
            .filter(|t| !t.is_empty()),
    ));

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let ring: Rc<RefCell<Option<ring::Ring>>> = Rc::default();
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

    app.connect_startup({
        let get_ring = get_ring.clone();
        move |app| {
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
            // Stay resident with the window hidden, so the next open is
            // instant. After five unused minutes the app goes light.
            std::mem::forget(app.hold());
            let drop = resident::IdleDrop::new(app.upcast_ref(), {
                let ring = ring.clone();
                move || ring.borrow().as_ref().is_some_and(ring::Ring::holds_work)
            });
            app.connect_window_added({
                let drop = drop.clone();
                move |_, w| {
                    let drop = drop.clone();
                    w.connect_visible_notify(move |_| drop.poke());
                }
            });
            app.connect_window_removed({
                let drop = drop.clone();
                move |_, _| drop.poke()
            });
            drop.poke();

            // "Open the ring now" in Preferences.
            prefs::set_open_ring({
                let app = app.clone();
                let get_ring = get_ring.clone();
                move || get_ring(&app).show(vec![])
            });
            // The global shortcut: the portal's `Activated` signal opens the
            // ring with its activation token (design spec 13).
            glib::spawn_future_local({
                let app = app.clone();
                let get_ring = get_ring.clone();
                async move {
                    portal::shared()
                        .start(move |token| get_ring(&app).toggle_with_token(token.as_deref()))
                        .await;
                }
            });
        }
    });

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

    // From the app grid or Activities search, without arguments.
    let prefs_window: Rc<RefCell<Option<adw::Window>>> = Rc::default();
    let home = {
        let prefs_window = prefs_window.clone();
        move |app: &adw::Application| {
            let first_run = !settings::Settings::load().welcomed;
            let settings = settings::Settings::modify(|s| s.welcomed = true);
            // A hidden window shows what was stored when it was built, so
            // build it again from what is stored now.
            let open = prefs_window.borrow().clone().filter(|w| w.is_visible());
            let win = open.unwrap_or_else(|| {
                if let Some(old) = prefs_window.take() {
                    old.destroy();
                }
                let w = prefs::window(app, settings, |change| {
                    settings::Settings::modify(change);
                });
                prefs_window.replace(Some(w.clone()));
                w
            });
            win.present();
            if first_run {
                prefs::welcome(win.upcast_ref(), || {});
            }
        }
    };
    app.connect_activate({
        let home = home.clone();
        move |app| home(app)
    });

    app.connect_command_line(move |app, cmd| {
        // A second autostart while this one runs: nothing to do.
        let args = cmd.arguments();
        if args.len() > 1
            && args
                .iter()
                .skip(1)
                .all(|a| a.to_str() == Some(resident::SERVICE_FLAG))
        {
            return glib::ExitCode::SUCCESS;
        }
        let mut toggle = false;
        let mut files = Vec::new();
        for a in cmd.arguments().iter().skip(1) {
            match classify(a.to_str()) {
                Arg::Toggle => toggle = true,
                Arg::Flag => {}
                Arg::File => {
                    if let Some(p) = cmd.create_file_for_arg(a).path() {
                        files.push(p);
                    }
                }
            }
        }
        #[cfg(feature = "screenshots")]
        {
            if std::env::var_os("CONVERTINO_SCREENSHOTS").is_some() {
                screenshots::run(get_ring(app), app.clone());
                return glib::ExitCode::SUCCESS;
            }
            if std::env::var_os("CONVERTINO_SCREENSHOTS_PREFS").is_some() {
                screenshots_prefs::run(app.clone());
                return glib::ExitCode::SUCCESS;
            }
        }
        // GNOME hands the activation token of a custom shortcut or of a
        // launcher to the command, so the ring can map focused.
        let token = resident::token_of(cmd.platform_data().as_ref())
            .or_else(|| env_token.borrow_mut().take());
        match launch(toggle, !files.is_empty()) {
            Launch::Home => home(app),
            Launch::Toggle => match token.as_deref() {
                Some(t) => get_ring(app).toggle_with_token(Some(t)),
                None => get_ring(app).toggle(),
            },
            Launch::Open => get_ring(app).show_with_token(files, token.as_deref()),
        }
        glib::ExitCode::SUCCESS
    });

    app.run()
}

/// What one command-line argument means.
#[derive(Debug, PartialEq, Eq)]
enum Arg {
    Toggle,
    /// An option we do not know; ignored.
    Flag,
    File,
}

fn classify(arg: Option<&str>) -> Arg {
    match arg {
        Some("--toggle") => Arg::Toggle,
        Some(s) if s.starts_with("--") => Arg::Flag,
        _ => Arg::File,
    }
}

/// What a launch should do.
#[derive(Debug, PartialEq, Eq)]
enum Launch {
    /// No file, no `--toggle`: first-run dialog, or Preferences.
    Home,
    /// `--toggle` alone.
    Toggle,
    /// Files (Open With), with or without `--toggle`.
    Open,
}

fn launch(toggle: bool, has_files: bool) -> Launch {
    match (toggle, has_files) {
        (_, true) => Launch::Open,
        (true, false) => Launch::Toggle,
        (false, false) => Launch::Home,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_classified() {
        assert_eq!(classify(Some("--toggle")), Arg::Toggle);
        assert_eq!(classify(Some("--gapplication-service")), Arg::Flag);
        assert_eq!(classify(Some("/tmp/a.png")), Arg::File);
        assert_eq!(classify(Some("-")), Arg::File);
        assert_eq!(classify(None), Arg::File);
    }

    #[test]
    fn launches_pick_the_right_screen() {
        assert_eq!(launch(false, false), Launch::Home);
        assert_eq!(launch(true, false), Launch::Toggle);
        assert_eq!(launch(true, true), Launch::Open);
        assert_eq!(launch(false, true), Launch::Open);
    }
}
