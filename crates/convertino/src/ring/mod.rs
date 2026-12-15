//! The ring window and its behaviour: states, keyboard, drag and drop,
//! paste, the file chooser, conversions and results.

mod convert;
mod input;
mod pointer;
mod render;
mod results;
mod timing;

use std::cell::{Cell, RefCell};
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
use crate::slots::{self, Arrow, Shown};
use crate::stage::Stage;
use crate::wedge::Sector;
use timing::mark;

/// Messages from the conversion thread.
enum Msg {
    Progress {
        index: usize,
        fraction: f32,
    },
    Finished {
        index: usize,
        result: Result<Outcome, ConvertError>,
        /// Saved in Downloads because the original's folder can't be
        /// written (such as a Flatpak document-portal folder).
        moved: bool,
    },
    AllDone,
}

/// What a hovered drag holds (spec 4, state 02).
#[derive(Debug, Clone, Default)]
enum Hover {
    /// Not read yet, or can't be read during hover (spike S1).
    #[default]
    Unknown,
    /// A file Convertino can't convert.
    Unsupported,
    /// The file's target wedges.
    Targets { from: Format, shown: Vec<Shown> },
}

#[derive(Default)]
struct State {
    /// The slots shown for the loaded files, notches included; wedge `i`
    /// shows `shown[i]`.
    shown: Vec<Shown>,
    /// The hovered drag's contents.
    hover: Hover,
    /// The wedge the pointer has selected (with magnetism).
    lit: Option<usize>,
    /// The arrow of the current run of presses (spec 6.1).
    arrow_run: Option<Arrow>,
    /// The last input was a touchscreen: show every second line.
    touch: bool,
    /// Convert to this as soon as the dropped file is loaded (E1 release
    /// on a format).
    pending: Option<Format>,
    /// A pointer press inside the ring, for press-flick-release.
    press: Option<(f64, f64)>,
    phase: Option<Phase>,
    before_drag: Option<Phase>,
    files: Vec<Loaded>,
    targets: Vec<Target>,
    cancel: Option<CancelToken>,
    started: Option<Instant>,
    outputs: Vec<Outcome>,
    failures: Vec<(String, ConvertError)>,
    folder: Option<PathBuf>,
    /// Results of this run saved in Downloads instead of next to the original.
    moved: usize,
    /// Bumped on every load, so a slow detection of earlier files is ignored.
    load_epoch: u64,
    last_announced: Option<(u32, Instant)>,
    error_details: String,
    /// "Copy a file in Files first" is showing on the hub.
    paste_note: bool,
    /// The loaded file's thumbnail (spec 5.6), once the worker made it.
    preview: Option<gdk::Texture>,
    /// Stops the thumbnail job when the file changes or the ring closes.
    preview_cancel: Option<CancelToken>,
    /// Bumped on every new hover, so a slow sniff of an old drag is ignored.
    hover_serial: u64,
    /// When the current files were dropped or pasted (for timing).
    loaded_at: Option<Instant>,
    /// Waiting for the window to become active to announce the open.
    pending_announce: Option<glib::SignalHandlerId>,
    /// Bumped on every open and close, so a delayed fade-in of an earlier
    /// open never runs after the ring was closed again.
    fade_epoch: u64,
    /// Shell's open zoom is over (or there was none).
    zoom_settled: bool,
    /// The ring was placed from a position sent during Shell's zoom, which
    /// GNOME scales with the zoom (pointer motion, and GNOME 48 drags), so
    /// the first position after the zoom places the ring again if it is
    /// far off.
    placed_early: bool,
    /// This open has started its fade-in; until then every new pointer
    /// position moves the ring.
    revealed: bool,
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

/// How long GNOME Shell's window-open zoom needs to settle: at 90 ms its
/// ease-out-expo curve is 98.4% of the way, so what is left is a few pixels.
const SHELL_ZOOM_SETTLE: Duration = Duration::from_millis(90);

/// When to fade in anyway if the pointer position never arrives.
const PLACE_DEADLINE: Duration = Duration::from_millis(350);

/// When to fade in anyway if the window never becomes active.
const ACTIVE_FALLBACK: Duration = Duration::from_millis(300);

/// Opacity while Shell's zoom plays: 1% is under 3 levels of 255 on any
/// background, so nothing shows, but GTK still draws and GNOME maps it.
const INVISIBLE: f64 = 0.01;

/// Opacity of the ring's first visible frame when it opens: the 120 ms
/// ease-out fade one frame in.
const REVEAL_FROM: f64 = 0.35;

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
        // Learn what each installed converter can really do, off the UI
        // thread; clones of the engine share the result.
        let probe = ring.0.engine.clone();
        std::thread::spawn(move || {
            probe.probe_capabilities();
        });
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
        self.light(Some(i));
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_paste_note(&self) {
        self.paste_note();
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_focus_wedge(&self, i: usize) {
        self.light(None);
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

    /// Runs a real conversion of the loaded file to its first target, into
    /// `folder`, so the success state shows a real name and size.
    #[cfg(feature = "screenshots")]
    pub fn debug_convert(&self, folder: PathBuf) {
        let target = self.0.state.borrow().targets.first().map(|t| t.format);
        if let Some(t) = target {
            self.start(t, Some(folder), false);
        }
    }

    /// True while a conversion runs.
    pub fn is_busy(&self) -> bool {
        self.phase_is(|p| matches!(p, Phase::Converting { .. }))
    }

    /// True while the ring holds work the person hasn't seen: a running
    /// conversion, or a result that arrived while it was hidden.
    pub fn holds_work(&self) -> bool {
        self.phase_is(model::holds_work)
    }

    #[cfg(feature = "screenshots")]
    pub fn debug_error(&self) {
        let e = ConvertError::Damaged(Format::Heic);
        self.show_error(e.title(), e.body("holiday.heic"), e.details());
    }

    /// A hovered drag of the loaded file, pointer on wedge `lit`.
    #[cfg(feature = "screenshots")]
    pub fn debug_drag_over(&self, lit: Option<usize>) {
        let hover = {
            let s = self.0.state.borrow();
            s.files.first().map_or(Hover::Unknown, |f| Hover::Targets {
                from: f.format,
                shown: s.shown.clone(),
            })
        };
        self.0.state.borrow_mut().hover = hover;
        self.set_phase(Phase::DragOver);
        self.light(lit);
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
        mark("show");
        self.time_to_paint("open", Instant::now());
        let i = &self.0;
        // Preferences may have changed in another instance (GSettings).
        i.settings.replace(Settings::load());
        i.stage.set_pointer(None);
        // Key numbers stay hidden until the keyboard is used (spec 4, 04).
        i.window.remove_css_class("keys");
        let with_files = !files.is_empty();
        if with_files {
            self.load(files);
        } else if !self
            .phase_is(|p| matches!(p, Phase::Converting { .. } | Phase::Success | Phase::Error))
        {
            self.reset();
        }
        let fresh = !i.window.is_visible();
        if fresh {
            // Not 0: GTK draws nothing for a fully transparent window, so
            // GNOME would not map it (and start its zoom) until the fade.
            i.window.set_opacity(INVISIBLE);
        }
        i.window.maximize();
        i.window.present();
        self.fade_in(fresh);
        let st = self.phase();
        // With files, the "loaded" announcement follows instead.
        if st == Phase::Idle && !with_files {
            self.announce_when_active(
                "Convertino. Press Control V to paste a copied file, or Control O to choose one.",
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
        self.0.state.borrow_mut().fade_epoch += 1;
        self.fade(0.0, 100, true);
    }

    /// Fades the ring in (spec 6: opacity only, 120 ms). GNOME Shell zooms
    /// every newly mapped window in from its bottom edge (150 ms,
    /// ease-out-expo), which would fly the ring up from below the pointer
    /// (spike S8, recorded on GNOME 51). So a fresh window stays clear until
    /// that zoom has settled, and only our fade is seen, at the pointer.
    /// Wedges take input from the first frame either way.
    fn fade_in(&self, fresh: bool) {
        let epoch = {
            let mut s = self.0.state.borrow_mut();
            s.fade_epoch += 1;
            s.zoom_settled = !fresh;
            s.placed_early = false;
            s.revealed = !fresh;
            s.fade_epoch
        };
        if !fresh {
            self.fade(1.0, 120, false);
            return;
        }
        let deadline = Instant::now() + PLACE_DEADLINE;
        let animated = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
        if !animated {
            // No zoom to wait for; still wait for the pointer.
            self.fade_when_placed(epoch, deadline);
            return;
        }
        // Shell starts its zoom when it maps the window, and with the
        // activation token it focuses the window at that same moment. So
        // count from the window becoming active (a cold open can take a
        // while to get there), with a fallback if it never does.
        let started = Rc::new(Cell::new(false));
        let start = {
            let (ring, started) = (self.clone(), started.clone());
            move |after: Duration| {
                if started.replace(true) {
                    return;
                }
                let ring = ring.clone();
                glib::timeout_add_local_once(after, move || {
                    ring.fade_when_placed(epoch, deadline);
                });
            }
        };
        let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
        let id = self.0.window.connect_is_active_notify({
            let (start, handler) = (start.clone(), handler.clone());
            move |w| {
                if w.is_active() {
                    mark("active");
                    start(SHELL_ZOOM_SETTLE);
                    if let Some(h) = handler.take() {
                        w.disconnect(h);
                    }
                }
            }
        });
        handler.set(Some(id));
        let window = self.0.window.clone();
        glib::timeout_add_local_once(ACTIVE_FALLBACK, move || {
            start(Duration::ZERO);
            if let Some(h) = handler.take() {
                window.disconnect(h);
            }
        });
    }

    /// Fades in once the ring sits at the pointer. GNOME reports where a
    /// still pointer is only when Shell's open zoom ends; fading in before
    /// that would show the ring at the screen centre and then jump (seen on
    /// GNOME 51). So the fade starts the moment a position arrives (see
    /// `note_pointer`), or at `deadline`, e.g. when the pointer is on the
    /// top bar and never enters.
    fn fade_when_placed(&self, epoch: u64, deadline: Instant) {
        {
            let mut s = self.0.state.borrow_mut();
            if s.fade_epoch != epoch {
                return;
            }
            s.zoom_settled = true;
        }
        if self.0.stage.has_pointer() {
            self.reveal(epoch);
            return;
        }
        let this = self.clone();
        let wait = deadline.saturating_duration_since(Instant::now());
        glib::timeout_add_local_once(wait, move || this.reveal(epoch));
    }

    /// Starts this open's fade-in, once.
    pub(super) fn reveal(&self, epoch: u64) {
        {
            let mut s = self.0.state.borrow_mut();
            if s.fade_epoch != epoch || s.revealed {
                return;
            }
            s.revealed = true;
        }
        mark("fade");
        self.time_to_paint("reveal", Instant::now());
        // Start where the 120 ms ease-out would be after one frame, so the
        // first frame painted already shows the ring.
        self.0.window.set_opacity(REVEAL_FROM);
        self.fade(1.0, 104, false);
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
            s.shown.clear();
            s.lit = None;
            s.pending = None;
            s.preview = None;
            if let Some(t) = s.preview_cancel.take() {
                t.cancel();
            }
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

    /// Announces once the window is active. Said earlier, while GNOME is
    /// still mapping the window, Orca drops it (its object is not there yet).
    fn announce_when_active(&self, msg: &'static str) {
        let w = &self.0.window;
        // A previous open that never became active leaves no stale handler.
        if let Some(old) = self.0.state.borrow_mut().pending_announce.take() {
            w.disconnect(old);
        }
        if w.is_active() {
            self.announce(msg, false);
            return;
        }
        let weak = self.weak();
        let handler = w.connect_is_active_notify(move |w| {
            let Some(i) = weak.upgrade() else { return };
            if !w.is_active() {
                return;
            }
            if let Some(h) = i.state.borrow_mut().pending_announce.take() {
                w.disconnect(h);
            }
            Ring(i).announce(msg, false);
        });
        self.0.state.borrow_mut().pending_announce = Some(handler);
    }

    fn announce(&self, msg: &str, assertive: bool) {
        let p = if assertive {
            gtk::AccessibleAnnouncementPriority::High
        } else {
            gtk::AccessibleAnnouncementPriority::Medium
        };
        self.0.window.announce(msg, p);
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
