//! Dragging a window to the top edge of the screen with Super held, for the
//! run of the desktop: the layout picker shows while the window is there
//! (MIKSPEC-0110.R21), and the window is dragged back before the button is
//! let go, so that it lies where it was.

use super::{TOLERANCE, WALLPAPER, near, pixel, pointer_to, screen_width_of};
use crate::scenario;
use anyhow::{Result, bail};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long Super is held for the drag, in milliseconds; QEMU lets go of the
/// key after it.
const SUPER_HOLD: u64 = 8_000;

/// The pixel of the screen that the panel of the picker covers while the
/// pointer is at the middle of the top edge of a screen of `width`: in its
/// padding, near its right end, away from the pointer's arrow
/// (MIKSPEC-0110.R29).
fn panel_probe(width: usize) -> (usize, usize) {
    (width / 2 + 340, 12)
}

/// Moves the pointer by `(dx, dy)` in steps that one report of the mouse
/// can carry, each given time to be reported.
fn pointer_by(socket: &Path, dx: i64, dy: i64) -> Result<()> {
    const STEP: i64 = 60;
    let (mut dx, mut dy) = (dx, dy);
    while dx != 0 || dy != 0 {
        let (sx, sy) = (dx.clamp(-STEP, STEP), dy.clamp(-STEP, STEP));
        scenario::monitor(socket, &format!("mouse_move {sx} {sy}"))?;
        (dx, dy) = (dx - sx, dy - sy);
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(400));
    Ok(())
}

/// Presses on the window at `inside` with Super held, drags it to the middle
/// of the top edge, keeps the screen there in `picker.ppm` of `dir`, drags it
/// back and lets go, and fails when the pixel `panel_probe` shows is the
/// wallpaper's.
pub(super) fn picker_shown(
    socket: &Path,
    dump: &Path,
    dir: &Path,
    inside: (usize, usize),
) -> Result<()> {
    let width = screen_width_of(&fs::read(dump)?).unwrap_or(1280);
    let by = ((width / 2) as i64 - inside.0 as i64, 3 - inside.1 as i64);

    pointer_to(socket, inside.0, inside.1)?;
    scenario::monitor(socket, &format!("sendkey meta_l {SUPER_HOLD}"))?;
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    scenario::monitor(socket, "mouse_button 1")?;
    pointer_by(socket, by.0, by.1)?;
    let held = scenario::screen_dump(socket, dump)?;
    fs::write(dir.join("picker.ppm"), &held)?;

    pointer_by(socket, -by.0, -by.1)?;
    scenario::monitor(socket, "mouse_button 0")?;
    // Super is let go after its hold, which the next key waits behind.
    std::thread::sleep(Duration::from_millis(SUPER_HOLD + 1_000).saturating_sub(started.elapsed()));

    let shown = pixel(&held, panel_probe(width));
    if shown.is_none_or(|p| near(p, WALLPAPER, TOLERANCE)) {
        bail!("the layout picker does not show at the top edge: {shown:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_is_in_the_panel_below_its_top_and_off_the_pointer() {
        // The panel of ten thumbnails is 728 wide from 8 below the top, and
        // the pointer is at the middle.
        for width in [1024, 1280, 1920] {
            let (x, y) = panel_probe(width);
            assert!((x as i64 - (width / 2) as i64).abs() < 364);
            assert!(x > width / 2 + 100);
            assert!((8..16).contains(&y));
        }
    }
}
