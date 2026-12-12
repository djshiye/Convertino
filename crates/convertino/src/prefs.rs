//! Preferences, the first-run welcome and the keyboard shortcuts dialog.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::portal::{self, PortalError, State};
use crate::settings::{OnConflict, OutputPlace, Quality, Settings};
use crate::shortcut;

/// The footer of Preferences (design spec 10.1).
const FOOTER: &str = "Files never leave this computer. Conversions run offline in a sandbox.";

thread_local! {
    static OPEN_RING: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Registers what "Open the ring now" does (the app owns the ring).
pub fn set_open_ring<F: Fn() + 'static>(f: F) {
    OPEN_RING.with(|o| *o.borrow_mut() = Some(Rc::new(f)));
}

fn open_ring() {
    if let Some(f) = OPEN_RING.with(|o| o.borrow().clone()) {
        f();
    }
}

/// True inside a Flatpak, where dconf is read-only for us.
pub fn in_flatpak() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// The keys bound for Convertino, if we know them.
fn bound_keys() -> Option<String> {
    portal::shared()
        .trigger()
        .map(|t| shortcut::label(&t))
        .or_else(|| shortcut::current().map(|b| shortcut::label(&b)))
}

/// The keys to show in text: what is bound, else what is suggested.
fn keys_text() -> String {
    bound_keys().unwrap_or_else(|| shortcut::label(shortcut::DEFAULT_BINDING))
}

/// Shows the Preferences dialog over `parent`. `on_change` receives the
/// new settings after every change.
pub fn show<F: Fn(Settings) + 'static>(parent: &gtk::Window, current: Settings, on_change: F) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Preferences");
    let toast: Rc<dyn Fn(&str)> = Rc::new(glib::clone!(
        #[weak]
        dialog,
        move |msg| dialog.add_toast(adw::Toast::new(msg))
    ));
    let close: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[weak]
        dialog,
        move || {
            dialog.close();
        }
    ));
    dialog.add(&build_page(current, Rc::new(on_change), toast, close));
    dialog.present(Some(parent));
}

/// The Preferences page as a normal window, for launching from the app grid
/// (design spec 10.3).
pub fn window<F: Fn(Settings) + 'static>(
    app: &adw::Application,
    current: Settings,
    on_change: F,
) -> adw::Window {
    let overlay = adw::ToastOverlay::new();
    let toast: Rc<dyn Fn(&str)> = Rc::new(glib::clone!(
        #[weak]
        overlay,
        move |msg| overlay.add_toast(adw::Toast::new(msg))
    ));
    let win = adw::Window::builder()
        .application(app)
        .title("Convertino")
        .default_width(520)
        .default_height(680)
        .build();
    let close: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[weak]
        win,
        move || win.set_visible(false)
    ));
    let page = build_page(current, Rc::new(on_change), toast, close);
    overlay.set_child(Some(&page));
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    bar.set_content(Some(&overlay));
    win.set_content(Some(&bar));
    win.add_css_class("convertino-prefs");
    win
}

