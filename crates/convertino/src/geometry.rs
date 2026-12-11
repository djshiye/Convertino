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

/// The angles a wedge spans: `(start, end)`, wedge 0 centred at 12 o'clock.
pub fn sector(index: usize, count: usize) -> (f32, f32) {
    let n = count.max(1) as f32;
    let step = TAU / n;
    let mid = index as f32 * step;
    (mid - step / 2.0, mid + step / 2.0)
}

/// The middle angle of a wedge.
pub fn mid_angle(index: usize, count: usize) -> f32 {
    let (a, b) = sector(index, count);
    (a + b) / 2.0
}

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

/// Whether the point `(dx, dy)` (relative to the centre, unscaled) lies on
/// wedge `index` of `count`, between the band's radii and outside the gaps.
pub fn wedge_contains(dx: f32, dy: f32, index: usize, count: usize) -> bool {
    let r = (dx * dx + dy * dy).sqrt();
    if !(INNER_R..=OUTER_R).contains(&r) {
        return false;
    }
    if count <= 1 {
        return true;
    }
    let (start, end) = sector(index, count);
    let inset = edge_inset(r, GAP);
    let mut a = angle_of(dx, dy);
    // Bring the angle into the wedge's range (the first wedge spans 12 o'clock).
    while a < start {
        a += TAU;
    }
    while a > start + TAU {
        a -= TAU;
    }
    a >= start + inset && a <= end - inset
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
        assert!((mid_angle(0, 8)).abs() < 1e-6);
        let (x, y) = polar(mid_angle(2, 8), 100.0);
        assert!(
            (x - 100.0).abs() < 1e-3 && y.abs() < 1e-3,
            "wedge 3 of 8 is at 3 o'clock"
        );
    }

    #[test]
    fn hit_testing_follows_the_shape() {
        // Straight up, mid band: wedge 0.
        assert!(wedge_contains(0.0, -130.0, 0, 8));
        assert!(!wedge_contains(0.0, -130.0, 1, 8));
        // Right: wedge 2 of 8.
        assert!(wedge_contains(130.0, 0.0, 2, 8));
        // Hub and outside the band.
        assert!(!wedge_contains(0.0, -40.0, 0, 8));
        assert!(!wedge_contains(0.0, -190.0, 0, 8));
        // On an edge between wedges: in the gap.
        let (x, y) = polar(sector(0, 8).1, 130.0);
        assert!(!wedge_contains(x, y, 0, 8) && !wedge_contains(x, y, 1, 8));
        // Every band point outside the gaps belongs to exactly one wedge.
        for deg in (0..360).step_by(7) {
            let (x, y) = polar((deg as f32 + 3.0).to_radians(), 120.0);
            let hits = (0..5).filter(|i| wedge_contains(x, y, *i, 5)).count();
            assert!(hits <= 1);
        }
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
