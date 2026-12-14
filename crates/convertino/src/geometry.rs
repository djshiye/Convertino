//! Ring geometry in logical pixels at 1x (design spec 5.1), scaled by the
//! text scaling factor. Angles are radians, 0 at 12 o'clock, clockwise.

use std::f32::consts::TAU;

/// Ring surface radius.
pub const RING_R: f32 = 202.0;
/// Inner radius of the wedge band.
pub const INNER_R: f32 = 82.0;
/// Outer radius of the wedge band.
pub const OUTER_R: f32 = 178.0;
/// Radius of the key numbers on the rim.
pub const RIM_R: f32 = 190.0;
/// Hub radius.
pub const HUB_R: f32 = 72.0;
/// Gap between wedges.
pub const GAP: f32 = 4.0;
/// Space kept between the ring's parts and the screen edge.
pub const EDGE: f32 = 12.0;

/// A point at `angle` and `radius` from the centre, in screen coordinates
/// (y grows downwards).
pub fn polar(angle: f32, radius: f32) -> (f32, f32) {
    (radius * angle.sin(), -radius * angle.cos())
}

/// Angle of a point relative to the centre, in `0..TAU`.
pub fn angle_of(dx: f32, dy: f32) -> f32 {
    let a = dx.atan2(-dy);
    if a < 0.0 { a + TAU } else { a }
}

/// Angular inset at `radius` that leaves a straight gap of `gap / 2` on
/// each side of a wedge edge.
pub fn edge_inset(radius: f32, gap: f32) -> f32 {
    ((gap / 2.0) / radius).clamp(-1.0, 1.0).asin()
}

/// How far past the rim a release (a drop, or press-flick-release) still
/// selects a wedge (design spec 6.5). Clicks get no margin.
pub const RELEASE_MARGIN: f32 = 64.0;

/// Compass angle in degrees (0 at 12 o'clock, clockwise) and radius of a
/// point relative to the centre.
pub fn compass(dx: f32, dy: f32) -> (f32, f32) {
    (angle_of(dx, dy).to_degrees(), (dx * dx + dy * dy).sqrt())
}

/// Whether radius `r` (unscaled) selects a wedge: outside the hub and
/// inside the rim, or up to `RELEASE_MARGIN` past it for a release. The
/// 4 px drawn gaps are split between neighbours, so there are no dead
/// pixels (spec 6.5).
pub fn in_band(r: f32, release: bool) -> bool {
    let outer = if release {
        RING_R + RELEASE_MARGIN
    } else {
        RING_R
    };
    r > HUB_R && r <= outer
}

/// Keeps the ring fully on screen,
/// `EDGE` pixels inside a `width` x `height` area. Falls back to the middle
/// when the area is too small.
pub fn clamp_center(x: f32, y: f32, width: f32, height: f32, scale: f32) -> (f32, f32) {
    let half = RING_R * scale + EDGE;
    let cx = if width < 2.0 * half {
        width / 2.0
    } else {
        x.clamp(half, width - half)
    };
    let cy = if height < 2.0 * half {
        height / 2.0
    } else {
        y.clamp(half, height - half)
    };
    (cx, cy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_wedge_is_at_twelve_and_clockwise() {
        let (x, y) = polar(90f32.to_radians(), 100.0);
        assert!(
            (x - 100.0).abs() < 1e-3 && y.abs() < 1e-3,
            "90 degrees is at 3 o'clock"
        );
    }

    /// Spec 14 item 20: radius rules for clicks and releases.
    #[test]
    fn band_rules() {
        let (a, r) = compass(0.0, -130.0);
        assert!(a.abs() < 1e-3 && (r - 130.0).abs() < 1e-3);
        let (a, _) = compass(130.0, 0.0);
        assert!((a - 90.0).abs() < 1e-3);
        assert!(!in_band(40.0, false), "the hub selects nothing");
        assert!(in_band(195.0, false), "the rim belongs to the wedge");
        assert!(!in_band(250.0, false), "a click at 250 dismisses");
        assert!(in_band(250.0, true), "a release at 250 selects");
        assert!(!in_band(270.0, true));
    }

    #[test]
    fn min_target_size_holds_at_eight_wedges() {
        let width = TAU * INNER_R / 8.0 - GAP;
        assert!(width >= 44.0, "{width}");
        const { assert!(OUTER_R - INNER_R >= 96.0) };
    }

    #[test]
    fn ring_stays_on_screen() {
        let (cx, cy) = clamp_center(5.0, 5.0, 1920.0, 1080.0, 1.0);
        assert_eq!((cx, cy), (RING_R + EDGE, RING_R + EDGE));
        let (cx, cy) = clamp_center(1919.0, 1079.0, 1920.0, 1080.0, 1.25);
        assert!(cx + RING_R * 1.25 <= 1920.0 - EDGE + 0.01);
        assert!(cy + RING_R * 1.25 <= 1080.0 - EDGE + 0.01);
        assert_eq!(clamp_center(10.0, 10.0, 300.0, 300.0, 1.0), (150.0, 150.0));
    }
}
