//! Eases a custom-drawn wedge's fill between its CSS colours (spec 5.7:
//! "Hover: fill change 80 ms").
//!
//! A wedge fills itself with its CSS `color`. A CSS transition on that
//! property doesn't work for such a widget: GTK restyles it on every step
//! but only repaints widgets that draw their own content when asked, so
//! the fill could stop at the transition's first frame (a chosen wedge
//! left grey, a faded one left blue). So style.css has no colour
//! transition, and the wedge eases its own fill instead: when the style's
//! colour changes, it animates from what is on screen to the new colour,
//! repainting only itself, only for those 80 ms.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

/// The fill change's length, in ms.
pub const EASE_MS: u32 = 80;

/// `from` mixed toward `to` by `t` (0 to 1), channel by channel.
pub fn mix(from: gdk::RGBA, to: gdk::RGBA, t: f32) -> gdk::RGBA {
    let t = t.clamp(0.0, 1.0);
    let m = |a: f32, b: f32| a + (b - a) * t;
    gdk::RGBA::new(
        m(from.red(), to.red()),
        m(from.green(), to.green()),
        m(from.blue(), to.blue()),
        m(from.alpha(), to.alpha()),
    )
}

/// One wedge's fill: what is on screen and where it is heading.
#[derive(Default)]
pub struct FillEase {
    from: Cell<Option<gdk::RGBA>>,
    to: Cell<Option<gdk::RGBA>>,
    t: Rc<Cell<f32>>,
    anim: RefCell<Option<adw::TimedAnimation>>,
}

impl FillEase {
    /// The colour to paint now, given the style's colour, and whether a new
    /// ease must start. The first paint (and the first after [`reset`])
    /// shows the style's colour at once.
    ///
    /// [`reset`]: FillEase::reset
    pub fn step(&self, style: gdk::RGBA) -> (gdk::RGBA, bool) {
        let t = self.t.get();
        match (self.from.get(), self.to.get()) {
            (Some(from), Some(to)) if to == style => (mix(from, to, t), false),
            (Some(from), Some(to)) => {
                let now = mix(from, to, t);
                self.from.set(Some(now));
                self.to.set(Some(style));
                self.t.set(0.0);
                (now, true)
            }
            _ => {
                self.from.set(Some(style));
                self.to.set(Some(style));
                self.t.set(1.0);
                (style, false)
            }
        }
    }

    /// Forgets the colour on screen, for when the wedge is hidden: the next
    /// paint shows its colour at once rather than easing from a stale one.
    pub fn reset(&self) {
        if let Some(a) = self.anim.take() {
            a.skip();
        }
        self.from.set(None);
        self.to.set(None);
    }

    /// The colour to paint `widget` with now. Starts the ease, after this
    /// frame, when the style's colour has changed. Under Reduce Animation
    /// the ease ends at once.
    pub fn paint(&self, widget: &gtk::Widget, style: gdk::RGBA) -> gdk::RGBA {
        let (now, start) = self.step(style);
        if start {
            if let Some(a) = self.anim.take() {
                a.pause();
            }
            let t = self.t.clone();
            let weak = widget.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |v| {
                t.set(v as f32);
                if let Some(w) = weak.upgrade() {
                    w.queue_draw();
                }
            });
            let anim = adw::TimedAnimation::new(widget, 0.0, 1.0, EASE_MS, target);
            anim.set_easing(adw::Easing::EaseOutCubic);
            let play = anim.clone();
            // Not from inside the snapshot: start on the next idle.
            glib::idle_add_local_once(move || play.play());
            self.anim.replace(Some(anim));
        }
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: f32) -> gdk::RGBA {
        gdk::RGBA::new(r, r, r, 1.0)
    }

    #[test]
    fn mix_is_linear_and_clamped() {
        assert_eq!(mix(rgb(0.0), rgb(1.0), 0.25), rgb(0.25));
        assert_eq!(mix(rgb(0.0), rgb(1.0), 2.0), rgb(1.0));
    }

    #[test]
    fn first_paint_is_immediate_then_changes_ease_from_the_screen() {
        let f = FillEase::default();
        assert_eq!(f.step(rgb(0.2)), (rgb(0.2), false), "first paint");
        assert_eq!(f.step(rgb(0.2)), (rgb(0.2), false), "no change, no ease");
        // The style turns to the accent: start from what is on screen.
        assert_eq!(f.step(rgb(1.0)), (rgb(0.2), true));
        f.t.set(0.5);
        assert_eq!(f.step(rgb(1.0)), (rgb(0.6), false), "half way");
        // Changing again mid-ease starts from the colour now shown.
        assert_eq!(f.step(rgb(0.0)), (rgb(0.6), true));
        f.t.set(1.0);
        assert_eq!(f.step(rgb(0.0)), (rgb(0.0), false), "ends on the style");
    }

    #[test]
    fn reset_shows_the_next_colour_at_once() {
        let f = FillEase::default();
        f.step(rgb(1.0));
        f.reset();
        assert_eq!(f.step(rgb(0.3)), (rgb(0.3), false));
    }
}
