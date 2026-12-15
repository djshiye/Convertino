//! The hub's file preview: the picture with softly rounded corners and a
//! hairline edge, so a white page or photo still reads on the light hub
//! (design spec 5.6).

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

/// Corner radius of the preview, in logical px.
pub const RADIUS: f32 = 6.0;
/// Opacity of the hairline edge, as a share of the text colour.
pub const EDGE_ALPHA: f32 = 0.14;

/// The corner radius for a preview drawn `w` × `h`: [`RADIUS`], but never
/// more than a quarter of the shorter side, so a thin strip stays a strip.
pub fn radius(w: f32, h: f32) -> f32 {
    RADIUS.min(w.min(h) / 4.0).max(0.0)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Thumb {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub edge: Cell<Option<gdk::RGBA>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Thumb {
        const NAME: &'static str = "ConvertinoThumb";
        type Type = super::Thumb;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Thumb {}

    impl PaintableImpl for Thumb {
        fn intrinsic_width(&self) -> i32 {
            self.texture.borrow().as_ref().map_or(0, |t| t.width())
        }

        fn intrinsic_height(&self) -> i32 {
            self.texture.borrow().as_ref().map_or(0, |t| t.height())
        }

        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::STATIC_SIZE
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let Some(texture) = self.texture.borrow().clone() else {
                return;
            };
            let Some(snapshot) = snapshot.downcast_ref::<gtk::Snapshot>() else {
                return;
            };
            let (w, h) = (width as f32, height as f32);
            let rect = graphene::Rect::new(0.0, 0.0, w, h);
            let r = radius(w, h);
            let corner = graphene::Size::new(r, r);
            let rounded = gsk::RoundedRect::new(rect, corner, corner, corner, corner);
            snapshot.push_rounded_clip(&rounded);
            // Same drawing (and filter) as a plain GtkImage, as before.
            snapshot.append_texture(&texture, &rect);
            snapshot.pop();
            if let Some(edge) = self.edge.get() {
                let c = gdk::RGBA::new(edge.red(), edge.green(), edge.blue(), EDGE_ALPHA);
                snapshot.append_border(&rounded, &[1.0; 4], &[c; 4]);
            }
        }
    }
}

glib::wrapper! {
    /// A preview picture with rounded corners and a hairline edge.
    pub struct Thumb(ObjectSubclass<imp::Thumb>) @implements gdk::Paintable;
}

impl Thumb {
    /// A preview of `texture`, edged faintly in `edge` (the text colour).
    pub fn new(texture: &gdk::Texture, edge: gdk::RGBA) -> Self {
        let t: Self = glib::Object::new();
        t.imp().texture.replace(Some(texture.clone()));
        t.imp().edge.set(Some(edge));
        t
    }

    /// Changes the edge colour, for a theme switch while it shows.
    pub fn set_edge(&self, edge: gdk::RGBA) {
        self.imp().edge.set(Some(edge));
        self.invalidate_contents();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_soft_but_never_swallow_a_thin_picture() {
        assert_eq!(radius(56.0, 56.0), RADIUS);
        assert_eq!(radius(56.0, 12.0), 3.0);
        assert_eq!(radius(0.0, 40.0), 0.0);
    }
}