fn build_page(
    initial: Settings,
    on_change: Rc<dyn Fn(Settings)>,
    toast: Rc<dyn Fn(&str)>,
    close: Rc<dyn Fn()>,
) -> adw::PreferencesPage {
    let state = Rc::new(RefCell::new(initial.clone()));
    // Applies a change to the shared settings and reports the result.
    let update = {
        let state = state.clone();
        Rc::new(move |f: &dyn Fn(&mut Settings)| {
            let snapshot = {
                let mut s = state.borrow_mut();
                f(&mut s);
                s.clone()
            };
            on_change(snapshot);
        })
    };
    let page = adw::PreferencesPage::new();

    // ----- Shortcut ------------------------------------------------------
    let keys = adw::PreferencesGroup::new();
    keys.set_title("Shortcut");

    let row = adw::ActionRow::new();
    row.set_title("Open Convertino");
    // The subtitle shows keys the portal reports ("<Alt><Super>c"): plain text.
    row.set_use_markup(false);
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let refresh_row = {
        let row = row.clone();
        move || {
            row.set_subtitle(&bound_keys().unwrap_or_else(|| "Not set up yet".to_owned()));
        }
    };
    refresh_row();
    row.connect_activated(glib::clone!(
        #[strong]
        toast,
        move |row| set_up_shortcut(row.upcast_ref(), toast.clone())
    ));
    keys.add(&row);

    // "Set a shortcut in Settings" (design spec 13): shown when the portal
    // is missing or gave no activation token.
    let fallback = adw::ActionRow::new();
    fallback.set_title("Set a shortcut in Settings");
    fallback.set_subtitle("Settings \u{203a} Keyboard \u{203a} Custom Shortcuts");
    let open_settings = gtk::Button::with_label("Open Settings");
    open_settings.set_valign(gtk::Align::Center);
    open_settings.connect_clicked(glib::clone!(
        #[strong]
        toast,
        move |b| open_keyboard_settings(b.upcast_ref(), toast.clone())
    ));
    fallback.add_suffix(&open_settings);
    keys.add(&fallback);
    let command = adw::ActionRow::new();
    command.set_title("Command");
    command.set_subtitle(&shortcut::command());
    command.add_css_class("property");
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.set_valign(gtk::Align::Center);
    copy.add_css_class("flat");
    copy.set_tooltip_text(Some("Copy the Command"));
    copy.update_property(&[gtk::accessible::Property::Label("Copy the Command")]);
    copy.connect_clicked(glib::clone!(
        #[strong]
        toast,
        move |b| {
            b.clipboard().set_text(&shortcut::command());
            toast("Command copied");
        }
    ));
    command.add_suffix(&copy);
    keys.add(&command);
    let sync_fallback = {
        let (fallback, command) = (fallback.clone(), command.clone());
        move || {
            let on = portal::shared().needs_fallback();
            fallback.set_visible(on);
            command.set_visible(on);
        }
    };
    sync_fallback();
    portal::shared().connect_changed(glib::clone!(
        #[weak]
        fallback,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            sync_fallback();
            refresh_row();
            let _ = &fallback;
            glib::ControlFlow::Continue
        }
    ));

    let now = adw::ActionRow::new();
    now.set_title("Open the ring now");
    now.set_activatable(true);
    now.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    now.connect_activated(move |_| {
        close();
        open_ring();
    });
    keys.add(&now);
    page.add(&keys);

    // ----- Output --------------------------------------------------------
    let output = adw::PreferencesGroup::new();
    output.set_title("Output");
    let place = adw::ComboRow::new();
    place.set_title("Save converted files in");
    place.set_model(Some(&gtk::StringList::new(&[
        "Downloads",
        "Next to the Original",
        "Ask Every Time",
    ])));
    place.set_selected(match (initial.ask_output, initial.output) {
        (true, _) => 2,
        (false, OutputPlace::Downloads) => 0,
        (false, OutputPlace::NextToOriginal) => 1,
    });
    place.connect_selected_notify({
        let update = update.clone();
        move |row| {
            let i = row.selected();
            update(&|s| {
                s.ask_output = i == 2;
                match i {
                    0 => s.output = OutputPlace::Downloads,
                    1 => s.output = OutputPlace::NextToOriginal,
                    _ => {}
                }
            });
        }
    });
    output.add(&place);

    let conflict = adw::ComboRow::new();
    conflict.set_title("If a file with that name exists");
    conflict.set_model(Some(&gtk::StringList::new(&["Keep Both", "Ask"])));
    conflict.set_selected(match initial.on_conflict {
        OnConflict::KeepBoth => 0,
        OnConflict::Ask => 1,
    });
    conflict.connect_selected_notify({
        let update = update.clone();
        move |row| {
            let c = if row.selected() == 1 {
                OnConflict::Ask
            } else {
                OnConflict::KeepBoth
            };
            update(&|s| s.on_conflict = c);
        }
    });
    output.add(&conflict);
    page.add(&output);

    // ----- Privacy -------------------------------------------------------
    let privacy = adw::PreferencesGroup::new();
    privacy.set_title("Privacy");
    let strip = adw::SwitchRow::new();
    strip.set_title("Remove location from photos");
    strip.set_active(initial.strip_location);
    strip.connect_active_notify({
        let update = update.clone();
        move |row| {
            let on = row.is_active();
            update(&|s| s.strip_location = on);
        }
    });
    privacy.add(&strip);
    page.add(&privacy);

    // ----- Quality -------------------------------------------------------
    let quality = adw::PreferencesGroup::new();
    quality.set_title("Quality");
    let q = adw::ComboRow::new();
    q.set_title("Image and video quality");
    q.set_model(Some(&gtk::StringList::new(&[
        "Smaller Files",
        "Balanced",
        "Best Quality",
    ])));
    q.set_selected(match initial.quality {
        Quality::Smaller => 0,
        Quality::Balanced => 1,
        Quality::Best => 2,
    });
    q.connect_selected_notify(move |row| {
        let v = match row.selected() {
            0 => Quality::Smaller,
            2 => Quality::Best,
            _ => Quality::Balanced,
        };
        update(&|s| s.quality = v);
    });
    quality.add(&q);
    page.add(&quality);

    // ----- Footer --------------------------------------------------------
    let footer = adw::PreferencesGroup::new();
    footer.set_description(Some(FOOTER));
    page.add(&footer);
    page
}

