//! Input: keys, pointer selection, drag and drop, paste and the chooser.

#[allow(clippy::wildcard_imports)]
use super::*;
use crate::geometry;

/// Movement that turns a click into a flick, in logical pixels.
const FLICK_PX: f64 = 12.0;

impl Ring {
    pub(super) fn wire(&self) {
        let st = &self.0.stage;
        st.hub().connect_activate(self.with(|r| r.hub_activated()));
        for set in st.wedge_sets() {
            for (i, w) in set.iter().enumerate() {
                w.connect_activate(self.with(move |r| r.wedge_activated(i)));
            }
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
        // After that, pointer motion lights the wedge under it, with
        // magnetism (spec 6.5).
        let motion = gtk::EventControllerMotion::new();
        let weak = self.weak();
        let track = move |x: f64, y: f64| {
            let Some(i) = weak.upgrade() else { return };
            if !i.stage.has_pointer() {
                i.stage.set_pointer(Some((x as f32, y as f32)));
            }
            let r = Ring(i);
            if r.0.state.borrow().press.is_none() {
                let (a, rad) = r.0.stage.compass_at(x, y);
                let lit = r.pick(a, rad, false);
                r.light(lit);
            }
        };
        let t2 = track.clone();
        motion.connect_enter(move |_, x, y| track(x, y));
        motion.connect_motion(move |_, x, y| t2(x, y));
        let weak = self.weak();
        motion.connect_leave(move |_| {
            if let Some(i) = weak.upgrade() {
                Ring(i).light(None);
            }
        });
        st.add_controller(motion);

        // A click on a wedge picks it; a click on the transparent area
        // dismisses, in every state.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let weak = self.weak();
        click.connect_pressed(move |g, _, x, y| {
            let Some(i) = weak.upgrade() else { return };
            let r = Ring(i);
            r.note_device(g.current_event_device());
            r.clear_paste_note();
            r.0.state.borrow_mut().arrow_run = None;
            if g.current_button() != gdk::BUTTON_PRIMARY && g.current_button() != 0 {
                return;
            }
            if r.0.stage.on_ring(x, y) {
                r.0.state.borrow_mut().press = Some((x, y));
            } else {
                g.set_state(gtk::EventSequenceState::Claimed);
                r.hide();
            }
        });
        let weak = self.weak();
        click.connect_released(move |_, _, x, y| {
            let Some(i) = weak.upgrade() else { return };
            let r = Ring(i);
            let Some((px, py)) = r.0.state.borrow_mut().press.take() else {
                return;
            };
            if (x - px).hypot(y - py) >= FLICK_PX {
                return;
            }
            let (a, rad) = r.0.stage.compass_at(x, y);
            if let Some(idx) = r.pick(a, rad, false) {
                r.wedge_activated(idx);
            }
        });
        st.add_controller(click);

        // Press-flick-release: press on the ring, move out along a
        // direction, release up to 64 px past the rim (spec 6.5).
        let flick = gtk::GestureDrag::new();
        let weak = self.weak();
        flick.connect_drag_update(move |g, dx, dy| {
            let Some(i) = weak.upgrade() else { return };
            let Some((sx, sy)) = g.start_point() else {
                return;
            };
            let r = Ring(i);
            if r.0.state.borrow().press.is_none() {
                return;
            }
            let (a, rad) = r.0.stage.compass_at(sx + dx, sy + dy);
            let lit = r.pick(a, rad, true);
            r.light(lit);
        });
        let weak = self.weak();
        flick.connect_drag_end(move |g, dx, dy| {
            let Some(i) = weak.upgrade() else { return };
            let Some((sx, sy)) = g.start_point() else {
                return;
            };
            let r = Ring(i);
            if dx.hypot(dy) < FLICK_PX {
                return;
            }
            if r.0.state.borrow_mut().press.take().is_none() {
                return;
            }
            let (a, rad) = r.0.stage.compass_at(sx + dx, sy + dy);
            match r.pick(a, rad, true) {
                Some(idx) => r.wedge_activated(idx),
                None => r.light(None),
            }
        });
        st.add_controller(flick);

        // Drops anywhere on the window load the files; a drop on a format
        // wedge converts at once (spec 6.3, E1).
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        drop.set_preload(true);
        let weak = self.weak();
        // The ring is placed from the first drag motion, not from `enter`:
        // on GNOME 51 a drag that is already under way when the ring maps
        // enters at (0, 0), and the real position follows one motion later.
        drop.connect_enter(move |_, _, _| {
            let Some(i) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            let r = Ring(i);
            if r.phase_is(|p| matches!(p, Phase::Converting { .. })) {
                return gdk::DragAction::empty();
            }
            let prev = r.phase();
            {
                let mut s = r.0.state.borrow_mut();
                s.before_drag = Some(prev);
                s.hover = Hover::Unknown;
                s.hover_serial += 1;
                s.lit = None;
            }
            r.set_phase(Phase::DragOver);
            r.announce("Convertino. Release on a format to convert.", false);
            gdk::DragAction::COPY
        });
        let weak = self.weak();
        drop.connect_value_notify(move |d| {
            let Some(i) = weak.upgrade() else { return };
            let paths: Vec<PathBuf> = d
                .value()
                .and_then(|v| v.get::<gdk::FileList>().ok())
                .map(|l| l.files().iter().filter_map(|f| f.path()).collect())
                .unwrap_or_default();
            if !paths.is_empty() {
                Ring(i).sniff(paths);
            }
        });
        let weak = self.weak();
        drop.connect_motion(move |_, x, y| {
            let Some(i) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            if !i.stage.has_pointer() {
                i.stage.set_pointer(Some((x as f32, y as f32)));
            }
            let r = Ring(i);
            let (a, rad) = r.0.stage.compass_at(x, y);
            let lit = r.pick(a, rad, true);
            r.light(lit);
            gdk::DragAction::COPY
        });
        let weak = self.weak();
        drop.connect_leave(move |_| {
            if let Some(i) = weak.upgrade() {
                let r = Ring(i);
                let prev = {
                    let mut s = r.0.state.borrow_mut();
                    s.lit = None;
                    s.before_drag.take()
                };
                if let (Some(prev), true) = (prev, r.phase_is(|p| *p == Phase::DragOver)) {
                    r.set_phase(prev);
                }
            }
        });
        let weak = self.weak();
        drop.connect_drop(move |_, value, x, y| {
            let Some(i) = weak.upgrade() else {
                return false;
            };
            let r = Ring(i);
            let pending = {
                let s = r.0.state.borrow();
                match &s.hover {
                    Hover::Targets { shown, .. } => {
                        let (a, rad) = r.0.stage.compass_at(x, y);
                        let lit = s.lit.or_else(|| {
                            geometry::in_band(rad, true)
                                .then(|| slots::magnet(shown, None, a))
                                .flatten()
                        });
                        lit.and_then(|n| shown.get(n)).map(|s| s.slot.format)
                    }
                    _ => None,
                }
            };
            {
                let mut s = r.0.state.borrow_mut();
                s.before_drag = None;
                s.pending = pending;
                s.hover = Hover::Unknown;
                s.lit = None;
            }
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
                    Ring(i).sync_theme();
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
                Ring(i).sync_theme();
            }
        });
    }

