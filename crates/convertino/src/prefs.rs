//! Preferences and the first-run welcome.

use adw::prelude::*;
use gtk::glib;

use crate::settings::{OutputPlace, Settings};
use crate::shortcut;

/// Shows the Preferences dialog. `on_change` receives the new settings.
pub fn show<F: Fn(Settings) + 'static>(parent: &gtk::Window, current: Settings, on_change: F) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Preferences");
    let page = adw::PreferencesPage::new();

    let keys = adw::PreferencesGroup::new();
    keys.set_title("Shortcut");
    let row = adw::ActionRow::new();
    row.set_title("Open Convertino");
    let button = gtk::Button::with_label("Set Up");
    button.set_valign(gtk::Align::Center);
    let refresh = {
        let row = row.clone();
        let button = button.clone();
        move || match shortcut::current() {
            Some(b) => {
                row.set_subtitle(&shortcut::label(&b));
                button.set_label("Reset");
            }
            None => {
                row.set_subtitle("Not set up yet");
                button.set_label("Set Up");
            }
        }
    };
    refresh();
    button.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            let msg = match shortcut::install(shortcut::DEFAULT_BINDING) {
                Ok(()) => format!(
                    "Press {} to open Convertino",
                    shortcut::label(shortcut::DEFAULT_BINDING)
                ),
                Err(e) => e.to_string(),
            };
            dialog.add_toast(adw::Toast::new(&msg));
            refresh();
        }
    ));
    row.add_suffix(&button);
    keys.add(&row);
    page.add(&keys);

    let output = adw::PreferencesGroup::new();
    output.set_title("Output");
    let place = adw::ComboRow::new();
    place.set_title("Save converted files in");
    place.set_model(Some(&gtk::StringList::new(&[
        "Downloads",
        "Next to the Original",
    ])));
    place.set_selected(match current.output {
        OutputPlace::Downloads => 0,
        OutputPlace::NextToOriginal => 1,
    });
    let base = current.clone();
    place.connect_selected_notify(move |row| {
        let mut s = base.clone();
        s.output = if row.selected() == 1 {
            OutputPlace::NextToOriginal
        } else {
            OutputPlace::Downloads
        };
        on_change(s);
    });
    output.add(&place);
    output.set_description(Some(
        "An existing file is never replaced: a new name such as \u{201c}photo (1).jpg\u{201d} is used instead.",
    ));
    page.add(&output);

    let privacy = adw::PreferencesGroup::new();
    privacy.set_description(Some(
        "Files never leave this computer. Conversions run offline in a sandbox, and location data is removed from photos.",
    ));
    page.add(&privacy);
    dialog.add(&page);
    dialog.present(Some(parent));
}

/// The first-run welcome: what Convertino does, and setting up the shortcut.
pub fn welcome(parent: &gtk::Window) {
    let keys = shortcut::label(shortcut::DEFAULT_BINDING);
    let dialog = adw::AlertDialog::new(
        Some("Convert Files in One Move"),
        Some(&if cfg!(feature = "drag_and_summon") {
            format!(
                "Holding a file? Press {keys} and drop it on the ring.\n\nOr copy a file, press {keys}, then Ctrl+V."
            )
        } else {
            format!(
                "Copy a file in Files, press {keys}, then Ctrl+V.\n\nOr press {keys} and Ctrl+O to choose one."
            )
        }),
    );
    dialog.add_response("skip", "Skip");
    dialog.add_response("set-up", "Set Up Shortcut");
    dialog.set_response_appearance("set-up", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("set-up"));
    dialog.set_close_response("skip");
    let parent_c = parent.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "set-up" {
            let (title, body) = match shortcut::install(shortcut::DEFAULT_BINDING) {
                Ok(()) => ("Shortcut Ready".to_owned(), format!("Press {keys} any time to open Convertino.")),
                Err(e) => ("Shortcut Not Set".to_owned(), format!("{e} You can set one in Settings › Keyboard › Custom Shortcuts with the command \u{201c}{}\u{201d}.", shortcut::command())),
            };
            let done = adw::AlertDialog::new(Some(&title), Some(&body));
            done.add_response("ok", "OK");
            done.present(Some(&parent_c));
        }
    });
    dialog.present(Some(parent));
}

/// The keyboard shortcuts dialog (Ctrl+?). With no hint bar on the ring,
/// this is where every key is listed (design spec 6.1).
pub fn shortcuts(parent: &gtk::Window) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Keyboard Shortcuts");
    dialog.set_search_enabled(false);
    let page = adw::PreferencesPage::new();
    let open_keys = shortcut::current().map_or_else(
        || shortcut::label(shortcut::DEFAULT_BINDING),
        |b| shortcut::label(&b),
    );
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
