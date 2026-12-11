//! One wedge of the ring: a real, focusable widget whose shape is the
//! wedge itself, so hover, clicks, focus and screen readers all follow it.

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
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            fg: gdk::RGBA::BLACK,
            surface: gdk::RGBA::WHITE,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Wedge {
        pub index: Cell<usize>,
        pub count: Cell<usize>,
        pub scale: Cell<f32>,
        pub palette: Cell<Palette>,
        pub content: RefCell<Option<gtk::Box>>,
        pub icon: RefCell<Option<gtk::Image>>,
        pub name: RefCell<Option<gtk::Label>>,
        pub hint: RefCell<Option<gtk::Label>>,
        pub rim: RefCell<Option<gtk::Label>>,
        /// False when Large Text leaves no room for the second line.
        pub hint_fits: Cell<bool>,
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
            self.count.set(1);
            self.hint_fits.set(true);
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

            let click = gtk::GestureClick::new();
            click.connect_released(glib::clone!(
                #[weak]
                obj,
                move |g, _, x, y| {
                    if obj.contains(x, y) {
                        g.set_state(gtk::EventSequenceState::Claimed);
                        obj.activate_wedge();
                    }
                }
            ));
            obj.add_controller(click);

            let motion = gtk::EventControllerMotion::new();
            motion.connect_enter(glib::clone!(
                #[weak]
                obj,
                move |_, _, _| {
                    obj.add_css_class("hover");
                    obj.refresh_hint();
                }
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    obj.remove_css_class("hover");
                    obj.refresh_hint();
                }
            ));
            obj.add_controller(motion);
            // The second line shows only on the hovered or selected wedge
            // (design spec 1.7), so follow focus changes too.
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
            let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
            let mid = geometry::mid_angle(self.index.get(), self.count.get());
            let place = |w: &gtk::Widget, radius: f32| {
                let (_, nat) = w.preferred_size();
                let (dx, dy) = geometry::polar(mid, radius * s);
                let max_w = (2.0
                    * radius
                    * s
                    * (std::f32::consts::PI / self.count.get().max(2) as f32).sin())
                .max(40.0 * s);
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

        fn contains(&self, x: f64, y: f64) -> bool {
            let obj = self.obj();
            let s = self.scale.get();
            let dx = (x as f32 - obj.width() as f32 / 2.0) / s;
            let dy = (y as f32 - obj.height() as f32 / 2.0) / s;
            geometry::wedge_contains(dx, dy, self.index.get(), self.count.get())
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let path = self.path();
            snapshot.append_fill(&path, gsk::FillRule::Winding, &obj.color());
            // The same state flag CSS uses for :focus-visible, so the fill
            // and the ring always agree.
            if obj.state_flags().contains(gtk::StateFlags::FOCUS_VISIBLE) {
                // A 2 px line with a 2 px halo on each side, readable on a
                // filled accent wedge and on a plain one (design spec 5.2).
                let pal = self.palette.get();
                let s = self.scale.get();
                snapshot.append_stroke(&path, &gsk::Stroke::new(6.0 * s), &pal.surface);
                snapshot.append_stroke(&path, &gsk::Stroke::new(2.0 * s), &pal.fg);
            }
            if let Some(c) = self.content.borrow().as_ref() {
                obj.snapshot_child(c, snapshot);
            }
            if let Some(r) = self.rim.borrow().as_ref() {
                obj.snapshot_child(r, snapshot);
            }
        }
    }

    impl Wedge {
        /// The wedge outline, with straight gaps to its neighbours.
        pub fn path(&self) -> gsk::Path {
            let obj = self.obj();
            let s = self.scale.get();
            let (cx, cy) = (obj.width() as f32 / 2.0, obj.height() as f32 / 2.0);
            let (ri, ro) = (INNER_R * s, OUTER_R * s);
            let b = gsk::PathBuilder::new();
            if self.count.get() <= 1 {
                b.add_circle(&graphene::Point::new(cx, cy), ro);
                b.add_circle(&graphene::Point::new(cx, cy), ri);
                return b.to_path();
            }
            let (a0, a1) = geometry::sector(self.index.get(), self.count.get());
            let (io, ii) = (
                geometry::edge_inset(ro, GAP * s),
                geometry::edge_inset(ri, GAP * s),
            );
            let pt = |a: f32, r: f32| {
                let (x, y) = geometry::polar(a, r);
                (cx + x, cy + y)
            };
            let (x, y) = pt(a0 + io, ro);
            b.move_to(x, y);
            let (x, y) = pt(a1 - io, ro);
            b.svg_arc_to(ro, ro, 0.0, false, true, x, y);
            let (x, y) = pt(a1 - ii, ri);
            b.line_to(x, y);
            let (x, y) = pt(a0 + ii, ri);
            b.svg_arc_to(ri, ri, 0.0, false, false, x, y);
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

impl Wedge {
    /// A wedge with the given accessible role (menu item or button).
    pub fn new(role: gtk::AccessibleRole) -> Self {
        glib::Object::builder()
            .property("accessible-role", role)
            .build()
    }

    /// Sets the wedge's place in the ring and the size factor.
    pub fn set_slot(&self, index: usize, count: usize, scale: f32) {
        let imp = self.imp();
        imp.index.set(index);
        imp.count.set(count.max(1));
        imp.scale.set(scale);
        self.queue_resize();
    }

    /// Sets the colours used for the focus ring.
    pub fn set_palette(&self, p: Palette) {
        self.imp().palette.set(p);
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

    /// Hides the second line when it does not fit (Large Text, design
    /// spec 5.4), even on the selected wedge.
    pub fn set_hint_fits(&self, fits: bool) {
        self.imp().hint_fits.set(fits);
        self.refresh_hint();
    }

    /// Shows the second line only on a hovered, keyboard-selected or
    /// active wedge.
    pub fn refresh_hint(&self) {
        let imp = self.imp();
        let Some(l) = imp.hint.borrow().clone() else {
            return;
        };
        let selected = self.has_css_class("hover")
            || self.has_css_class("active")
            || self.state_flags().contains(gtk::StateFlags::FOCUS_VISIBLE);
        let show = imp.hint_fits.get() && selected && !l.label().is_empty();
        if l.is_visible() != show {
            l.set_visible(show);
            self.queue_allocate();
        }
    }

    /// Runs `f` when the wedge is clicked or activated from the keyboard.
    pub fn connect_activate<F: Fn() + 'static>(&self, f: F) {
        self.imp().on_activate.replace(Some(Box::new(f)));
    }

    /// Activates the wedge as if clicked.
    pub fn activate_wedge(&self) {
        if !self.is_sensitive() {
            return;
        }
        if let Some(f) = self.imp().on_activate.borrow().as_ref() {
            f();
        }
    }
}
