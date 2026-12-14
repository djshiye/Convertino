//! What a laid-out page holds: drawing operations in page coordinates
//! (points, origin at the top left, y growing down).

use super::text::Glyph;

/// A4 portrait, in points.
pub const A4_W: f32 = 595.28;
pub const A4_H: f32 = 841.89;
/// 20 mm.
pub const MARGIN: f32 = 56.69;
/// Link text colour.
pub const LINK_RGB: [f32; 3] = [0.05, 0.25, 0.72];
pub const BLACK: [f32; 3] = [0.0, 0.0, 0.0];

/// One thing to draw.
#[derive(Debug, Clone)]
pub enum Op {
    /// Glyphs along a baseline starting at `x`, `y`.
    Text { x: f32, y: f32, glyphs: Vec<Glyph> },
    /// A rectangle, filled and/or outlined.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<[f32; 3]>,
        stroke: Option<([f32; 3], f32)>,
    },
    /// Picture number `id` of the document, scaled to `w` by `h`.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        id: usize,
    },
    /// A clickable area opening link number `link`.
    Link {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        link: u32,
    },
}

/// One page.
#[derive(Debug, Clone)]
pub struct Page {
    pub w: f32,
    pub h: f32,
    /// Drawn first: backgrounds and rules behind text.
    pub back: Vec<Op>,
    pub ops: Vec<Op>,
}

impl Page {
    pub fn new(landscape: bool) -> Page {
        let (w, h) = if landscape {
            (A4_H, A4_W)
        } else {
            (A4_W, A4_H)
        };
        Page {
            w,
            h,
            back: Vec::new(),
            ops: Vec::new(),
        }
    }

    /// Whether nothing has been drawn.
    pub fn is_blank(&self) -> bool {
        self.back.is_empty() && self.ops.is_empty()
    }
}
