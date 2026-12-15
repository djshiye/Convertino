//! One wedge of the ring: a real, focusable widget whose shape is its
//! sector, so focus and screen readers follow it. Pointer hover and clicks
//! are handled by the ring as a whole (selection by direction with
//! magnetism, design spec 6.5), which tells each wedge whether it is lit.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::geometry::{self, GAP, INNER_R, OUTER_R, RIM_R, RING_R};

/// Colours a wedge needs that are not its own CSS colour.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// Focus ring line.
    pub fg: gdk::RGBA,
    /// Ring surface, used for the focus ring's halo.
    pub surface: gdk::RGBA,
    /// Outline in high contrast.
    pub border: gdk::RGBA,
    /// High contrast is on (spec 5.4).
    pub high_contrast: bool,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            fg: gdk::RGBA::BLACK,
            surface: gdk::RGBA::WHITE,
            border: gdk::RGBA::BLACK,
            high_contrast: false,
        }
    }
}

/// Where a wedge sits, in compass degrees (0 at 12 o'clock, clockwise).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sector {
    /// Start of the sector.
    pub start: f32,
    /// End of the sector, greater than `start`.
    pub end: f32,
    /// Where the label and key number sit: the slot's own compass angle,
    /// so a format's label never moves between inputs (spec 9.8).
    pub label: f32,
}

