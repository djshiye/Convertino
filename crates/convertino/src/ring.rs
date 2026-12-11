//! The ring window and its behaviour: states, keyboard, drag and drop,
//! paste, the file chooser, conversions and results.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use convertino_core::{
    CancelToken, ConvertError, Engine, Family, Format, Outcome, Request, Target,
};
use gtk::{gdk, gio, glib};

use crate::hub::HubMode;
use crate::model::{self, FAMILIES, Loaded, Phase};
use crate::prefs;
use crate::settings::{self, OutputPlace, Settings};
use crate::stage::Stage;

/// Messages from the conversion thread.
enum Msg {
    Progress {
        index: usize,
        fraction: f32,
    },
    Finished {
        index: usize,
        result: Result<Outcome, ConvertError>,
    },
    AllDone,
}

#[derive(Default)]
struct State {
    phase: Option<Phase>,
    before_drag: Option<Phase>,
    files: Vec<Loaded>,
    targets: Vec<Target>,
    cancel: Option<CancelToken>,
    started: Option<Instant>,
    outputs: Vec<Outcome>,
    failures: Vec<(String, ConvertError)>,
    folder: Option<PathBuf>,
    last_announced: Option<(u32, Instant)>,
    error_details: String,
    /// "Copy a file in Files first" is showing on the hub.
    paste_note: bool,
}

struct Inner {
    app: adw::Application,
    window: gtk::Window,
    stage: Stage,
    toasts: adw::ToastOverlay,
    engine: Engine,
    state: RefCell<State>,
    settings: RefCell<Settings>,
}

/// The ring window. Cheap to clone.
#[derive(Clone)]
pub struct Ring(Rc<Inner>);

