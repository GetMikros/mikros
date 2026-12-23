//! The shape of a window (MIKSPEC-0074.R56): its frame with rounded corners.
//! This module works out the distance of a point from the shape, from the
//! geometry of the rounded rectangle and not from rendered pixels, for the
//! test whether a point is inside it for input and for the resize area at a
//! corner.

use super::windows::Window;
use super::{Rect, Server};

/// The radius of a window that is not fullscreen, in logical pixels,
/// whether it holds a slot, is maximized or neither, and of the fill of a gap
/// between the slots.
pub const RADIUS: i32 = 10;

/// How far outside the shape a point still counts as inside it for input, in
/// logical pixels.
pub const REACH: f64 = 2.0;

/// How far outside and how far inside the arc of a corner the resize area
/// reaches (MIKSPEC-0074.R56).
pub const BAND_OUTSIDE: f64 = 12.0;
pub const BAND_INSIDE: f64 = 6.0;

/// The radius of the shape of a window in this state (MIKSPEC-0074.R56).
pub fn radius_of(fullscreen: bool) -> i32 {
    if fullscreen { 0 } else { RADIUS }
}

/// A rounded rectangle: the frame of a window and the radius of its corners,
/// at most half of its shorter side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f64,
}

impl Shape {
    pub fn new(rect: Rect, radius: i32) -> Shape {
        let half = f64::from(rect.width.min(rect.height).max(0)) / 2.0;
        Shape {
            rect,
            radius: f64::from(radius.max(0)).min(half),
        }
    }

    /// The signed distance from the point `(x, y)` to the shape, in pixels,
    /// negative inside it.
    pub fn distance(&self, x: f64, y: f64) -> f64 {
        let r = self.rect;
        let (cx, cy) = (
            f64::from(r.x) + f64::from(r.width) / 2.0,
            f64::from(r.y) + f64::from(r.height) / 2.0,
        );
        let (qx, qy) = (
            (x - cx).abs() - (f64::from(r.width) / 2.0 - self.radius),
            (y - cy).abs() - (f64::from(r.height) / 2.0 - self.radius),
        );
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - self.radius
    }

    /// Whether a point is inside the shape for input: inside it, or at most
    /// 2 pixels outside (MIKSPEC-0074.R56).
    pub fn takes_input_at(&self, x: f64, y: f64) -> bool {
        self.distance(x, y) <= REACH
    }

    /// Whether the point lies at a rounded corner, where the shape is
    /// clipped: within the square of the corner's radius.
    fn corner_of(&self, x: f64, y: f64) -> Option<(bool, bool)> {
        if self.radius <= 0.0 {
            return None;
        }
        let r = self.rect;
        let left = x < f64::from(r.x) + self.radius;
        let right = x >= f64::from(r.x + r.width) - self.radius;
        let top = y < f64::from(r.y) + self.radius;
        let bottom = y >= f64::from(r.y + r.height) - self.radius;
        match ((left, right), (top, bottom)) {
            ((true, _), (true, _)) => Some((true, true)),
            ((true, _), (_, true)) => Some((true, false)),
            ((_, true), (true, _)) => Some((false, true)),
            ((_, true), (_, true)) => Some((false, false)),
            _ => None,
        }
    }

    /// Whether the point is in the resize area of a corner: at most 12 pixels
    /// outside the arc and at most 6 inside it, and then the corner's
    /// horizontal and vertical edges as (left, top), or none where the point
    /// is not at a corner (MIKSPEC-0074.R56).
    pub fn corner_band_at(&self, x: f64, y: f64) -> Option<(bool, bool)> {
        let corner = self.corner_of(x, y)?;
        let d = self.distance(x, y);
        (-BAND_INSIDE..=BAND_OUTSIDE).contains(&d).then_some(corner)
    }

    /// Whether the point lies at a rounded corner, clipped away: outside the
    /// shape by more than the reach and inside the corner's square.
    pub fn clipped_corner_at(&self, x: f64, y: f64) -> bool {
        self.corner_of(x, y).is_some() && self.distance(x, y) > REACH
    }
}

impl Server {
    /// Whether the window is fullscreen.
    pub(super) fn is_fullscreen(&self, window: &Window) -> bool {
        self.surfaces
            .get(&window.surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.fullscreen)
    }