impl Default for Sector {
    fn default() -> Self {
        Sector {
            start: -22.5,
            end: 22.5,
            label: 0.0,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Wedge {
        pub sector: Cell<Sector>,
        pub scale: Cell<f32>,
        pub palette: Cell<Palette>,
        /// 0 to 1 while fanning out (spec 5.7); 1 at rest.
        pub reveal: Cell<f32>,
        pub notch: Cell<bool>,
        /// The fill on screen, easing toward the CSS colour (spec 5.7).
        pub fill: crate::fill::FillEase,
        pub content: RefCell<Option<gtk::Box>>,
        pub icon: RefCell<Option<gtk::Image>>,
        pub name: RefCell<Option<gtk::Label>>,
        pub hint: RefCell<Option<gtk::Label>>,
        pub rim: RefCell<Option<gtk::Label>>,
        /// False when Large Text leaves no room for the second line.
        pub hint_fits: Cell<bool>,
        /// Touch input: every wedge shows its second line (spec 4, 03).
        pub hint_always: Cell<bool>,
        pub on_activate: RefCell<Option<Box<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Wedge {
        const NAME: &'static str = "ConvertinoWedge";
        type Type = super::Wedge;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("wedge");
        }
    }

    impl ObjectImpl for Wedge {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.scale.set(1.0);
            self.reveal.set(1.0);
            self.hint_fits.set(true);
            obj.connect_unmap(|w| w.imp().fill.reset());
            obj.set_focusable(true);
            obj.set_overflow(gtk::Overflow::Visible);

            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.set_can_target(false);
            let icon = gtk::Image::new();
            icon.set_pixel_size(20);
            icon.set_visible(false);
            let name = gtk::Label::new(None);
            name.add_css_class("wedge-name");
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.set_max_width_chars(9);
            let hint = gtk::Label::new(None);
            hint.set_visible(false);
            hint.add_css_class("wedge-hint");
            hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
            hint.set_max_width_chars(14);
            content.append(&icon);
            content.append(&name);
            content.append(&hint);
            content.set_parent(&*obj);

            let rim = gtk::Label::new(None);
            rim.add_css_class("rim-number");
            rim.set_can_target(false);
            rim.set_parent(&*obj);

            // The second line shows only on the lit or keyboard-selected
            // wedge (spec 1.7), so follow focus changes too.
            obj.connect_state_flags_changed(|w, _| w.refresh_hint());

            self.content.replace(Some(content));
            self.icon.replace(Some(icon));
            self.name.replace(Some(name));
            self.hint.replace(Some(hint));
            self.rim.replace(Some(rim));
        }

        fn dispose(&self) {
            if let Some(c) = self.content.take() {
                c.unparent();
            }
            if let Some(r) = self.rim.take() {
                r.unparent();
            }
        }
    }

    impl WidgetImpl for Wedge {
        fn measure(&self, _o: gtk::Orientation, _for: i32) -> (i32, i32, i32, i32) {
            let side = (2.0 * RING_R * self.scale.get()).ceil() as i32;
            (side, side, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let s = self.scale.get();
            let sec = self.sector.get();
            let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
            let half = ((sec.end - sec.start) / 2.0).to_radians();
            let label = sec.label.to_radians();
            let place = |w: &gtk::Widget, radius: f32| {
                let (_, nat) = w.preferred_size();
                let (dx, dy) = geometry::polar(label, radius * s);
                let max_w =
                    (2.0 * radius * s * half.min(std::f32::consts::FRAC_PI_2).sin()).max(40.0 * s);
                let w_px = (nat.width() as f32).min(max_w).max(1.0);
                let h_px = nat.height() as f32;
                let t = gsk::Transform::new().translate(&graphene::Point::new(
                    (cx + dx - w_px / 2.0).round(),
                    (cy + dy - h_px / 2.0).round(),
                ));
                w.allocate(w_px as i32, h_px as i32, -1, Some(t));
            };
            if let Some(c) = self.content.borrow().as_ref() {
                place(c.upcast_ref(), (INNER_R + OUTER_R) / 2.0);
            }
            if let Some(r) = self.rim.borrow().as_ref() {
                place(r.upcast_ref(), RIM_R);
            }
        }

        /// The angle rule of spec 6.5: the whole sector from the hub to the
        /// rim, gaps split between neighbours, so there are no dead pixels.
        fn contains(&self, x: f64, y: f64) -> bool {
            let obj = self.obj();
            let s = self.scale.get();
            let dx = (x as f32 - obj.width() as f32 / 2.0) / s;
            let dy = (y as f32 - obj.height() as f32 / 2.0) / s;
            let (a, r) = geometry::compass(dx, dy);
            let sec = self.sector.get();
            geometry::in_band(r, false) && crate::slots::within(a, sec.start, sec.end, 0.0)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let reveal = self.reveal.get();
            if reveal <= 0.0 {
                return;
            }
            let fan = reveal < 1.0;
            if fan {
                // Grow from the hub while fading in (spec 5.7).
                let (cx, cy) = (obj.width() as f32 / 2.0, obj.height() as f32 / 2.0);
                let k = 0.82 + 0.18 * reveal;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(cx, cy));
                snapshot.scale(k, k);
                snapshot.translate(&graphene::Point::new(-cx, -cy));
                snapshot.push_opacity(f64::from(reveal));
            }
            let path = self.path();
            let fill = self.fill.paint(obj.upcast_ref(), obj.color());
            snapshot.append_fill(&path, gsk::FillRule::Winding, &fill);
            let pal = self.palette.get();
            let s = self.scale.get();
            // The same state flag CSS uses for :focus-visible, so the fill
            // and the ring always agree.
            if draws_focus_ring(
                obj.state_flags().contains(gtk::StateFlags::FOCUS_VISIBLE),
                obj.has_css_class("faded"),
            ) {
                // A 2 px line with a 2 px halo on each side, readable on a
                // filled accent wedge and on a plain one (spec 5.2).
                snapshot.append_stroke(&path, &gsk::Stroke::new(6.0 * s), &pal.surface);
                snapshot.append_stroke(&path, &gsk::Stroke::new(2.0 * s), &pal.fg);
            }
            if !self.notch.get() {
                if let Some(c) = self.content.borrow().as_ref() {
                    obj.snapshot_child(c, snapshot);
                }
                if let Some(r) = self.rim.borrow().as_ref() {
                    obj.snapshot_child(r, snapshot);
                }
            }
            if fan {
                snapshot.pop();
                snapshot.restore();
            }
        }
    }

    impl Wedge {
        /// The drawn wedge outline, with straight gaps to its neighbours.
        pub fn path(&self) -> gsk::Path {
            let obj = self.obj();
            let s = self.scale.get();
            let (cx, cy) = (obj.width() as f32 / 2.0, obj.height() as f32 / 2.0);
            let (ri, ro) = (INNER_R * s, OUTER_R * s);
            let sec = self.sector.get();
            let (a0, a1) = (sec.start.to_radians(), sec.end.to_radians());
            let b = gsk::PathBuilder::new();
            let (io, ii) = (
                geometry::edge_inset(ro, GAP * s),
                geometry::edge_inset(ri, GAP * s),
            );
            let pt = |a: f32, r: f32| {
                let (x, y) = geometry::polar(a, r);
                (cx + x, cy + y)
            };
            let large = (a1 - a0) > std::f32::consts::PI;
            let (x, y) = pt(a0 + io, ro);
            b.move_to(x, y);
            let (x, y) = pt(a1 - io, ro);
            b.svg_arc_to(ro, ro, 0.0, large, true, x, y);
            let (x, y) = pt(a1 - ii, ri);
            b.line_to(x, y);
            let (x, y) = pt(a0 + ii, ri);
            b.svg_arc_to(ri, ri, 0.0, large, false, x, y);
            b.close();
            b.to_path()
        }
    }
}

glib::wrapper! {
    /// A ring wedge. See the module documentation.
    pub struct Wedge(ObjectSubclass<imp::Wedge>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// Whether a wedge draws the keyboard focus ring. A faded wedge (another
/// one is converting) never does, even if it still holds focus from
/// before the number key was pressed: only the chosen wedge looks chosen.
pub fn draws_focus_ring(focus_visible: bool, faded: bool) -> bool {
    focus_visible && !faded
}

impl Wedge {
    /// A wedge with the given accessible role (menu item or button).
    pub fn new(role: gtk::AccessibleRole) -> Self {
        glib::Object::builder()
            .property("accessible-role", role)
            .build()
    }

    /// Sets the wedge's sector and the size factor.
    pub fn set_sector(&self, sector: Sector, scale: f32) {
        let imp = self.imp();
        imp.sector.set(sector);
        imp.scale.set(scale);
        self.queue_resize();
    }

    /// Sets the size factor (Large Text).
    pub fn set_scale(&self, scale: f32) {
        self.imp().scale.set(scale);
        self.queue_resize();
    }

    /// The wedge's sector.
    pub fn sector(&self) -> Sector {
        self.imp().sector.get()
    }

    /// Makes this slot a notch (spec 5.1): drawn at 32%, no label, no
    /// number, never focused or selected, and hidden from screen readers.
    pub fn set_notch(&self, notch: bool) {
        self.imp().notch.set(notch);
        if notch {
            self.add_css_class("notch");
        } else {
            self.remove_css_class("notch");
        }
        self.set_focusable(!notch);
        self.set_can_target(!notch);
        self.queue_draw();
    }

    /// Whether this slot is a notch.
    pub fn is_notch(&self) -> bool {
        self.imp().notch.get()
    }

    /// Fan-out progress, 0 to 1 (spec 5.7). Input works at any value.
    pub fn set_reveal(&self, r: f32) {
        self.imp().reveal.set(r.clamp(0.0, 1.0));
        self.queue_draw();
    }

    /// Sets the colours used for the focus ring and high contrast.
    pub fn set_palette(&self, p: Palette) {
        self.imp().palette.set(p);
        self.queue_draw();
    }

    /// Sets the format name, hint line, optional icon and rim number.
    pub fn set_content(&self, name: &str, hint: &str, icon: Option<&str>, number: Option<usize>) {
        let imp = self.imp();
        if let Some(l) = imp.name.borrow().as_ref() {
            l.set_label(name);
        }
        if let Some(l) = imp.hint.borrow().as_ref() {
            l.set_label(hint);
        }
        if let Some(i) = imp.icon.borrow().as_ref() {
            i.set_icon_name(icon);
            i.set_visible(icon.is_some());
        }
        if let Some(r) = imp.rim.borrow().as_ref() {
            r.set_label(&number.map(|n| n.to_string()).unwrap_or_default());
            r.set_visible(number.is_some());
        }
        self.refresh_hint();
        self.queue_resize();
    }

    /// Hides the second line when it does not fit (Large Text, spec 5.4),
    /// even on the selected wedge.
    pub fn set_hint_fits(&self, fits: bool) {
        self.imp().hint_fits.set(fits);
        self.refresh_hint();
    }

    /// Shows the second line on every wedge (last input was touch).
    pub fn set_hint_always(&self, always: bool) {
        self.imp().hint_always.set(always);
        self.refresh_hint();
    }

    /// Lights the wedge as the pointer's selection (or clears it).
    pub fn set_lit(&self, lit: bool) {
        if lit == self.has_css_class("hover") {
            return;
        }
        if lit {
            self.add_css_class("hover");
        } else {
            self.remove_css_class("hover");
        }
        self.refresh_hint();
    }

    /// Shows the second line only on a lit, keyboard-selected or active
    /// wedge, or on every wedge after touch input.
    pub fn refresh_hint(&self) {
        let imp = self.imp();
        let Some(l) = imp.hint.borrow().clone() else {
            return;
        };
        let selected = imp.hint_always.get()
            || self.has_css_class("hover")
            || self.has_css_class("active")
            || self.state_flags().contains(gtk::StateFlags::FOCUS_VISIBLE);
        let show = imp.hint_fits.get() && selected && !l.label().is_empty();
        if l.is_visible() != show {
            l.set_visible(show);
            self.queue_allocate();
        }
    }

    /// Sets the accessible name and the key that activates the wedge.
    pub fn set_accessible_role_label(&self, name: &str, key: &str) {
        self.update_property(&[
            gtk::accessible::Property::Label(name),
            gtk::accessible::Property::KeyShortcuts(key),
        ]);
    }

    /// Runs `f` when the wedge is activated.
    pub fn connect_activate<F: Fn() + 'static>(&self, f: F) {
        self.imp().on_activate.replace(Some(Box::new(f)));
    }

    /// Activates the wedge. A notch does nothing.
    pub fn activate_wedge(&self) {
        if !self.is_sensitive() || self.is_notch() {
            return;
        }
        if let Some(f) = self.imp().on_activate.borrow().as_ref() {
            f();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_wedge_still_in_play_draws_the_focus_ring() {
        assert!(super::draws_focus_ring(true, false));
        assert!(!super::draws_focus_ring(true, true));
        assert!(!super::draws_focus_ring(false, false));
    }
}
