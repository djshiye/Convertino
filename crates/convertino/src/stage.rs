//! The full-window layer that holds the ring at the pointer: ring surface,
//! wedges, hub and the text panels. No other chrome (design spec 5.1).

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::geometry::{self, HUB_R, INNER_R, OUTER_R, RING_R};
use crate::hub::{Hub, HubColors};
use crate::wedge::{Palette, Sector, Wedge};
use convertino_core::plan::MAX_TARGETS;

/// Theme colours read from CSS, so dark mode, accent colours and high
/// contrast all come from libadwaita.
pub struct Swatches {
    surface: gtk::Widget,
    border: gtk::Widget,
    accent: gtk::Widget,
    success: gtk::Widget,
    error: gtk::Widget,
    fg: gtk::Widget,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Stage {
        pub scale: Cell<f32>,
        pub pointer: Cell<Option<(f32, f32)>>,
        pub count: Cell<usize>,
        pub sectors: RefCell<Vec<Sector>>,
        pub high_contrast: Cell<bool>,
        pub fan_anim: RefCell<Option<adw::TimedAnimation>>,
        /// Target wedges (Menu states): `menu-item` (spec 6.3).
        pub wedges: RefCell<Vec<Wedge>>,
        /// Family wedges (Idle): `button` (spec 6.3). GTK fixes a widget's
        /// role at construction, so each role has its own set.
        pub families: RefCell<Vec<Wedge>>,
        pub family_mode: Cell<bool>,
        pub hub: RefCell<Option<Hub>>,
        pub top: RefCell<Option<gtk::Box>>,
        pub bottom: RefCell<Option<gtk::Box>>,
        pub swatches: RefCell<Option<Swatches>>,
        pub center: Cell<(f32, f32)>,
        /// Horizontal hub offset for the "nothing to paste" shake.
        pub shake: Cell<f32>,
        pub shake_anim: RefCell<Option<adw::TimedAnimation>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stage {
        const NAME: &'static str = "ConvertinoStage";
        type Type = super::Stage;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("stage");
        }
    }

    impl ObjectImpl for Stage {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.scale.set(1.0);
            let swatch = |class: &str| {
                let w = gtk::Label::new(None);
                w.add_css_class(class);
                w.set_can_target(false);
                w.set_parent(&*obj);
                w.upcast::<gtk::Widget>()
            };
            self.swatches.replace(Some(Swatches {
                surface: swatch("swatch-surface"),
                border: swatch("swatch-border"),
                accent: swatch("swatch-accent"),
                success: swatch("swatch-success"),
                error: swatch("swatch-error"),
                fg: swatch("swatch-fg"),
            }));
            let pool = |role| -> Vec<Wedge> {
                (0..MAX_TARGETS)
                    .map(|_| {
                        let w = Wedge::new(role);
                        w.set_parent(&*obj);
                        w.set_visible(false);
                        w
                    })
                    .collect()
            };
            self.families.replace(pool(gtk::AccessibleRole::Button));
            self.wedges.replace(pool(gtk::AccessibleRole::MenuItem));
            let hub = Hub::default();
            hub.set_parent(&*obj);
            self.hub.replace(Some(hub));

            let panel = |class: &str| {
                let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
                b.add_css_class(class);
                b.set_parent(&*obj);
                b
            };
            self.top.replace(Some(panel("ring-top")));
            self.bottom.replace(Some(panel("ring-bottom")));
        }