    pub(super) fn key(&self, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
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
        let arrow = match key {
            gdk::Key::Up | gdk::Key::KP_Up => Some(Arrow::Up),
            gdk::Key::Right | gdk::Key::KP_Right => Some(Arrow::Right),
            gdk::Key::Down | gdk::Key::KP_Down => Some(Arrow::Down),
            gdk::Key::Left | gdk::Key::KP_Left => Some(Arrow::Left),
            _ => None,
        };
        let run = std::mem::replace(&mut self.0.state.borrow_mut().arrow_run, arrow);
        if let Some(n) = key
            .to_unicode()
            .and_then(|c| c.to_digit(10))
            .filter(|n| (1..=8).contains(n))
        {
            match phase {
                Phase::Idle => {
                    if let Some(fam) = FAMILIES.get(n as usize - 1) {
                        self.choose(Some(fam.formats));
                    }
                }
                Phase::Menu => self.number_pressed(n as u8),
                _ => return Proceed,
            }
            return Stop;
        }
        let ring_keys = matches!(phase, Phase::Menu | Phase::Idle);
        if arrow.is_some() || matches!(key, gdk::Key::Home | gdk::Key::End | gdk::Key::Tab) {
            // Keyboard use: show the focus ring (GTK's focus-visible rule).
            self.0.window.set_focus_visible(true);
        }
        // The wedges that take focus, clockwise from 12 o'clock.
        let wedges: Vec<(usize, f32)> = self
            .0
            .stage
            .wedges()
            .iter()
            .take(self.0.stage.wedge_count())
            .enumerate()
            .filter(|(_, w)| w.is_focusable() && !w.is_notch())
            .map(|(n, w)| (n, w.sector().label))
            .collect();
        let focused = self.focused_wedge();
        let focus = |pos: Option<usize>| {
            if let Some(w) = pos
                .and_then(|p| wedges.get(p))
                .and_then(|(n, _)| self.0.stage.wedges().get(*n).cloned())
            {
                w.grab_focus();
            }
            Stop
        };
        if let (Some(dir), true) = (arrow, ring_keys) {
            // Spec 6.1: the first press jumps to the wedge nearest the
            // arrow's direction; repeats step around the ring.
            let angles: Vec<f32> = wedges.iter().map(|(_, a)| *a).collect();
            let at = focused.and_then(|f| wedges.iter().position(|(n, _)| *n == f));
            return focus(slots::arrow(&angles, at, dir, run != Some(dir)));
        }
        match key {
            gdk::Key::Home if ring_keys => focus(Some(0)),
            gdk::Key::End if ring_keys => focus(wedges.len().checked_sub(1)),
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

    /// A number key in the Menu: each slot keeps its key whether or not
    /// it is offered, so a missing format's key explains itself.
    pub(super) fn number_pressed(&self, n: u8) {
        let found = {
            let s = self.0.state.borrow();
            s.shown
                .iter()
                .position(|x| x.slot.key == n)
                .and_then(|i| s.shown.get(i).map(|x| (i, x.offered, x.slot.format)))
        };
        match found {
            Some((i, true, _)) => self.wedge_activated(i),
            Some((_, false, f)) => {
                self.announce(
                    &format!("{} isn't available for this file.", f.label()),
                    true,
                );
                if self.0.window.settings().is_gtk_enable_animations() {
                    self.0.stage.shake_hub();
                }
            }
            None => {}
        }
    }

    pub(super) fn focused_wedge(&self) -> Option<usize> {
        self.0.stage.wedges().iter().position(|w| w.has_focus())
    }

    pub(super) fn hub_activated(&self) {
        if matches!(self.phase(), Phase::Idle | Phase::Menu) {
            self.choose(None);
        }
    }

    pub(super) fn wedge_activated(&self, index: usize) {
        match self.phase() {
            Phase::Idle => {
                if let Some(fam) = FAMILIES.get(index) {
                    self.choose(Some(fam.formats));
                }
            }
            Phase::Menu => {
                let target = self
                    .0
                    .state
                    .borrow()
                    .shown
                    .get(index)
                    .filter(|s| s.offered)
                    .map(|s| s.slot.format);
                if let Some(t) = target {
                    self.convert(t);
                }
            }
            _ => {}
        }
    }

    pub(super) fn paste(&self) {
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
    pub(super) fn paste_note(&self) {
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

    pub(super) fn clear_paste_note(&self) {
        let was = std::mem::take(&mut self.0.state.borrow_mut().paste_note);
        if was {
            self.render();
        }
    }

    pub(super) fn choose(&self, formats: Option<&'static [Format]>) {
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
}

pub(super) fn add_patterns(filter: &gtk::FileFilter, f: Format) {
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
