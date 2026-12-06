//! The dim of the wallpaper while a tile group, a maximized window or a
//! fullscreen window has the focus (MIKSPEC-0074.R48): whether it is wanted,
//! and the fade between not dimmed and dimmed.

use super::handles::{FADE, ease_out};
use super::{Server, SurfaceId};

/// How much black the wallpaper has over it when the dim is fully on, from 0
/// to 1: 20 percent (MIKSPEC-0074.R48).
pub const DIM_OPACITY: f32 = 0.2;

/// The fade between the wallpaper as it is and the dimmed one.
#[derive(Debug, Default)]
pub(super) struct Fade {
    wanted: bool,
    from: f32,
    changed_at: u64,
    animating: bool,
}

impl Fade {
    /// How far the dim has come at `now`, from 0 to 1.
    fn progress(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.changed_at) as f32 / FADE as f32;
        let to = if self.wanted { 1.0 } else { 0.0 };
        self.from + (to - self.from) * ease_out(t)
    }

    /// Takes whether the dim is wanted at `now` and returns how far it has
    /// come. A change starts the fade from where it is; with `reduce_motion`
    /// the dim begins and ends at once.
    fn step(&mut self, wanted: bool, now: u64, reduce_motion: bool) -> f32 {
        if reduce_motion {
            *self = Fade {
                wanted,
                from: f32::from(u8::from(wanted)),
                changed_at: now,
                animating: false,
            };
            return self.from;
        }
        if wanted != self.wanted {
            (self.from, self.changed_at, self.wanted) = (self.progress(now), now, wanted);
        }
        self.animating = now.saturating_sub(self.changed_at) < FADE;
        self.progress(now)
    }
}

impl Server {
    /// The focused window for the dim: the window that has the keyboard
    /// focus or, while a surface that is not a window has it, the window
    /// that had it last. None when nothing has the focus.
    fn dimming_window(&self) -> Option<SurfaceId> {
        let focus = self.keyboard_focus()?;
        let windows = self.windows();
        let is_window = |s: &SurfaceId| windows.iter().any(|w| w.surface == *s);
        if is_window(&focus) {
            return Some(focus);
        }
        self.switching.recent.iter().copied().find(is_window)
    }

    /// Whether the focused window holds a slot, is maximized or is
    /// fullscreen, so that the wallpaper is to be dimmed.
    fn wallpaper_dim_wanted(&self) -> bool {
        let Some(focused) = self.dimming_window() else {
            return false;
        };
        let in_slot = self
            .windows()
            .iter()
            .any(|w| w.surface == focused && w.place.slot().is_some());
        let xdg = self.surfaces.get(&focused).and_then(|s| s.xdg.as_ref());
        in_slot || xdg.is_some_and(|x| x.maximized || x.fullscreen)
    }

    /// How far the dim of the wallpaper has come in this frame, from 0 to
    /// 1; the black over the wallpaper is this much of `DIM_OPACITY`.
    /// Called once for each frame.
    pub fn wallpaper_dim(&self) -> f32 {
        let wanted = self.wallpaper_dim_wanted();
        let mut fade = self.dim.borrow_mut();
        fade.step(wanted, self.clock(), self.reduce_motion())
    }

    /// Whether the dim is fading, so that frames must follow each other.
    pub fn wallpaper_dim_animating(&self) -> bool {
        self.dim.borrow().animating
    }
}

#[cfg(test)]
mod tests {
    use super::super::tiles::tests::grouped;
    use super::*;

    #[test]
    fn the_fade_eases_over_the_time_of_a_geometry_change() {
        let mut fade = Fade::default();
        assert_eq!(fade.step(false, 1_000, false), 0.0);
        assert_eq!(fade.step(true, 1_000, false), 0.0);
        let half = fade.step(true, 1_100, false);
        assert!((half - ease_out(0.5)).abs() < 1e-6 && half > 0.5);
        assert!(fade.animating);
        assert_eq!(fade.step(true, 1_200, false), 1.0);
        assert!(!fade.animating);
    }

    #[test]
    fn a_fade_that_turns_back_starts_from_where_it_is() {
        let mut fade = Fade::default();
        fade.step(true, 0, false);
        let at = fade.step(true, 100, false);
        assert_eq!(fade.step(false, 100, false), at);
        assert!(fade.step(false, 150, false) < at);
        assert_eq!(fade.step(false, 300, false), 0.0);
    }

    #[test]
    fn reduced_motion_dims_and_undims_at_once() {
        let mut fade = Fade::default();
        assert_eq!(fade.step(true, 5, true), 1.0);
        assert!(!fade.animating);
        assert_eq!(fade.step(false, 6, true), 0.0);
    }

    #[test]
    fn the_dim_is_20_percent() {
        assert_eq!(DIM_OPACITY, 0.2);
    }

    #[test]
    fn a_window_in_a_slot_dims_when_it_has_the_focus() {
        let mut server = grouped();
        assert!(!server.wallpaper_dim_wanted());
        server.focus_keyboard(Some(2));
        assert!(!server.wallpaper_dim_wanted());
        server.focus_keyboard(Some(1));
        assert!(server.wallpaper_dim_wanted());
        server.focus_keyboard(None);
        assert!(!server.wallpaper_dim_wanted());
    }

    #[test]
    fn a_maximized_or_fullscreen_window_dims() {
        let mut server = grouped();
        server.focus_keyboard(Some(2));
        server.xdg_mut(2).unwrap().maximized = true;
        assert!(server.wallpaper_dim_wanted());
        server.xdg_mut(2).unwrap().maximized = false;
        server.xdg_mut(2).unwrap().fullscreen = true;
        assert!(server.wallpaper_dim_wanted());
    }

    #[test]
    fn the_last_window_counts_while_a_surface_that_is_not_a_window_has_the_focus() {
        let mut server = grouped();
        server.focus_keyboard(Some(1));
        server.surfaces.get_mut(&2).unwrap().role = super::super::surface::Role::Layer;
        server.focus_keyboard(Some(2));
        assert_eq!(server.dimming_window(), Some(1));
        assert!(server.wallpaper_dim_wanted());
    }

    #[test]
    fn the_dim_steps_with_the_clock() {
        let mut server = grouped();
        server.focus_keyboard(Some(1));
        let first = server.wallpaper_dim();
        assert_eq!(first, 0.0);
        assert!(server.wallpaper_dim_animating());
    }
}