/// Sets up or changes the shortcut: the portal's own dialog when there is
/// one, a GNOME custom shortcut on the host, or instructions in a Flatpak
/// (it cannot write dconf).
async fn set_up_shortcut_async(from: gtk::Widget, toast: Rc<dyn Fn(&str)>) {
    let portal = portal::shared();
    portal.settled().await;
    if portal.state() == State::Ready {
        let result = if portal.trigger().is_some() {
            portal.configure(None).await
        } else {
            portal.bind().await
        };
        match result {
            Ok(Some(t)) => {
                return toast(&format!("Press {} to open Convertino", shortcut::label(&t)));
            }
            Ok(None) => return toast("No shortcut was set"),
            Err(PortalError::Cancelled) => return,
            Err(_) => {}
        }
    }
    fallback_shortcut(&from, toast);
}

fn set_up_shortcut(from: &gtk::Widget, toast: Rc<dyn Fn(&str)>) {
    glib::spawn_future_local(set_up_shortcut_async(from.clone(), toast));
}

/// The route without the portal: a custom shortcut written to GNOME's
/// settings on the host, instructions inside a Flatpak (it cannot write
/// dconf).
fn fallback_shortcut(from: &gtk::Widget, toast: Rc<dyn Fn(&str)>) {
    if in_flatpak() {
        settings_instructions(from);
        return;
    }
    match shortcut::install(shortcut::DEFAULT_BINDING) {
        Ok(()) => toast(&format!(
            "Press {} to open Convertino",
            shortcut::label(shortcut::DEFAULT_BINDING)
        )),
        Err(e) => toast(&e.to_string()),
    }
}

/// "Set a shortcut in Settings": the command to use and a button that opens
/// Settings › Keyboard.
fn settings_instructions(from: &gtk::Widget) {
    let dialog = adw::AlertDialog::new(
        Some("Set a Shortcut in Settings"),
        Some(
            "Open Settings \u{203a} Keyboard \u{203a} Custom Shortcuts, add a shortcut, and use this command.",
        ),
    );
    let cmd = gtk::Label::new(Some(&shortcut::command()));
    cmd.set_selectable(true);
    cmd.set_wrap(true);
    cmd.add_css_class("monospace");
    dialog.set_extra_child(Some(&cmd));
    dialog.add_response("close", "Close");
    dialog.add_response("open", "Open Settings");
    dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("open"));
    dialog.set_close_response("close");
    let target = from.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "open" {
            open_keyboard_settings(&target, Rc::new(|_| {}));
        }
    });
    dialog.present(Some(from));
}

/// Opens GNOME Settings at the keyboard page, through the OpenURI portal
/// when sandboxed. Failure only costs a hint: the instructions stay on screen.
fn open_keyboard_settings(from: &gtk::Widget, toast: Rc<dyn Fn(&str)>) {
    let launcher = gtk::UriLauncher::new("settings://keyboard");
    let window = from.root().and_downcast::<gtk::Window>();
    glib::spawn_future_local(async move {
        if launcher.launch_future(window.as_ref()).await.is_err() {
            toast("Open Settings \u{203a} Keyboard \u{203a} Custom Shortcuts yourself");
        }
    });
}

