//! The ring's centre: drop target, file summary, progress and result.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::geometry::HUB_R;

/// What the hub draws behind its labels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum HubMode {
    /// Dashed accent circle: "Choose a file".
    #[default]
    Idle,
    /// Accent ring and tint: "Release to convert".
    DragOver,
    /// Unsupported file being dragged: error tint.
    DragRefused,
    /// Plain: a loaded file.
    File,
    /// Progress ring; `None` spins.
    Progress(Option<f32>),
    /// Success tint.
    Success,
    /// Error tint.
    Error,
}

/// Colours the hub draws with, taken from the theme.
#[derive(Debug, Clone, Copy)]
pub struct HubColors {
    /// Accent background (drop ring, progress).
    pub accent: gdk::RGBA,
    /// Success.
    pub success: gdk::RGBA,
    /// Error.
    pub error: gdk::RGBA,
    /// Text colour, used faintly for the progress track.
    pub fg: gdk::RGBA,
    /// High contrast only: a 1 px edge round the hub, so a plain hub still
    /// reads against the ring surface (spec 5.4).
    pub outline: Option<gdk::RGBA>,
}

impl Default for HubColors {
    fn default() -> Self {
        HubColors {
            accent: gdk::RGBA::BLUE,
            success: gdk::RGBA::GREEN,
            error: gdk::RGBA::RED,
            fg: gdk::RGBA::BLACK,
            outline: None,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Hub {
        pub mode: Cell<HubMode>,
        pub scale: Cell<f32>,
        pub colors: Cell<HubColors>,
        pub spin: Cell<f32>,
        /// How much of the success check is drawn, 0 to 1.
        pub check: Cell<f32>,
        pub check_anim: RefCell<Option<adw::TimedAnimation>>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        pub content: RefCell<Option<gtk::Box>>,
        pub icon: RefCell<Option<gtk::Image>>,
        pub title: RefCell<Option<gtk::Label>>,
        pub subtitle: RefCell<Option<gtk::Label>>,
        pub on_activate: RefCell<Option<Box<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Hub {
        const NAME: &'static str = "ConvertinoHub";
        type Type = super::Hub;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("hub");
        }
    }

    impl ObjectImpl for Hub {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.scale.set(1.0);
            obj.set_focusable(true);
            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.set_can_target(false);
            content.set_valign(gtk::Align::Center);
            let icon = gtk::Image::new();
            icon.set_pixel_size(32);
            icon.add_css_class("hub-icon");
            let title = gtk::Label::new(None);
            title.add_css_class("hub-title");
            title.set_justify(gtk::Justification::Center);
            title.set_wrap(true);
            title.set_max_width_chars(12);
            let subtitle = gtk::Label::new(None);
            subtitle.add_css_class("hub-subtitle");
            subtitle.set_justify(gtk::Justification::Center);
            subtitle.set_wrap(true);
            subtitle.set_max_width_chars(14);
            content.append(&icon);
            content.append(&title);
            content.append(&subtitle);
            content.set_parent(&*obj);

            let click = gtk::GestureClick::new();
            click.connect_released(glib::clone!(
                #[weak]
                obj,
                move |g, _, x, y| {
                    if obj.contains(x, y) {
                        g.set_state(gtk::EventSequenceState::Claimed);
                        obj.activate_hub();
                    }
                }
            ));
            obj.add_controller(click);

            self.content.replace(Some(content));
            self.icon.replace(Some(icon));
            self.title.replace(Some(title));
            self.subtitle.replace(Some(subtitle));
        }

        fn dispose(&self) {
            if let Some(c) = self.content.take() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Hub {
        fn measure(&self, _o: gtk::Orientation, _for: i32) -> (i32, i32, i32, i32) {
            let side = (2.0 * HUB_R * self.scale.get()).ceil() as i32;
            (side, side, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if let Some(c) = self.content.borrow().as_ref() {
                let inner = (width as f32 * 0.78) as i32;
                let (_, nat_h, _, _) = c.measure(gtk::Orientation::Vertical, inner);
                let h = nat_h.min(height);
                let t = gsk::Transform::new().translate(&graphene::Point::new(
                    ((width - inner) / 2) as f32,
                    ((height - h) / 2) as f32,
                ));
                c.allocate(inner, h, -1, Some(t));
            }
        }

        fn contains(&self, x: f64, y: f64) -> bool {
            let obj = self.obj();
            let dx = x - f64::from(obj.width()) / 2.0;
            let dy = y - f64::from(obj.height()) / 2.0;
            (dx * dx + dy * dy).sqrt() <= f64::from(HUB_R * self.scale.get())
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let s = self.scale.get();
            let c = graphene::Point::new(obj.width() as f32 / 2.0, obj.height() as f32 / 2.0);
            let r = HUB_R * s;
            let col = self.colors.get();
            let circle = |radius: f32| {
                let b = gsk::PathBuilder::new();
                b.add_circle(&c, radius);
                b.to_path()
            };
            snapshot.append_fill(&circle(r), gsk::FillRule::Winding, &obj.color());
            let tint = |base: gdk::RGBA, alpha: f32| {
                gdk::RGBA::new(base.red(), base.green(), base.blue(), alpha)
            };
            match self.mode.get() {
                HubMode::Idle => {
                    let stroke = gsk::Stroke::new(2.0 * s);
                    stroke.set_dash(&[6.0 * s, 5.0 * s]);
                    snapshot.append_stroke(&circle(r - 6.0 * s), &stroke, &col.accent);
                }
                HubMode::DragOver => {
                    snapshot.append_fill(
                        &circle(r),
                        gsk::FillRule::Winding,
                        &tint(col.accent, 0.14),
                    );
                    snapshot.append_stroke(
                        &circle(r - 6.0 * s),
                        &gsk::Stroke::new(3.0 * s),
                        &col.accent,
                    );
                }
                HubMode::DragRefused => {
                    snapshot.append_fill(
                        &circle(r),
                        gsk::FillRule::Winding,
                        &tint(col.error, 0.10),
                    );
                    snapshot.append_stroke(
                        &circle(r - 6.0 * s),
                        &gsk::Stroke::new(3.0 * s),
                        &col.error,
                    );
                }
                HubMode::File => {}
                HubMode::Progress(p) => {
                    let ring_r = r - 6.0 * s;
                    let width = 6.0 * s;
                    snapshot.append_stroke(
                        &circle(ring_r),
                        &gsk::Stroke::new(width),
                        &tint(col.fg, 0.14),
                    );
                    let (start, sweep) = match p {
                        Some(p) => (0.0, p.clamp(0.0, 1.0) * std::f32::consts::TAU),
                        None => (self.spin.get(), std::f32::consts::FRAC_PI_2),
                    };
                    if sweep > 0.001 {
                        let b = gsk::PathBuilder::new();
                        let pt = |a: f32| (c.x() + ring_r * a.sin(), c.y() - ring_r * a.cos());
                        let (x0, y0) = pt(start);
                        b.move_to(x0, y0);
                        if sweep >= std::f32::consts::TAU - 0.001 {
                            b.add_circle(&c, ring_r);
                        } else {
                            let (x1, y1) = pt(start + sweep);
                            b.svg_arc_to(
                                ring_r,
                                ring_r,
                                0.0,
                                sweep > std::f32::consts::PI,
                                true,
                                x1,
                                y1,
                            );
                        }
                        let stroke = gsk::Stroke::new(width);
                        stroke.set_line_cap(gsk::LineCap::Round);
                        snapshot.append_stroke(&b.to_path(), &stroke, &col.accent);
                    }
                }
                HubMode::Success | HubMode::Error => {
                    // The hub stays plain; the result sits on a small
                    // tinted disc behind the icon (mockups 06 and 07).
                    let mark = self
                        .icon
                        .borrow()
                        .as_ref()
                        .and_then(|i| i.compute_bounds(&*obj))
                        .map_or(c, |b| b.center());
                    let disc = |radius: f32| {
                        let b = gsk::PathBuilder::new();
                        b.add_circle(&mark, radius);
                        b.to_path()
                    };
                    let success = self.mode.get() == HubMode::Success;
                    let (base, alpha) = if success {
                        (col.success, 0.14)
                    } else {
                        (col.error, 0.10)
                    };
                    snapshot.append_fill(
                        &disc(MARK_R * s),
                        gsk::FillRule::Winding,
                        &tint(base, alpha),
                    );
                    if success {
                        append_check(snapshot, &mark, s, self.check.get(), &col.success);
                    }
                }
            }
            // The progress track already marks the hub's edge; an outline
            // beside it would read as a double ring.
            if let Some(edge) = col
                .outline
                .filter(|_| !matches!(self.mode.get(), HubMode::Progress(_)))
            {
                snapshot.append_stroke(&circle(r - 0.5 * s), &gsk::Stroke::new(s), &edge);
            }
            if let Some(content) = self.content.borrow().as_ref() {
                obj.snapshot_child(content, snapshot);
            }
        }
    }
}

/// Radius of the tinted disc behind the success and error marks.
pub const MARK_R: f32 = 20.0;
/// Size of the success and error icons.
const MARK_ICON: i32 = 20;

/// The success check's corners, relative to its centre, at 1x.
const CHECK: [(f32, f32); 3] = [(-6.0, 0.5), (-2.0, 4.5), (6.5, -4.5)];

/// The check's length at 1x, for the draw-in.
pub fn check_length() -> f32 {
    CHECK
        .iter()
        .zip(CHECK.iter().skip(1))
        .map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1))
        .sum()
}

/// Draws the first `t` (0 to 1) of the success check around `at`.
fn append_check(snapshot: &gtk::Snapshot, at: &graphene::Point, s: f32, t: f32, color: &gdk::RGBA) {
    if t <= 0.01 {
        return;
    }
    let b = gsk::PathBuilder::new();
    for (n, (x, y)) in CHECK.iter().enumerate() {
        let (x, y) = (at.x() + x * s, at.y() + y * s);
        if n == 0 {
            b.move_to(x, y)
        } else {
            b.line_to(x, y)
        }
    }
    let stroke = gsk::Stroke::new(2.5 * s);
    stroke.set_line_cap(gsk::LineCap::Round);
    stroke.set_line_join(gsk::LineJoin::Round);
    if t < 1.0 {
        let len = check_length() * s;
        stroke.set_dash(&[len * t, len]);
    }
    snapshot.append_stroke(&b.to_path(), &stroke, color);
}

glib::wrapper! {
    /// The ring's centre. See the module documentation.
    pub struct Hub(ObjectSubclass<imp::Hub>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Hub {
    fn default() -> Self {
        glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Button)
            .build()
    }
}

impl Hub {
    /// Sets the size factor.
    pub fn set_scale(&self, s: f32) {
        self.imp().scale.set(s);
        self.queue_resize();
    }

    /// Sets the theme colours.
    pub fn set_colors(&self, c: HubColors) {
        let imp = self.imp();
        imp.colors.set(c);
        if let Some(i) = imp.icon.borrow().as_ref()
            && let Some(t) = i.paintable().and_downcast::<crate::thumb::Thumb>()
        {
            t.set_edge(c.fg);
        }
        self.queue_draw();
    }

    /// Sets what is drawn behind the labels. A spinning progress ring
    /// animates only while animations are enabled.
    pub fn set_mode(&self, mode: HubMode) {
        let imp = self.imp();
        let was = imp.mode.replace(mode);
        if mode == HubMode::Success && was != HubMode::Success {
            // The check draws in over 200 ms (spec 5.7); AdwAnimation
            // jumps straight to the end under Reduce Animation.
            imp.check.set(0.0);
            let target = adw::CallbackAnimationTarget::new(glib::clone!(
                #[weak(rename_to = hub)]
                self,
                move |v| {
                    hub.imp().check.set(v as f32);
                    hub.queue_draw();
                }
            ));
            let anim = adw::TimedAnimation::new(self, 0.0, 1.0, 200, target);
            anim.set_easing(adw::Easing::EaseOutCubic);
            adw::prelude::AnimationExt::play(&anim);
            imp.check_anim.replace(Some(anim));
        } else if mode != HubMode::Success
            && let Some(a) = imp.check_anim.take()
        {
            adw::prelude::AnimationExt::skip(&a);
        }
        let spinning =
            matches!(mode, HubMode::Progress(None)) && self.settings().is_gtk_enable_animations();
        if spinning && imp.tick.borrow().is_none() {
            let id = self.add_tick_callback(|hub, clock| {
                let t = clock.frame_time() as f64 / 1_000_000.0;
                hub.imp()
                    .spin
                    .set(((t * 4.0) % std::f64::consts::TAU) as f32);
                hub.queue_draw();
                glib::ControlFlow::Continue
            });
            imp.tick.replace(Some(id));
        } else if !spinning && let Some(id) = imp.tick.take() {
            id.remove();
        }
        for (class, on) in [
            ("success", mode == HubMode::Success),
            (
                "error",
                matches!(mode, HubMode::Error | HubMode::DragRefused),
            ),
            ("refused", mode == HubMode::DragRefused),
            ("accent", matches!(mode, HubMode::Idle | HubMode::DragOver)),
        ] {
            if on {
                self.add_css_class(class);
            } else {
                self.remove_css_class(class);
            }
        }
        self.queue_draw();
    }

    /// Sets the icon, title and subtitle. Empty strings hide a line.
    pub fn set_text(&self, icon: Option<&str>, title: &str, subtitle: &str) {
        let imp = self.imp();
        if let Some(i) = imp.icon.borrow().as_ref() {
            i.set_icon_name(icon);
            i.set_visible(icon.is_some());
        }
        if let Some(i) = imp.icon.borrow().as_ref() {
            // Success and error marks are small, on a tinted disc. The
            // check itself is drawn by the hub, so its icon only holds
            // the place (and names it for screen readers).
            let mode = imp.mode.get();
            let mark = matches!(mode, HubMode::Success | HubMode::Error);
            i.set_pixel_size(if mark { MARK_ICON } else { 32 });
            i.set_margin_top(if mark { 10 } else { 0 });
            i.set_margin_bottom(if mark { 10 } else { 0 });
            i.set_opacity(if mode == HubMode::Success { 0.0 } else { 1.0 });
        }
        if let Some(l) = imp.title.borrow().as_ref() {
            l.set_wrap(true);
            l.set_label(title);
            l.set_visible(!title.is_empty());
        }
        if let Some(l) = imp.subtitle.borrow().as_ref() {
            l.set_label(subtitle);
            l.set_visible(!subtitle.is_empty());
        }
        self.queue_resize();
    }

    /// Shows a file name as the title on one line, middle-ellipsised by
    /// measured width so the last 12 characters (with the extension) stay
    /// (spec 7.2). The fit is the hub's chord at the title line, less 16 px
    /// on each side.
    /// Returns the title as shown.
    pub fn set_file_title(&self, name: &str) -> String {
        let imp = self.imp();
        let Some(l) = imp.title.borrow().clone() else {
            return name.to_owned();
        };
        let s = imp.scale.get().max(1.0);
        // The title sits just below the centre; measure the chord there.
        let r = HUB_R * s;
        let y = 8.0 * s;
        let max = (2.0 * (r * r - y * y).max(0.0).sqrt() - 32.0 * s).max(40.0);
        let width = |t: &str| l.create_pango_layout(Some(t)).pixel_size().0 as f32;
        let fitted = crate::model::fit_middle(name, max, width);
        l.set_wrap(false);
        l.set_label(&fitted);
        l.set_visible(true);
        self.queue_resize();
        fitted
    }

    /// Shows a preview picture instead of the icon, cross-fading in 120 ms
    /// (instant with Reduce Animation). `None` keeps or restores the icon.
    pub fn set_preview(&self, texture: Option<&gtk::gdk::Texture>) {
        let imp = self.imp();
        let Some(i) = imp.icon.borrow().clone() else {
            return;
        };
        match texture {
            Some(t) => {
                let thumb = crate::thumb::Thumb::new(t, imp.colors.get().fg);
                i.set_paintable(Some(&thumb));
                i.set_pixel_size(56);
                i.set_visible(true);
                i.set_opacity(0.0);
                let target = adw::PropertyAnimationTarget::new(&i, "opacity");
                let anim = adw::TimedAnimation::new(&i, 0.0, 1.0, 120, target);
                anim.set_easing(adw::Easing::EaseOutCubic);
                adw::prelude::AnimationExt::play(&anim);
            }
            None => {
                i.set_pixel_size(32);
                i.set_opacity(1.0);
            }
        }
        self.queue_resize();
    }

    /// Runs `f` when the hub is clicked or activated by keyboard.
    pub fn connect_activate<F: Fn() + 'static>(&self, f: F) {
        self.imp().on_activate.replace(Some(Box::new(f)));
    }

    /// Activates the hub as if clicked.
    pub fn activate_hub(&self) {
        if let Some(f) = self.imp().on_activate.borrow().as_ref() {
            f();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn check_length_spans_both_strokes() {
        // (-6, 0.5) to (-2, 4.5) is 4√2; (-2, 4.5) to (6.5, -4.5) is √153.25.
        let want = 4.0 * 2f32.sqrt() + 153.25f32.sqrt();
        assert!((super::check_length() - want).abs() < 1e-4);
    }
}