        fn dispose(&self) {
            let obj = self.obj();
            while let Some(child) = obj.first_child() {
                child.unparent();
            }
        }
    }

    impl Stage {
        /// The wedge set in use.
        pub fn current(&self) -> Vec<Wedge> {
            if self.family_mode.get() {
                self.families.borrow().clone()
            } else {
                self.wedges.borrow().clone()
            }
        }

        /// The set not in use.
        pub fn other(&self) -> Vec<Wedge> {
            if self.family_mode.get() {
                self.wedges.borrow().clone()
            } else {
                self.families.borrow().clone()
            }
        }

        /// Every wedge of both sets.
        pub fn all(&self) -> Vec<Wedge> {
            let mut v = self.families.borrow().clone();
            v.extend(self.wedges.borrow().iter().cloned());
            v
        }
    }

    impl WidgetImpl for Stage {
        fn measure(&self, _o: gtk::Orientation, _for: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let s = self.scale.get();
            let (w, h) = (width as f32, height as f32);
            let (px, py) = self.pointer.get().unwrap_or((w / 2.0, h / 2.0));
            let (cx, cy) = geometry::clamp_center(px, py, w, h, s);
            self.center.set((cx, cy));
            let at = |x: f32, y: f32| {
                Some(gsk::Transform::new().translate(&graphene::Point::new(x.round(), y.round())))
            };

            if let Some(sw) = self.swatches.borrow().as_ref() {
                for wdg in [
                    &sw.surface,
                    &sw.border,
                    &sw.accent,
                    &sw.success,
                    &sw.error,
                    &sw.fg,
                ] {
                    wdg.allocate(0, 0, -1, None);
                }
            }
            let ring = 2.0 * RING_R * s;
            for wedge in self.all().iter().filter(|w| w.is_visible()) {
                wedge.allocate(
                    ring as i32,
                    ring as i32,
                    -1,
                    at(cx - ring / 2.0, cy - ring / 2.0),
                );
            }
            if let Some(hub) = self.hub.borrow().as_ref() {
                let d = 2.0 * HUB_R * s;
                let dx = self.shake.get() * s;
                hub.allocate(d as i32, d as i32, -1, at(cx - d / 2.0 + dx, cy - d / 2.0));
            }
            // Text panels sit in the band above and below the hub, as wide
            // as the ring allows at that height.
            let band = (INNER_R + OUTER_R) / 2.0;
            let chord = 2.0 * (OUTER_R * OUTER_R - band * band).max(0.0).sqrt() * s;
            for (panel, sign) in [(&self.top, -1.0f32), (&self.bottom, 1.0)] {
                if let Some(p) = panel.borrow().as_ref() {
                    let pw = (chord + 40.0 * s) as i32;
                    let (_, nat_h, _, _) = p.measure(gtk::Orientation::Vertical, pw);
                    let y = cy + sign * band * s - nat_h as f32 / 2.0;
                    let y = if sign < 0.0 {
                        y.min(cy - (HUB_R + 6.0) * s - nat_h as f32)
                    } else {
                        y.max(cy + (HUB_R + 6.0) * s)
                    };
                    p.allocate(pw, nat_h, -1, at(cx - pw as f32 / 2.0, y));
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let s = self.scale.get();
            let (cx, cy) = self.center.get();
            let r = RING_R * s;
            let (surface, border) = match self.swatches.borrow().as_ref() {
                Some(sw) => (sw.surface.color(), sw.border.color()),
                None => (gdk::RGBA::WHITE, gdk::RGBA::BLACK),
            };
            let bounds = graphene::Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
            let rounded = gsk::RoundedRect::from_rect(bounds, r);
            snapshot.append_outset_shadow(
                &rounded,
                &gdk::RGBA::new(0.0, 0.0, 0.0, 0.22),
                0.0,
                3.0 * s,
                0.0,
                14.0 * s,
            );
            let b = gsk::PathBuilder::new();
            b.add_circle(&graphene::Point::new(cx, cy), r);
            let circle = b.to_path();
            snapshot.append_fill(&circle, gsk::FillRule::Winding, &surface);
            snapshot.append_stroke(&circle, &gsk::Stroke::new(1.0), &border);
            // High contrast: the gaps become 2 px foreground lines (spec
            // 5.4), drawn under the wedges and panels.
            if self.high_contrast.get() {
                let fg = self
                    .swatches
                    .borrow()
                    .as_ref()
                    .map_or(gdk::RGBA::BLACK, |sw| sw.fg.color());
                let lines = gsk::PathBuilder::new();
                for sec in self.sectors.borrow().iter() {
                    let a = sec.start.to_radians();
                    let (x0, y0) = geometry::polar(a, INNER_R * s);
                    let (x1, y1) = geometry::polar(a, OUTER_R * s);
                    lines.move_to(cx + x0, cy + y0);
                    lines.line_to(cx + x1, cy + y1);
                }
                snapshot.append_stroke(&lines.to_path(), &gsk::Stroke::new(2.0 * s), &fg);
            }
            let mut child = obj.first_child();
            while let Some(c) = child {
                obj.snapshot_child(&c, snapshot);
                child = c.next_sibling();
            }
        }
    }
}

glib::wrapper! {
    /// The ring layer. See the module documentation.
    pub struct Stage(ObjectSubclass<imp::Stage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Stage {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Stage {
    /// Sets the size factor for Large Text.
    pub fn set_scale(&self, s: f32) {
        let imp = self.imp();
        imp.scale.set(s);
        if let Some(h) = imp.hub.borrow().as_ref() {
            h.set_scale(s);
        }
        for w in imp.all() {
            w.set_scale(s);
        }
        self.queue_resize();
    }

    /// Centres the ring on the pointer, or on the window when `None`.
    pub fn set_pointer(&self, p: Option<(f32, f32)>) {
        self.imp().pointer.set(p);
        self.queue_allocate();
    }

    /// The pointer position the ring is centred on, if any.
    pub fn pointer(&self) -> Option<(f32, f32)> {
        self.imp().pointer.get()
    }

    /// Whether a pointer position has been set since the last reset.
    pub fn has_pointer(&self) -> bool {
        self.imp().pointer.get().is_some()
    }

    /// Shows one wedge per sector (at most eight) and hides the rest.
    pub fn set_sectors(&self, sectors: &[Sector]) {
        let imp = self.imp();
        let n = sectors.len().min(MAX_TARGETS);
        imp.count.set(n);
        imp.sectors
            .replace(sectors.iter().take(n).copied().collect());
        let s = imp.scale.get();
        for w in imp.other().iter() {
            w.set_visible(false);
            w.set_notch(false);
        }
        for (i, w) in imp.current().iter().enumerate() {
            match sectors.get(i) {
                Some(sec) if i < n => {
                    w.set_sector(*sec, s);
                    w.set_visible(true);
                }
                _ => {
                    w.set_visible(false);
                    w.set_notch(false);
                }
            }
        }
        self.queue_allocate();
    }

    /// Fans the visible wedges out from the hub: 120 ms each, 4 ms apart
    /// clockwise (spec 5.7). Wedges take input from the first frame. With
    /// Reduce Animation on, they appear at once.
    pub fn fan_out(&self) {
        let wedges: Vec<Wedge> = self.wedges().into_iter().take(self.wedge_count()).collect();
        let animate = self.settings().is_gtk_enable_animations();
        if !animate {
            for w in &wedges {
                w.set_reveal(1.0);
            }
            return;
        }
        let n = wedges.len();
        let total = 120.0 + 4.0 * n.saturating_sub(1) as f64;
        let target = adw::CallbackAnimationTarget::new(move |t| {
            for (i, w) in wedges.iter().enumerate() {
                let p = ((t - 4.0 * i as f64) / 120.0).clamp(0.0, 1.0);
                // ease-out-cubic
                let e = 1.0 - (1.0 - p).powi(3);
                w.set_reveal(e as f32);
            }
        });
        let anim = adw::TimedAnimation::new(self, 0.0, total, total as u32, target);
        anim.set_easing(adw::Easing::Linear);
        adw::prelude::AnimationExt::play(&anim);
        self.imp().fan_anim.replace(Some(anim));
    }

    /// All wedge widgets, visible or not.
    pub fn wedges(&self) -> Vec<Wedge> {
        self.imp().current()
    }

    /// Both wedge sets, families first, for wiring signals once.
    pub fn wedge_sets(&self) -> [Vec<Wedge>; 2] {
        let imp = self.imp();
        [imp.families.borrow().clone(), imp.wedges.borrow().clone()]
    }

    /// Switches between the family wedges (Idle) and the target wedges.
    /// Call before `set_sectors`.
    pub fn set_family_mode(&self, on: bool) {
        self.imp().family_mode.set(on);
    }

    /// Number of wedges shown.
    pub fn wedge_count(&self) -> usize {
        self.imp().count.get()
    }

    /// The hub.
    pub fn hub(&self) -> Hub {
        self.imp().hub.borrow().clone().unwrap_or_default()
    }

    fn get<T: Clone + Default>(cell: &RefCell<Option<T>>) -> T {
        cell.borrow().clone().unwrap_or_default()
    }

    /// The panel above the hub.
    pub fn top(&self) -> gtk::Box {
        Self::get(&self.imp().top)
    }

    /// The panel below the hub.
    pub fn bottom(&self) -> gtk::Box {
        Self::get(&self.imp().bottom)
    }

    /// Shakes the hub sideways once, 360 ms, settling back to the centre.
    pub fn shake_hub(&self) {
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |t| {
            if let Some(st) = weak.upgrade() {
                let t = t as f32;
                st.imp()
                    .shake
                    .set((t * 6.0 * std::f32::consts::PI).sin() * 8.0 * (1.0 - t));
                st.queue_allocate();
            }
        });
        let anim = adw::TimedAnimation::new(self, 0.0, 1.0, 360, target);
        anim.set_easing(adw::Easing::Linear);
        adw::prelude::AnimationExt::play(&anim);
        self.imp().shake_anim.replace(Some(anim));
    }

    /// Compass angle (degrees) and unscaled radius of `(x, y)` relative to
    /// the ring's centre.
    pub fn compass_at(&self, x: f64, y: f64) -> (f32, f32) {
        let imp = self.imp();
        let (cx, cy) = imp.center.get();
        let s = imp.scale.get().max(0.01);
        let (a, r) = crate::geometry::compass(x as f32 - cx, y as f32 - cy);
        (a, r / s)
    }

    /// Whether `(x, y)` is on the ring or one of its parts, as opposed to
    /// the transparent area around it.
    pub fn on_ring(&self, x: f64, y: f64) -> bool {
        let imp = self.imp();
        let (cx, cy) = imp.center.get();
        let s = imp.scale.get();
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        if (dx * dx + dy * dy).sqrt() <= RING_R * s {
            return true;
        }
        let picked = self.pick(x, y, gtk::PickFlags::DEFAULT);
        picked.is_some_and(|w| &w != self.upcast_ref::<gtk::Widget>())
    }

    /// Pushes theme colours to the wedges and hub. Call after a theme change
    /// and before drawing.
    pub fn refresh_colors(&self) {
        let imp = self.imp();
        let Some(sw) = imp.swatches.borrow().as_ref().map(|sw| {
            (
                sw.surface.color(),
                sw.accent.color(),
                sw.success.color(),
                sw.error.color(),
                sw.fg.color(),
            )
        }) else {
            return;
        };
        let (surface, accent, success, error, fg) = sw;
        let border = imp
            .swatches
            .borrow()
            .as_ref()
            .map_or(fg, |sw| sw.border.color());
        let high_contrast = adw::StyleManager::default().is_high_contrast();
        imp.high_contrast.set(high_contrast);
        for w in imp.all() {
            w.set_palette(Palette {
                fg,
                surface,
                border,
                high_contrast,
            });
        }
        if let Some(h) = imp.hub.borrow().as_ref() {
            h.set_colors(HubColors {
                accent,
                success,
                error,
                fg,
                outline: high_contrast.then_some(border),
            });
        }
        self.queue_draw();
    }
}