    /// The shape of a window: its frame with the radius of its state
    /// (MIKSPEC-0074.R56).
    pub(super) fn shape_of(&self, window: &Window) -> Shape {
        Shape::new(window.frame, radius_of(self.is_fullscreen(window)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(radius: i32) -> Shape {
        Shape::new(
            Rect {
                x: 100,
                y: 50,
                width: 400,
                height: 300,
            },
            radius,
        )
    }

    #[test]
    fn radii_follow_the_state_of_the_window() {
        // One radius in every state but fullscreen (MIKSPEC-0074.R56).
        assert_eq!(radius_of(false), 10);
        assert_eq!(radius_of(true), 0);
    }

    #[test]
    fn the_radius_is_at_most_half_of_the_shorter_side() {
        let capsule = Shape::new(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 20,
            },
            256,
        );
        assert_eq!(capsule.radius, 10.0);
        assert_eq!(shape(-4).radius, 0.0);
    }

    #[test]
    fn the_distance_is_zero_on_the_sides_and_the_arcs() {
        let s = shape(18);
        // The middle of the top edge, inside, and outside.
        assert_eq!(s.distance(300.0, 50.0), 0.0);
        assert_eq!(s.distance(300.0, 60.0), -10.0);
        assert_eq!(s.distance(300.0, 40.0), 10.0);
        // The corner of the frame is 18 * (sqrt(2) - 1) outside the arc.
        let corner = s.distance(100.0, 50.0);
        assert!(
            (corner - 18.0 * (2f64.sqrt() - 1.0)).abs() < 1e-9,
            "{corner}"
        );
        // A point of the arc at 45 degrees.
        let arc = 18.0 - 18.0 / 2f64.sqrt();
        assert!(s.distance(100.0 + arc, 50.0 + arc).abs() < 1e-9);
        // A radius of 0 is a rectangle.
        assert_eq!(shape(0).distance(100.0, 50.0), 0.0);
    }

    #[test]
    fn input_counts_two_pixels_outside_the_shape() {
        let s = shape(18);
        assert!(s.takes_input_at(300.0, 51.0));
        assert!(s.takes_input_at(300.0, 48.0));
        assert!(!s.takes_input_at(300.0, 47.9));
        // The corner of the frame lies outside the shape by 7.4 pixels.
        assert!(!s.takes_input_at(100.0, 50.0));
        assert!(s.takes_input_at(104.0, 54.0));
    }

    #[test]
    fn the_resize_area_of_a_corner_is_a_band_along_the_arc() {
        let s = shape(10);
        let arc = 10.0 - 10.0 / 2f64.sqrt();
        // On the arc, 12 pixels outside it and 6 inside it, on the diagonal.
        assert_eq!(
            s.corner_band_at(100.0 + arc, 50.0 + arc),
            Some((true, true))
        );
        let out = 12.0 / 2f64.sqrt() - 0.01;
        let inside = 6.0 / 2f64.sqrt() - 0.01;
        assert_eq!(
            s.corner_band_at(100.0 + arc - out, 50.0 + arc - out),
            Some((true, true))
        );
        assert_eq!(
            s.corner_band_at(100.0 + arc + inside, 50.0 + arc + inside),
            Some((true, true))
        );

        // Further out and further in it is not.
        let out = 12.5 / 2f64.sqrt();
        let inside = 6.5 / 2f64.sqrt();
        assert_eq!(s.corner_band_at(100.0 + arc - out, 50.0 + arc - out), None);
        assert_eq!(
            s.corner_band_at(100.0 + arc + inside, 50.0 + arc + inside),
            None
        );
        // The corner of the frame lies 4 pixels outside the arc.
        assert_eq!(s.corner_band_at(100.0, 50.0), Some((true, true)));
        assert_eq!(s.corner_band_at(110.0, 60.0), None);

        // The other corners name their own edges.
        assert_eq!(
            s.corner_band_at(500.0 - arc, 50.0 + arc),
            Some((false, true))
        );
        assert_eq!(
            s.corner_band_at(100.0 + arc, 350.0 - arc),
            Some((true, false))
        );
        assert_eq!(
            s.corner_band_at(500.0 - arc, 350.0 - arc),
            Some((false, false))
        );
        // Along a straight side there is no corner band.
        assert_eq!(s.corner_band_at(300.0, 50.0), None);
    }

    #[test]
    fn what_the_corner_clips_passes_to_what_lies_beneath() {
        let s = shape(10);
        assert!(s.clipped_corner_at(100.0, 50.0));
        assert!(!s.clipped_corner_at(110.0, 60.0));
        assert!(!s.clipped_corner_at(300.0, 50.0));
        assert!(!shape(0).clipped_corner_at(100.0, 50.0));
    }
}