impl Ring {
    /// Builds the (hidden) ring window for `app`.
    pub fn new(app: &adw::Application, engine: Engine) -> Self {
        let window = gtk::Window::builder()
            .application(app)
            .title("Convertino")
            .decorated(false)
            .hide_on_close(true)
            .build();
        window.add_css_class("convertino");
        window.update_property(&[
            gtk::accessible::Property::Label("Convertino"),
            gtk::accessible::Property::Description("Choose or drop a file to convert it"),
        ]);
        let stage = Stage::default();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stage));
        window.set_child(Some(&toasts));

        let ring = Ring(Rc::new(Inner {
            app: app.clone(),
            window,
            stage,
            toasts,
            engine,
            state: RefCell::new(State::default()),
            settings: RefCell::new(Settings::load()),
        }));
        ring.wire();
        ring.update_scale();
        ring.set_phase(Phase::Idle);
        ring
    }

    /// The ring's window.
    #[cfg(feature = "screenshots")]
    pub fn window(&self) -> gtk::Window {
        self.0.window.clone()
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_hover_wedge(&self, i: usize) {
        for (n, w) in self.0.stage.wedges().iter().enumerate() {
            if n == i {
                w.add_css_class("hover")
            } else {
                w.remove_css_class("hover")
            }
            w.refresh_hint();
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_paste_note(&self) {
        self.paste_note();
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_focus_wedge(&self, i: usize) {
        self.debug_hover_wedge(usize::MAX);
        if let Some(w) = self.0.stage.wedges().get(i) {
            self.0.window.add_css_class("keys");
            self.0.window.set_focus_visible(true);
            w.grab_focus();
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_converting(&self, p: f32) {
        let target = self.0.state.borrow().targets.first().map(|t| t.format);
        if let Some(target) = target {
            self.0.state.borrow_mut().started = Instant::now().checked_sub(Duration::from_secs(10));
            self.set_phase(Phase::Converting {
                target,
                progress: Some(p),
                current: 1,
            });
            self.focus_default();
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_success(&self) {
        let out = {
            let s = self.0.state.borrow();
            let f = s.files.first().cloned();
            let t = s.targets.first().map(|t| t.format);
            f.zip(t).map(|(f, t)| Outcome {
                output: settings::downloads().join(format!(
                    "{}.{}",
                    f.path.file_stem().unwrap_or_default().to_string_lossy(),
                    t.extension()
                )),
                is_folder: false,
                from: f.format,
            })
        };
        if let Some(o) = out {
            self.0.state.borrow_mut().outputs = vec![o];
            self.set_phase(Phase::Success);
            self.focus_default();
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_error(&self) {
        let e = ConvertError::Damaged(Format::Heic);
        self.show_error(e.title(), e.body("holiday.heic"), e.details());
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_drag_over(&self) {
        self.set_phase(Phase::DragOver);
    }

    fn weak(&self) -> std::rc::Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    fn with<F: Fn(Ring) + 'static>(&self, f: F) -> impl Fn() + 'static {
        let weak = self.weak();
        move || {
            if let Some(inner) = weak.upgrade() {
                f(Ring(inner));
            }
        }
    }

    fn wire(&self) {
        let st = &self.0.stage;
        st.hub().connect_activate(self.with(|r| r.hub_activated()));
        for (i, w) in st.wedges().iter().enumerate() {
            w.connect_activate(self.with(move |r| r.wedge_activated(i)));
        }

        // Keyboard.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak();
        keys.connect_key_pressed(move |_, key, _, mods| {
            weak.upgrade()
                .map_or(glib::Propagation::Proceed, |i| Ring(i).key(key, mods))
        });
        self.0.window.add_controller(keys);

        // The ring opens at the pointer: take the first position reported.
        let motion = gtk::EventControllerMotion::new();
        let weak = self.weak();
        let place = move |x: f64, y: f64| {
            if let Some(i) = weak.upgrade()
                && !i.stage.has_pointer()
            {
                i.stage.set_pointer(Some((x as f32, y as f32)));
            }
        };
        let p2 = place.clone();
        motion.connect_enter(move |_, x, y| place(x, y));
        motion.connect_motion(move |_, x, y| p2(x, y));
        st.add_controller(motion);

        // A click on the transparent area dismisses, in every state.
        let click = gtk::GestureClick::new();
        let weak = self.weak();
        click.connect_pressed(move |g, _, x, y| {
            if let Some(i) = weak.upgrade() {
                Ring(i.clone()).clear_paste_note();
                if !i.stage.on_ring(x, y) {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    Ring(i).hide();
                }
            }
        });
        st.add_controller(click);

        // Drops anywhere on the window count as drops on the hub.
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = self.weak();
        drop.connect_enter(move |_, x, y| {
            let Some(i) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            if !i.stage.has_pointer() {
                i.stage.set_pointer(Some((x as f32, y as f32)));
            }
            let r = Ring(i);
            if r.phase_is(|p| matches!(p, Phase::Converting { .. })) {
                return gdk::DragAction::empty();
            }
            let prev = r.phase();
            r.0.state.borrow_mut().before_drag = Some(prev);
            r.set_phase(Phase::DragOver);
            r.announce("Convertino. Release to convert.", false);
            gdk::DragAction::COPY
        });
        let weak = self.weak();
        drop.connect_leave(move |_| {
            if let Some(i) = weak.upgrade() {
                let r = Ring(i);
                let prev = r.0.state.borrow_mut().before_drag.take();
                if let (Some(prev), true) = (prev, r.phase_is(|p| *p == Phase::DragOver)) {
                    r.set_phase(prev);
                }
            }
        });
        let weak = self.weak();
        drop.connect_drop(move |_, value, _, _| {
            let Some(i) = weak.upgrade() else {
                return false;
            };
            let r = Ring(i);
            r.0.state.borrow_mut().before_drag = None;
            match value.get::<gdk::FileList>() {
                Ok(list) => {
                    r.load(list.files().iter().filter_map(|f| f.path()).collect());
                    true
                }
                Err(_) => false,
            }
        });
        st.add_controller(drop);

        // Theme and text-size changes.
        let style = adw::StyleManager::default();
        for prop in ["dark", "high-contrast"] {
            let weak = self.weak();
            style.connect_notify_local(Some(prop), move |_, _| {
                if let Some(i) = weak.upgrade() {
                    i.stage.refresh_colors();
                }
            });
        }
        if let Some(settings) = gtk::Settings::default() {
            let weak = self.weak();
            settings.connect_gtk_xft_dpi_notify(move |_| {
                if let Some(i) = weak.upgrade() {
                    Ring(i).update_scale();
                }
            });
        }
        let weak = self.weak();
        self.0.window.connect_map(move |_| {
            if let Some(i) = weak.upgrade() {
                i.stage.refresh_colors();
            }
        });
    }

    /// Ring size follows the text scaling factor (Large Text = 1.25).
    fn update_scale(&self) {
        let dpi = gtk::Settings::default().map_or(96 * 1024, |s| s.gtk_xft_dpi());
        let scale = if dpi > 0 {
            dpi as f32 / (96.0 * 1024.0)
        } else {
            1.0
        };
        self.0.stage.set_scale(scale.clamp(1.0, 2.0));
    }

    // ----- showing and hiding -------------------------------------------

    /// Opens the ring. With files (Open With, command line) they are loaded
    /// and the ring is centred; otherwise it opens at the pointer.
    pub fn show(&self, files: Vec<PathBuf>) {
        let i = &self.0;
        i.stage.set_pointer(None);
        // Key numbers stay hidden until the keyboard is used (spec 4, 04).
        i.window.remove_css_class("keys");
        if !files.is_empty() {
            self.load(files);
        } else if !self
            .phase_is(|p| matches!(p, Phase::Converting { .. } | Phase::Success | Phase::Error))
        {
            self.reset();
        }
        if !i.window.is_visible() {
            i.window.set_opacity(0.0);
        }
        i.window.maximize();
        i.window.present();
        self.fade(1.0, 120, false);
        let st = self.phase();
        if st == Phase::Idle {
            self.announce(
                "Convertino. Press Control V to paste a copied file, or Control O to choose one.",
                false,
            );
        }
        self.focus_default();
    }

    /// Opens the ring using the XDG activation token from the trigger (the
    /// portal's `Activated` signal or the launcher), so GNOME maps it focused
    /// and on top (design spec 3).
    pub fn show_with_token(&self, files: Vec<PathBuf>, token: Option<&str>) {
        if let Some(t) = token.filter(|t| !t.is_empty()) {
            self.0.window.set_startup_id(t);
        }
        self.show(files);
    }

    /// Like `toggle`, with an activation token.
    pub fn toggle_with_token(&self, token: Option<&str>) {
        if self.0.window.is_visible() {
            self.hide();
        } else {
            self.show_with_token(vec![], token);
        }
    }

    /// Closes the ring if open, opens it otherwise.
    pub fn toggle(&self) {
        if self.0.window.is_visible() {
            self.hide()
        } else {
            self.show(vec![])
        }
    }

    /// Hides the ring. A running conversion continues and ends with a
    /// notification.
    pub fn hide(&self) {
        if self.phase_is(|p| matches!(p, Phase::Success | Phase::Error)) {
            self.reset();
        }
        self.fade(0.0, 100, true);
    }

    fn fade(&self, to: f64, ms: u32, then_hide: bool) {
        let w = &self.0.window;
        let target = adw::PropertyAnimationTarget::new(w, "opacity");
        let anim = adw::TimedAnimation::new(w, w.opacity(), to, ms, target);
        anim.set_easing(adw::Easing::EaseOutCubic);
        if then_hide {
            let w = w.clone();
            anim.connect_done(move |_| {
                w.set_visible(false);
                w.set_opacity(1.0);
            });
        }
        anim.play();
    }

    fn reset(&self) {
        {
            let mut s = self.0.state.borrow_mut();
            s.files.clear();
            s.targets.clear();
            s.outputs.clear();
            s.failures.clear();
        }
        self.set_phase(Phase::Idle);
    }

    // ----- state ---------------------------------------------------------

    fn phase(&self) -> Phase {
        self.0.state.borrow().phase.clone().unwrap_or(Phase::Idle)
    }

    fn phase_is(&self, f: impl Fn(&Phase) -> bool) -> bool {
        f(&self.phase())
    }

    fn set_phase(&self, phase: Phase) {
        self.0.state.borrow_mut().phase = Some(phase);
        self.render();
    }

    fn announce(&self, msg: &str, assertive: bool) {
        let p = if assertive {
            gtk::AccessibleAnnouncementPriority::High
        } else {
            gtk::AccessibleAnnouncementPriority::Medium
        };
        self.0.window.announce(msg, p);
    }

    fn render(&self) {
        let i = &self.0;
        let st = &i.stage;
        let hub = st.hub();
        let state = i.state.borrow();
        let phase = state.phase.clone().unwrap_or(Phase::Idle);
        if phase == Phase::Idle && state.paste_note {
            hub.add_css_class("note")
        } else {
            hub.remove_css_class("note")
        }
        let wedges = st.wedges();
        clear(&st.top());
        clear(&st.bottom());
        for w in &wedges {
            for c in ["active", "faded", "quiet", "hover", "family"] {
                w.remove_css_class(c);
            }
            w.set_sensitive(true);
            w.set_opacity(1.0);
            w.set_focusable(true);
        }
        match &phase {
            Phase::Idle | Phase::DragOver => {
                st.set_wedge_count(FAMILIES.len());
                for (n, (w, fam)) in wedges.iter().zip(FAMILIES).enumerate() {
                    w.add_css_class("family");
                    w.set_content(fam.label, "", Some(fam.icon), None);
                    w.update_property(&[gtk::accessible::Property::Label(fam.action)]);
                    w.set_tooltip_text(Some(&format!("{} · {}", fam.label, n + 1)));
                    if phase == Phase::DragOver {
                        w.add_css_class("faded");
                        w.set_focusable(false);
                    }
                }
                if phase == Phase::Idle {
                    hub.set_mode(HubMode::Idle);
                    let sub = if state.paste_note {
                        "Copy a file\nin Files first"
                    } else {
                        "or press Ctrl+V"
                    };
                    hub.set_text(Some("folder-open-symbolic"), "Choose a file", sub);
                    hub.update_property(&[gtk::accessible::Property::Label("Choose a file…")]);
                } else {
                    hub.set_mode(HubMode::DragOver);
                    hub.set_text(Some("folder-download-symbolic"), "Release to convert", "");
                }
            }
            Phase::Menu => {
                let from = state.files.first().map(|f| f.format);
                st.set_wedge_count(state.targets.len());
                for (n, (w, t)) in wedges.iter().zip(&state.targets).enumerate() {
                    let hint = from.map_or("", |f| model::hint(f, t.format));
                    w.set_content(t.format.label(), hint, None, Some(n + 1));
                    let name = if hint.is_empty() {
                        t.format.label().to_owned()
                    } else {
                        format!("{}, {}", t.format.label(), hint.to_lowercase())
                    };
                    w.update_property(&[
                        gtk::accessible::Property::Label(&name),
                        gtk::accessible::Property::KeyShortcuts(&(n + 1).to_string()),
                    ]);
                    w.set_tooltip_text(Some(&format!("{} · {}", t.format.label(), n + 1)));
                }
                self.render_file_hub(&state.files);
            }
            Phase::Converting {
                target,
                progress,
                current,
            } => {
                let idx = state.targets.iter().position(|t| t.format == *target);
                for (n, w) in wedges.iter().enumerate() {
                    if Some(n) == idx {
                        w.add_css_class("active");
                    } else {
                        // Faded wedges keep their shape but drop their text,
                        // so the Cancel button reads cleanly over them.
                        w.add_css_class("faded");
                        w.add_css_class("quiet");
                    }
                    w.set_focusable(false);
                }
                // Cancel goes in the lower band, or the upper one when the
                // chosen wedge sits at the bottom.
                let chosen_low = idx.is_some_and(|i| {
                    let a = crate::geometry::mid_angle(i, state.targets.len())
                        .rem_euclid(std::f32::consts::TAU);
                    (std::f32::consts::FRAC_PI_2 * 1.5..=std::f32::consts::PI * 1.25).contains(&a)
                });
                let cancel_panel = if chosen_low { st.top() } else { st.bottom() };
                hub.set_mode(HubMode::Progress(*progress));
                let pct = progress.map(|p| format!("{}%", (p * 100.0).round() as u32));
                let total = state.files.len();
                let title = match (&pct, total) {
                    (Some(p), 1) => p.clone(),
                    (Some(p), _) => format!("{current} of {total} · {p}"),
                    (None, 1) => "Converting…".to_owned(),
                    (None, _) => format!("{current} of {total}"),
                };
                let left = match (state.started, progress) {
                    (Some(t), Some(p)) => {
                        model::time_left(t.elapsed().as_secs_f64(), *p).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                hub.set_text(None, &title, &left);
                hub.update_property(&[gtk::accessible::Property::Label(&format!(
                    "Converting to {}",
                    target.label()
                ))]);
                let cancel = gtk::Button::with_label("Cancel");
                cancel.add_css_class("pill");
                cancel.set_halign(gtk::Align::Center);
                cancel.connect_clicked({
                    let f = self.with(|r| r.cancel());
                    move |_| f()
                });
                cancel_panel.append(&cancel);
            }
            Phase::Success => {
                st.set_wedge_count(0);
                hub.set_mode(HubMode::Success);
                hub.set_text(Some("object-select-symbolic"), "Converted", "");
                hub.update_property(&[gtk::accessible::Property::Label("Converted")]);
                let top = st.top();
                let (title, sub) = success_text(&state, &self.downloads());
                let name = gtk::Label::new(Some(&model::middle_ellipsis(&title, 30)));
                name.add_css_class("heading");
                name.set_tooltip_text(Some(&title));
                let where_ = gtk::Label::new(Some(&sub));
                where_.add_css_class("secondary");
                where_.set_wrap(true);
                where_.set_justify(gtk::Justification::Center);
                top.append(&name);
                top.append(&where_);
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.set_halign(gtk::Align::Center);
                let show = gtk::Button::with_label("Show in Files");
                show.add_css_class("pill");
                show.connect_clicked({
                    let f = self.with(|r| r.show_in_files());
                    move |_| f()
                });
                let open = gtk::Button::with_label(if state.outputs.len() > 1 {
                    "Open Folder"
                } else {
                    "Open"
                });
                open.add_css_class("pill");
                open.add_css_class("suggested-action");
                open.connect_clicked({
                    let f = self.with(|r| r.open_result());
                    move |_| f()
                });
                row.append(&show);
                row.append(&open);
                st.bottom().append(&row);
            }
            Phase::Error => {
                st.set_wedge_count(0);
                hub.set_mode(HubMode::Error);
                hub.set_text(Some("dialog-error-symbolic"), "Couldn't convert", "");
                hub.update_property(&[gtk::accessible::Property::Label("Couldn't convert")]);
                let (title, body) = error_text(&state);
                let t = gtk::Label::new(Some(&title));
                t.add_css_class("heading");
                t.set_wrap(true);
                t.set_justify(gtk::Justification::Center);
                let b = gtk::Label::new(Some(&body));
                b.add_css_class("secondary");
                b.set_wrap(true);
                b.set_justify(gtk::Justification::Center);
                b.set_max_width_chars(34);
                st.top().append(&t);
                st.top().append(&b);
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.set_halign(gtk::Align::Center);
                let details = gtk::Button::with_label("Details");
                details.add_css_class("pill");
                details.connect_clicked({
                    let f = self.with(|r| r.show_details());
                    move |_| f()
                });
                let choose = gtk::Button::with_label("Choose File…");
                choose.add_css_class("pill");
                choose.add_css_class("suggested-action");
                choose.connect_clicked({
                    let f = self.with(|r| r.choose(None));
                    move |_| f()
                });
                row.append(&details);
                row.append(&choose);
                st.bottom().append(&row);
            }
        }
        for w in &wedges {
            w.refresh_hint();
        }
        st.refresh_colors();
    }

    fn render_file_hub(&self, files: &[Loaded]) {
        let hub = self.0.stage.hub();
        hub.set_mode(HubMode::File);
        let Some(first) = files.first() else { return };
        let icon = family_icon(first.format.family());
        if files.len() == 1 {
            let name = model::file_name(&first.path);
            let sub = format!(
                "{} · {}",
                first.format.label(),
                model::human_size(first.size)
            );
            hub.set_text(Some(icon), &model::middle_ellipsis(&name, 16), &sub);
            hub.set_tooltip_text(Some(&name));
            hub.update_property(&[gtk::accessible::Property::Label(&format!(
                "{name}, {}, {}",
                first.format.description(),
                model::human_size(first.size)
            ))]);
        } else {
            let label = model::batch_label(files);
            let total: u64 = files.iter().map(|f| f.size).sum();
            hub.set_text(Some(icon), &label, &model::human_size(total));
            hub.set_tooltip_text(None);
            hub.update_property(&[gtk::accessible::Property::Label(&label)]);
        }
    }

    fn focus_default(&self) {
        let st = &self.0.stage;
        match self.phase() {
            Phase::Menu => {
                if let Some(w) = st.wedges().first() {
                    w.grab_focus();
                }
            }
            Phase::Success | Phase::Error | Phase::Converting { .. } => {
                // The suggested button (Open, Choose File…), or Cancel.
                let mut last = None;
                let mut stack: Vec<gtk::Widget> = vec![st.top().upcast(), st.bottom().upcast()];
                while let Some(w) = stack.pop() {
                    if w.is::<gtk::Button>()
                        && (last.is_none() || w.has_css_class("suggested-action"))
                    {
                        last = Some(w.clone());
                    }
                    let mut c = w.last_child();
                    while let Some(x) = c {
                        stack.push(x.clone());
                        c = x.prev_sibling();
                    }
                }
                if let Some(b) = last {
                    b.grab_focus();
                }
            }
            _ => {
                st.hub().grab_focus();
            }
        }
    }

    // ----- input ---------------------------------------------------------

    fn key(&self, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use glib::Propagation::{Proceed, Stop};
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let phase = self.phase();
        let converting = matches!(phase, Phase::Converting { .. });
        self.0.window.add_css_class("keys");
        self.clear_paste_note();
        if key == gdk::Key::Escape {
            if converting {
                self.cancel()
            } else {
                self.hide()
            }
            return Stop;
        }
        if ctrl {
            match key.to_lower() {
                gdk::Key::v if !converting => self.paste(),
                gdk::Key::o if !converting => self.choose(None),
                gdk::Key::comma => self.open_preferences(),
                gdk::Key::question | gdk::Key::slash => crate::prefs::shortcuts(&self.0.window),
                _ => return Proceed,
            }
            return Stop;
        }
        if let Some(n) = key
            .to_unicode()
            .and_then(|c| c.to_digit(10))
            .filter(|n| (1..=8).contains(n))
        {
            let idx = n as usize - 1;
            match phase {
                Phase::Idle => {
                    if let Some(fam) = FAMILIES.get(idx) {
                        self.choose(Some(fam.formats));
                    }
                }
                Phase::Menu => self.wedge_activated(idx),
                _ => return Proceed,
            }
            return Stop;
        }
        if matches!(
            key,
            gdk::Key::Left
                | gdk::Key::Right
                | gdk::Key::Up
                | gdk::Key::Down
                | gdk::Key::Home
                | gdk::Key::End
                | gdk::Key::Tab
        ) {
            // Keyboard use: show the focus ring (GTK's focus-visible rule).
            self.0.window.set_focus_visible(true);
        }
        let count = self.0.stage.wedge_count();
        let focused = self.focused_wedge();
        let step = |delta: isize| {
            if count == 0 {
                return Proceed;
            }
            let from = focused.map_or(if delta > 0 { -1 } else { 0 }, |f| f as isize);
            let to = (from + delta).rem_euclid(count as isize) as usize;
            if let Some(w) = self.0.stage.wedges().get(to)
                && w.is_focusable()
            {
                w.grab_focus();
            }
            Stop
        };
        match key {
            gdk::Key::Right | gdk::Key::Down if matches!(phase, Phase::Menu | Phase::Idle) => {
                step(1)
            }
            gdk::Key::Left | gdk::Key::Up if matches!(phase, Phase::Menu | Phase::Idle) => step(-1),
            gdk::Key::Home if matches!(phase, Phase::Menu | Phase::Idle) => {
                if let Some(w) = self.0.stage.wedges().first() {
                    w.grab_focus();
                }
                Stop
            }
            gdk::Key::End if matches!(phase, Phase::Menu | Phase::Idle) && count > 0 => {
                if let Some(w) = self.0.stage.wedges().get(count - 1) {
                    w.grab_focus();
                }
                Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                if let Some(i) = focused {
                    self.wedge_activated(i);
                    Stop
                } else if self.0.stage.hub().has_focus() {
                    self.hub_activated();
                    Stop
                } else {
                    Proceed
                }
            }
            _ => Proceed,
        }
    }

    fn focused_wedge(&self) -> Option<usize> {
        self.0.stage.wedges().iter().position(|w| w.has_focus())
    }

    fn hub_activated(&self) {
        if matches!(self.phase(), Phase::Idle | Phase::Menu) {
            self.choose(None);
        }
    }

    fn wedge_activated(&self, index: usize) {
        match self.phase() {
            Phase::Idle => {
                if let Some(fam) = FAMILIES.get(index) {
                    self.choose(Some(fam.formats));
                }
            }
            Phase::Menu => {
                let target = self.0.state.borrow().targets.get(index).map(|t| t.format);
                if let Some(t) = target {
                    self.convert(t);
                }
            }
            _ => {}
        }
    }

    fn paste(&self) {
        let clipboard = WidgetExt::display(&self.0.window).clipboard();
        let has_files = clipboard
            .formats()
            .contains_type(gdk::FileList::static_type());
        if !has_files {
            self.paste_note();
            return;
        }
        let weak = self.weak();
        clipboard.read_value_async(
            gdk::FileList::static_type(),
            glib::Priority::DEFAULT,
            gio::Cancellable::NONE,
            move |res| {
                let Some(i) = weak.upgrade() else { return };
                let r = Ring(i);
                match res.ok().and_then(|v| v.get::<gdk::FileList>().ok()) {
                    Some(list) => r.load(list.files().iter().filter_map(|f| f.path()).collect()),
                    None => r.paste_note(),
                }
            },
        );
    }

    /// Ctrl+V with no files copied: shake the hub and replace its second
    /// line until the next key press or click (design spec 2.2).
    fn paste_note(&self) {
        if self.phase() != Phase::Idle {
            self.announce("Nothing to paste. Copy a file in Files first.", true);
            return;
        }
        self.0.state.borrow_mut().paste_note = true;
        self.render();
        self.announce("Nothing to paste. Copy a file in Files first.", true);
        if self.0.window.settings().is_gtk_enable_animations() {
            self.0.stage.shake_hub();
        }
    }

    fn clear_paste_note(&self) {
        let was = std::mem::take(&mut self.0.state.borrow_mut().paste_note);
        if was {
            self.render();
        }
    }

    fn choose(&self, formats: Option<&'static [Format]>) {
        let dialog = gtk::FileDialog::builder()
            .title("Choose Files to Convert")
            .modal(true)
            .build();
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        let all = gtk::FileFilter::new();
        all.set_name(Some("Files Convertino Can Read"));
        let family_filter = formats.map(|fs| {
            let f = gtk::FileFilter::new();
            f.set_name(
                FAMILIES
                    .iter()
                    .find(|fam| fam.formats == fs)
                    .map(|fam| fam.label),
            );
            for fmt in fs {
                add_patterns(&f, *fmt);
            }
            f
        });
        for fmt in Format::ALL {
            add_patterns(&all, *fmt);
        }
        if let Some(f) = &family_filter {
            filters.append(f);
        }
        filters.append(&all);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(family_filter.as_ref().or(Some(&all)));
        let weak = self.weak();
        dialog.open_multiple(Some(&self.0.window), gio::Cancellable::NONE, move |res| {
            let Some(i) = weak.upgrade() else { return };
            if let Ok(list) = res {
                let paths: Vec<PathBuf> = (0..list.n_items())
                    .filter_map(|n| list.item(n).and_downcast::<gio::File>())
                    .filter_map(|f| f.path())
                    .collect();
                Ring(i).load(paths);
            }
        });
    }

    // ----- loading -------------------------------------------------------

    /// Detects the files' formats off the main thread, then shows the menu.
    pub fn load(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if paths.len() > model::MAX_FILES {
            self.show_error(
                "Too many files".into(),
                "Drop up to 100 files at a time.".into(),
                String::new(),
            );
            return;
        }
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let detected = gio::spawn_blocking(move || {
                paths
                    .into_iter()
                    .map(|p| {
                        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        let res = convertino_core::detect(&p);
                        (p, size, res)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let (Some(i), Ok(detected)) = (weak.upgrade(), detected) else {
                return;
            };
            Ring(i).loaded(detected);
        });
    }

    fn loaded(&self, detected: Vec<(PathBuf, u64, Result<Format, ConvertError>)>) {
        let mut files = Vec::new();
        let mut first_error = None;
        for (path, size, res) in detected {
            match res {
                Ok(format) => files.push(Loaded { path, format, size }),
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some((model::file_name(&path), e));
                    }
                }
            }
        }
        if files.is_empty() {
            let (name, e) =
                first_error.unwrap_or_else(|| (String::new(), ConvertError::UnknownFormat));
            self.announce(&format!("{}. {}", e.title(), e.body(&name)), true);
            self.show_error(e.title(), e.body(&name), e.details());
            return;
        }
        let Some(first) = files.first() else { return };
        let engine = &self.0.engine;
        let targets = model::shared_targets(&files, |f| engine.targets(f));
        if targets.is_empty() {
            let (title, body) = if files.len() > 1 {
                (
                    "These files don't share a format".to_owned(),
                    "Drop files of one kind at a time.".to_owned(),
                )
            } else {
                let tool = engine
                    .targets(first.format)
                    .into_iter()
                    .find_map(|t| t.missing);
                let e = tool.map_or(ConvertError::UnknownFormat, ConvertError::MissingTool);
                (e.title(), e.body(&model::file_name(&first.path)))
            };
            self.show_error(title, body, String::new());
            return;
        }
        if let Some((name, _)) = &first_error {
            self.0.toasts.add_toast(adw::Toast::new(&format!(
                "{name} couldn't be read and was left out"
            )));
        }
        let summary = if files.len() == 1 {
            format!("{} loaded", model::file_name(&first.path))
        } else {
            format!("{} loaded", model::batch_label(&files))
        };
        let first_target = targets
            .first()
            .map(|t| t.format.label())
            .unwrap_or_default();
        let n = targets.len();
        {
            let mut s = self.0.state.borrow_mut();
            s.files = files;
            s.targets = targets;
            s.outputs.clear();
            s.failures.clear();
        }
        self.set_phase(Phase::Menu);
        self.focus_default();
        self.announce(&format!("{summary}. {n} formats. {first_target}, 1 of {n}. Press a number to convert, or Escape to close."), false);
    }

    fn show_error(&self, title: String, body: String, details: String) {
        {
            let mut s = self.0.state.borrow_mut();
            s.error_details = details;
            s.outputs.clear();
            s.files.clear();
        }
        self.set_phase_error(title, body);
    }

    fn set_phase_error(&self, title: String, body: String) {
        self.0.state.borrow_mut().failures =
            vec![(format!("{title}\n{body}"), ConvertError::Failed)];
        self.set_phase(Phase::Error);
        self.focus_default();
    }

    // ----- converting ----------------------------------------------------

    fn downloads(&self) -> PathBuf {
        settings::downloads()
    }

    fn convert(&self, target: Format) {
        let (files, place) = {
            let s = self.0.state.borrow();
            (s.files.clone(), self.0.settings.borrow().output)
        };
        let downloads = self.downloads();
        let token = CancelToken::new();
        {
            let mut s = self.0.state.borrow_mut();
            s.cancel = Some(token.clone());
            s.started = Some(Instant::now());
            s.outputs.clear();
            s.failures.clear();
            s.last_announced = None;
        }
        self.set_phase(Phase::Converting {
            target,
            progress: Some(0.0),
            current: 1,
        });
        self.focus_default();
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let engine = self.0.engine.clone();
        std::thread::spawn(move || {
            for (index, f) in files.iter().enumerate() {
                if token.is_cancelled() {
                    break;
                }
                let folder = match place {
                    OutputPlace::Downloads => Some(downloads.clone()),
                    OutputPlace::NextToOriginal => None,
                };
                let req = Request {
                    input: f.path.clone(),
                    to: target,
                    folder,
                };
                let progress_tx = tx.clone();
                let mut last = Instant::now() - Duration::from_secs(1);
                let result = engine.convert(
                    &req,
                    &mut |fraction| {
                        if last.elapsed() > Duration::from_millis(50) || fraction >= 1.0 {
                            last = Instant::now();
                            let _ = progress_tx.send_blocking(Msg::Progress { index, fraction });
                        }
                    },
                    &token,
                );
                if tx.send_blocking(Msg::Finished { index, result }).is_err() {
                    return;
                }
            }
            let _ = tx.send_blocking(Msg::AllDone);
        });
        let weak = self.weak();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(i) = weak.upgrade() else { return };
                Ring(i).on_msg(msg, target);
            }
        });
    }

    fn on_msg(&self, msg: Msg, target: Format) {
        match msg {
            Msg::Progress { index, fraction } => {
                let total = self.0.state.borrow().files.len().max(1);
                if !matches!(self.phase(), Phase::Converting { .. }) {
                    return;
                }
                let overall = (index as f32 + fraction) / total as f32;
                self.0.state.borrow_mut().phase = Some(Phase::Converting {
                    target,
                    progress: Some(overall),
                    current: index + 1,
                });
                self.render_progress_only(target, overall, index + 1);
                self.announce_progress(overall);
            }
            Msg::Finished { index, result } => {
                let name = self
                    .0
                    .state
                    .borrow()
                    .files
                    .get(index)
                    .map(|f| model::file_name(&f.path))
                    .unwrap_or_default();
                let mut s = self.0.state.borrow_mut();
                match result {
                    Ok(o) => {
                        s.folder = o.output.parent().map(PathBuf::from);
                        s.outputs.push(o);
                    }
                    Err(e) => s.failures.push((name, e)),
                }
            }
            Msg::AllDone => self.finished(target),
        }
    }

    fn render_progress_only(&self, target: Format, overall: f32, current: usize) {
        let hub = self.0.stage.hub();
        hub.set_mode(HubMode::Progress(Some(overall)));
        let s = self.0.state.borrow();
        let total = s.files.len();
        let pct = format!("{}%", (overall * 100.0).round() as u32);
        let title = if total > 1 {
            format!("{current} of {total} · {pct}")
        } else {
            pct
        };
        let left = s
            .started
            .and_then(|t| model::time_left(t.elapsed().as_secs_f64(), overall))
            .unwrap_or_default();
        hub.set_text(None, &title, &left);
        hub.update_property(&[
            gtk::accessible::Property::Label(&format!("Converting to {}", target.label())),
            gtk::accessible::Property::ValueNow(f64::from(overall * 100.0)),
        ]);
    }

    /// Every 25%, never more often than every 2 s (design spec 6.4).
    fn announce_progress(&self, overall: f32) {
        let quarter = ((overall * 4.0).floor() as u32).min(3) * 25;
        if quarter == 0 {
            return;
        }
        let due = {
            let s = self.0.state.borrow();
            match s.last_announced {
                Some((q, t)) => q != quarter && t.elapsed() >= Duration::from_secs(2),
                None => true,
            }
        };
        if due {
            self.0.state.borrow_mut().last_announced = Some((quarter, Instant::now()));
            self.announce(&format!("{quarter} percent"), false);
        }
    }

    fn finished(&self, target: Format) {
        let visible = self.0.window.is_visible();
        let (ok, failed, cancelled) = {
            let s = self.0.state.borrow();
            let cancelled = s
                .failures
                .iter()
                .any(|(_, e)| *e == ConvertError::Cancelled);
            (s.outputs.len(), s.failures.len(), cancelled)
        };
        self.0.state.borrow_mut().cancel = None;
        if cancelled {
            self.set_phase(Phase::Menu);
            self.focus_default();
            self.0
                .toasts
                .add_toast(adw::Toast::new("Conversion cancelled"));
            self.announce("Conversion cancelled.", false);
            return;
        }
        if failed == 0 {
            self.set_phase(Phase::Success);
            self.focus_default();
            let (title, sub) = success_text(&self.0.state.borrow(), &self.downloads());
            self.announce(
                &format!("Converted. {title} {}. Open button.", sub.to_lowercase()),
                true,
            );
            if !visible {
                self.notify_done(&title, true);
            }
        } else {
            let details = {
                let s = self.0.state.borrow();
                s.failures
                    .iter()
                    .map(|(n, e)| format!("{n}: {}", e.details()))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let (title, body) = {
                let s = self.0.state.borrow();
                match (ok, s.failures.first()) {
                    (0, Some((name, e))) => (e.title(), e.body(name)),
                    (_, _) => (
                        format!("{ok} of {} converted", ok + failed),
                        if failed == 1 {
                            "One file couldn't be converted.".into()
                        } else {
                            format!("{failed} files couldn't be converted.")
                        },
                    ),
                }
            };
            self.0.state.borrow_mut().error_details = details;
            self.announce(&format!("{title}. {body}"), true);
            self.set_phase_error(title.clone(), body);
            if !visible {
                self.notify_done(&title, false);
            }
        }
        let _ = target;
    }

    fn notify_done(&self, title: &str, ok: bool) {
        let heading = if ok {
            format!("{title} is ready")
        } else {
            "Couldn't convert".to_owned()
        };
        let n = gio::Notification::new(&heading);
        if !ok {
            n.set_body(Some(title));
        }
        n.set_default_action("app.show");
        self.0.app.send_notification(Some("result"), &n);
    }

    fn cancel(&self) {
        if let Some(t) = self.0.state.borrow().cancel.as_ref() {
            t.cancel();
        }
    }

    // ----- results -------------------------------------------------------

    fn result_file(&self) -> Option<gio::File> {
        let s = self.0.state.borrow();
        match s.outputs.as_slice() {
            [one] => Some(gio::File::for_path(&one.output)),
            [] => None,
            _ => s.folder.as_ref().map(gio::File::for_path),
        }
    }

    fn open_result(&self) {
        let Some(file) = self.result_file() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(&file));
        let weak = self.weak();
        launcher.launch(Some(&self.0.window), gio::Cancellable::NONE, move |res| {
            if let Some(i) = weak.upgrade() {
                if res.is_err() {
                    i.toasts.add_toast(adw::Toast::new(
                        "No app is set up to open this kind of file",
                    ));
                } else {
                    Ring(i).hide();
                }
            }
        });
    }

    fn show_in_files(&self) {
        let Some(file) = self.result_file() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(&file));
        let weak = self.weak();
        launcher.open_containing_folder(Some(&self.0.window), gio::Cancellable::NONE, move |res| {
            if let (Some(i), Ok(())) = (weak.upgrade(), res) {
                Ring(i).hide();
            }
        });
    }

    fn show_details(&self) {
        let details = self.0.state.borrow().error_details.clone();
        let body = if details.is_empty() {
            "No more details are available.".to_owned()
        } else {
            details
        };
        let dialog = adw::AlertDialog::new(Some("Details"), Some(&body));
        dialog.add_response("close", "Close");
        dialog.present(Some(&self.0.window));
    }

    fn open_preferences(&self) {
        let weak = self.weak();
        prefs::show(&self.0.window, self.0.settings.borrow().clone(), move |s| {
            if let Some(i) = weak.upgrade() {
                s.save();
                i.settings.replace(s);
            }
        });
    }
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn family_icon(f: Family) -> &'static str {
    match f {
        Family::Image => "image-x-generic-symbolic",
        Family::Audio => "audio-x-generic-symbolic",
        Family::Video => "video-x-generic-symbolic",
        Family::Document => "x-office-document-symbolic",
        Family::Table => "x-office-spreadsheet-symbolic",
    }
}

fn add_patterns(filter: &gtk::FileFilter, f: Format) {
    let exts: Vec<&str> = match f {
        Format::Jpeg => vec!["jpg", "jpeg"],
        Format::Tiff => vec!["tif", "tiff"],
        Format::Heic => vec!["heic", "heif"],
        Format::Markdown => vec!["md", "markdown"],
        Format::Html => vec!["html", "htm"],
        Format::Csv => vec!["csv", "tsv"],
        other => vec![other.extension()],
    };
    for e in exts {
        filter.add_suffix(e);
    }
}

fn success_text(s: &State, downloads: &std::path::Path) -> (String, String) {
    match s.outputs.as_slice() {
        [one] => {
            let size = std::fs::metadata(&one.output).map(|m| m.len()).unwrap_or(0);
            let folder = one.output.parent().unwrap_or(downloads);
            let place = if one.is_folder || size == 0 {
                model::saved_in(folder, Some(downloads))
            } else {
                format!(
                    "{} · {}",
                    model::saved_in(folder, Some(downloads)),
                    model::human_size(size)
                )
            };
            (model::file_name(&one.output), place)
        }
        many => {
            let folder = s.folder.clone().unwrap_or_else(|| downloads.to_path_buf());
            (
                format!("{} files converted", many.len()),
                model::saved_in(&folder, Some(downloads)),
            )
        }
    }
}

fn error_text(s: &State) -> (String, String) {
    match s.failures.first() {
        Some((text, _)) => {
            let (t, b) = text.split_once('\n').unwrap_or((text.as_str(), ""));
            (t.to_owned(), b.to_owned())
        }
        None => ("Couldn't convert".into(), String::new()),
    }
}