/// The two lines of the first-run dialog (design spec 10.2).
fn welcome_body(keys: &str, drag_and_summon: bool) -> String {
    if drag_and_summon {
        format!(
            "Holding a file? Press {keys} and drop it on the ring.\n\nOr copy a file, press {keys}, then Ctrl+V."
        )
    } else {
        format!(
            "Copy a file in Files, press {keys}, then Ctrl+V.\n\nOr press {keys} and Ctrl+O to choose one."
        )
    }
}

fn set_shortcut_label() -> &'static str {
    if portal::shared().state() == State::Unavailable {
        "Set Up Shortcut\u{2026}"
    } else {
        "Set Shortcut\u{2026}"
    }
}

/// The first-run dialog: what Convertino does, and setting the shortcut.
/// `done` runs once the user has finished (shortcut set or skipped).
pub fn welcome<F: Fn() + 'static>(parent: &gtk::Window, done: F) {
    let dialog = adw::AlertDialog::new(
        Some("Convert Files in One Move"),
        Some(&welcome_body(
            &keys_text(),
            cfg!(feature = "drag_and_summon"),
        )),
    );
    dialog.add_response("skip", "Skip");
    dialog.add_response("set", set_shortcut_label());
    dialog.set_response_appearance("set", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("set"));
    dialog.set_close_response("skip");
    // The portal is probed in the background; keep the dialog truthful.
    portal::shared().connect_changed(glib::clone!(
        #[weak]
        dialog,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move || {
            dialog.set_response_label("set", set_shortcut_label());
            dialog.set_body(&welcome_body(
                &keys_text(),
                cfg!(feature = "drag_and_summon"),
            ));
            glib::ControlFlow::Continue
        }
    ));
    let parent = parent.clone();
    glib::spawn_future_local(async move {
        let answer = dialog.clone().choose_future(Some(&parent)).await;
        if answer == "set" {
            let toast: Rc<dyn Fn(&str)> = Rc::new(glib::clone!(
                #[strong]
                parent,
                move |msg| {
                    let d = adw::AlertDialog::new(Some(msg), None);
                    d.add_response("ok", "OK");
                    d.present(Some(&parent));
                }
            ));
            set_up_shortcut_async(parent.clone().upcast(), toast).await;
        }
        // Once, on the first run: stay resident and start at login. A
        // refusal is fine; the ring then opens a little slower.
        let _ = portal::request_background().await;
        done();
    });
}

/// The keyboard shortcuts dialog (Ctrl+?). With no hint bar on the ring,
/// this is where every key is listed (design spec 6.1).
pub fn shortcuts(parent: &gtk::Window) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Keyboard Shortcuts");
    dialog.set_search_enabled(false);
    let page = adw::PreferencesPage::new();
    let open_keys = keys_text();
    let groups: [(&str, &[(&str, &str)]); 2] = [
        (
            "Ring",
            &[
                ("Open or close Convertino", open_keys.as_str()),
                ("Paste a copied file", "Ctrl+V"),
                ("Choose a file", "Ctrl+O"),
                ("Close, or cancel a conversion", "Esc"),
            ],
        ),
        (
            "Formats",
            &[
                ("Convert to format 1 to 8", "1 … 8"),
                ("Move between formats", "← →"),
                ("Convert to the selected format", "Enter"),
                ("Preferences", "Ctrl+,"),
                ("Keyboard shortcuts", "Ctrl+?"),
            ],
        ),
    ];
    for (title, rows) in groups {
        let group = adw::PreferencesGroup::new();
        group.set_title(title);
        for (what, keys) in rows {
            let row = adw::ActionRow::new();
            row.set_title(what);
            let label = gtk::Label::new(Some(keys));
            label.add_css_class("dim-label");
            label.add_css_class("numeric");
            row.add_suffix(&label);
            group.add(&row);
        }
        page.add(&group);
    }
    dialog.add(&page);
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_lines_follow_the_build_and_show_the_keys() {
        let a = welcome_body("Super+Alt+C", false);
        assert_eq!(
            a,
            "Copy a file in Files, press Super+Alt+C, then Ctrl+V.\n\nOr press Super+Alt+C and Ctrl+O to choose one."
        );
        let b = welcome_body("Ctrl+Shift+K", true);
        assert!(b.starts_with("Holding a file? Press Ctrl+Shift+K and drop it on the ring."));
        assert!(b.ends_with("press Ctrl+Shift+K, then Ctrl+V."));
    }
}
