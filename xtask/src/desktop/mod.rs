//! The desktop run: the system of the system tests without the session
//! settings, so that a desktop counts as installed, and with shell
//! settings that name the shell probe as the shell, boots, the session
//! manager starts the compositor in greeter mode and gives it the display,
//! and the compositor starts the greeter, a system app that draws the
//! users to log in. The run waits until the greeter shows its users, types

//! the password of `dee`, whose login mode is `CONSOLE`, and waits until
//! dee's session started on text console 1. The greeter's compositor
//! ended and the console shows. Then it presses Ctrl, Alt and F1, which
//! the console turns into a switch to screen 1 and the session manager
//! answers by starting the greeter again, until the greeter shows, and
//! presses Ctrl, Alt and F2 until the greeter has left the screen again.
//! In dee's session it then runs `desktop`, which starts dee's

//! desktop, whose shell is the shell probe: the run waits until the
//! wallpaper that its desktop part hands the compositor covers the
//! screen, until the haze of that wallpaper shows under its taskbar
//! part's transparent panel, until its switcher part's SDL window fills
//! the middle of the screen, where the compositor places it, with the
//! pointer's arrow over it, until the arrow follows QEMU's mouse onto the
//! wallpaper and turns into the hand that the panel asks for on the

//! panel, and until its start-menu part connected to the service
//! manager's `Control`, whose question the compositor cancels, and was
//! refused. It then presses Ctrl, Alt and F2 until the wallpaper has
//! left the screen, and ends the session with `exit`, which ends the
//! desktop too and shows the greeter again, where the run selects `eve`,
//! a user whose login mode is `DESKTOP`, and logs in with the same
//! password. It keeps the last screen dump in `desktop.ppm`.

mod shell;

pub use shell::run as run_shell;

use crate::build::{self, Kind};
use crate::qemu::MachineArgs;
use crate::{image, scenario};
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// What the session manager logs once it started the compositor, and the
/// compositor once it started the greeter.
const STARTED: &str = "sessionmgr: started the compositor in greeter mode";
const GREETER: &str = "compositor: started the greeter as pid";
/// What the session manager logs once the session of `dee`, whom the
/// probe logs in, started, and once dee's desktop started and ended.
const LOGGED_IN: &str = "sessionmgr: dee logged in on console 1";
const DESKTOP_STARTED: &str = "sessionmgr: started the desktop of dee";

const DESKTOP_ENDED: &str = "sessionmgr: the desktop of dee ended";
/// What the session manager logs when the greeter, where the run logs
/// `eve` in, a user whose login mode is desktop, started eve's desktop,
/// and that it ended the greeter's compositor, which it does after a
/// login of either kind and when `desktop` starts a desktop
/// (MIKSPEC-0057.R42, MIKSPEC-0057.R46).
const EVE_STARTED: &str = "sessionmgr: started the desktop of eve for the greeter's login";
const GREETER_ENDED: &str = "sessionmgr: ended the compositor in greeter mode";

/// What the compositor logs once it cancelled the shell probe's
/// question, and once the shell probe exited, which it does with 0 when
/// it was refused.
const CANCELLED: &str = "compositor: cancelled the question";
const SHELL_EXITED: &str = "compositor: the part start-menu of system.mikros.shell_probe exited";

/// What the compositor logs when it starts that part again, as it does
/// each time the part exits, and when the part has exited too often
/// within a minute, which the probe, that exits at once, does.
/// What the compositor logs when the session manager forwards the
/// connection of an ordinary client, and what the run types to start one in
/// the user's text session: the greeter probe, which is the shell probe's
/// program, in its client mode, at the system apps' path.
const CLIENT_CONNECTED: &str = "compositor: a client of ";

const CLIENT_COMMAND: &str = "slash s y s t e m slash a p p s slash s y s t e m dot m i k r o s dot \
    s h e l l shift-minus p r o b e slash g r e e t e r minus p r o b e spc minus minus c l i e n t ret";
/// What the taskbar probe says of the window list: the first window has the
/// focus, and the click on the taskbar activated it.
const LIST_FOCUSED: &str = "greeter-probe: the window of system.mikros.shell_probe has the focus";
const LIST_ACTIVATED: &str = "greeter-probe: activated the window of system.mikros.shell_probe";

/// The pointer goes from the taskbar into the middle of the window, and
/// then, while Super is held, drags the window to the right by this much.
const MOVE_INTO_WINDOW: &str = "mouse_move -100 -377";
const DRAG: i32 = 100;
/// The gap between a maximized window and the edges of the work area, and
/// between the slots of a layout and the edges (MIKSPEC-0074.R58,
/// MIKSPEC-0110.R24).
const MAXIMIZED_GAP: usize = 6;
/// The rows at the bottom of the screen that the taskbar of the shell probe
/// reserves, so that the first window is centred above them.
const TASKBAR_ROWS: usize = 48;
/// A pixel of the line of the ghost of the empty left slot of two columns,
/// whose left edge is a gap from the screen's: the second pixel of its line
/// (MIKSPEC-0110.R22).
const GHOST_PIXEL: (usize, usize) = (MAXIMIZED_GAP + 1, 400);
/// An ordinary client's window, which the run starts in the user's text
/// session, a rectangle of one colour that the compositor places in the
/// middle of the work area, and then resizes with the pointer at its
/// bottom right corner, by `GROW`: its colour then fills the frame, the
/// client having drawn no more.
const WINDOW_COMMAND: &str = "slash s y s t e m slash a p p s slash s y s t e m dot m i k r o s dot \
    s h e l l shift-minus p r o b e slash g r e e t e r minus p r o b e spc minus minus w i n d o w \
    spc shift-7 ret";

/// The protocols client (`--protocols` of the greeter probe), started the
/// same way: a toplevel of `PROTOCOLS_SIZE`, `PARENT` colour, with a
/// subsurface of 50 by 50 pixels at (10, 20), a cropped and scaled one
/// whose left half, 60 by 40 pixels, shows at (100, 30), and a popup of 40
/// by 30 pixels at (20, 120); and a layer surface of 24 pixels along the
/// left edge of the screen. It says when it is ready.
const PROTOCOLS_COMMAND: &str = "slash s y s t e m slash a p p s slash s y s t e m dot m i k r o s dot \
    s h e l l shift-minus p r o b e slash g r e e t e r minus p r o b e spc minus minus p r o t o c \
    o l s spc shift-7 ret";

const PROTOCOLS_WAITING: &str = "greeter-probe: protocols waiting for the keyboard";
const PROTOCOLS_READY: &str = "greeter-probe: protocols ready";
const PROTOCOLS_FAILED: &str = "greeter-probe: protocols failed";
const PROTOCOLS_SIZE: (usize, usize) = (240, 180);
const PROTOCOLS_PARENT: [u8; 3] = [60, 140, 220];
const PROTOCOLS_CHILD: [u8; 3] = [220, 60, 60];
const PROTOCOLS_VIEW_LEFT: [u8; 3] = [240, 200, 0];

const PROTOCOLS_VIEW_RIGHT: [u8; 3] = [0, 160, 160];
const PROTOCOLS_LAYER: [u8; 3] = [20, 200, 120];
const PROTOCOLS_POPUP: [u8; 3] = [250, 250, 60];
const APP_COLOUR: [u8; 3] = [120, 60, 200];
const APP_SIZE: (usize, usize) = (200, 150);
/// From the corner of the window's frame to the arc of its bottom right
/// corner, whose radius is 18 pixels: about 5 pixels in from both edges,
/// where the resize area of a rounded corner is (MIKSPEC-0074.R56).
const APP_ARC: (usize, usize) = (APP_SIZE.0 - 6, APP_SIZE.1 - 6);

const GROW: (usize, usize) = (100, 60);
const SHELL_RESTARTED: &str =
    "compositor: starting the part start-menu of system.mikros.shell_probe again";
const SHELL_GAVE_UP: &str = "compositor: the part start-menu of system.mikros.shell_probe stopped more than 5 times within a minute; leaving its roles empty";
/// The colours of the greeter, which its screen sets, the background of
/// the whole screen and the disc behind a user's initial, and the test
/// colour of the shell probe's wallpaper, in the bytes of the display, and
/// how far a pixel may be from them.
const GREETER_BACKGROUND: [u8; 3] = [27, 34, 48];

const GREETER_USER: [u8; 3] = [66, 74, 92];
const WALLPAPER: [u8; 3] = [40, 90, 160];
/// The wallpaper with the dim of the compositor over it (DIM_OPACITY black,
/// MIKSPEC-0074.R48), in the bytes of the display.
const DIMMED: [u8; 3] = [32, 72, 128];
/// A pixel of the empty left slot of the two columns, which shows the
/// wallpaper.
const WALLPAPER_PIXEL: (usize, usize) = (100, 400);
/// How long the dim takes to run its fade and to show, in milliseconds.
const DIM_SETTLE: u64 = 800;
/// The share of the screen that the greeter's background must cover when
/// the greeter shows, with its date, time, users and buttons on it, and the
/// share that the discs behind the users' initials must cover once it
/// listed them.
const GREETER_COVERED: f64 = 0.8;
const GREETER_LISTED: f64 = 0.003;

/// The haze of that wallpaper in the light scheme, which the shell
/// probe's transparent taskbar shows along the bottom edge, 48 rows of
/// the 800 of the screen, and the bottom part of the screen that it must
/// cover.
const HAZE: [u8; 3] = [194, 210, 233];
const HAZE_PART: f64 = 0.05;
/// A pixel in the middle of the haze of the taskbar, and the pixel in the
/// corner of the screen that its rounded corner leaves to the wallpaper.
const HAZE_INSIDE: (usize, usize) = (640, 790);
const ROUNDED_CORNER: (usize, usize) = (0, 799);

/// A pixel inside the black fill of the cursor theme's default arrow,
/// which the compositor draws with its hotspot in the middle of the
/// screen until it reads pointer devices: 2 right of the hotspot and 7
/// below it.
const ARROW_PIXEL: (usize, usize) = (642, 407);
/// The moves of the pointer through QEMU's mouse, from the middle onto
/// the wallpaper and then onto the taskbar's panel, and pixels that the
/// cursor makes black after each: the arrow's fill, 2 right of and 7
/// below its hotspot, and the palm of the hand that the panel asks for,
/// 14 below its hotspot, where the arrow has its white outline.
const MOVE_TO_WALLPAPER: &str = "mouse_move 100 100";

const MOVED_ARROW_PIXEL: (usize, usize) = (742, 507);
const MOVE_TO_PANEL: &str = "mouse_move 0 270";
const HAND_PIXEL: (usize, usize) = (740, 784);
/// What the compositor logs when the shell probe's switcher part ends,
/// which it must not do before its window showed, with its failed step's
/// number after it if it failed.
const SDL_EXITED: &str = "compositor: the part switcher of system.mikros.shell_probe exited";

/// How long the run waits after a keyboard leave before it looks for the end
/// of the part that got it.
const KEYBOARD_LEAVE: Duration = Duration::from_secs(3);
const TOLERANCE: u8 = 2;
/// The radius of the corners of a window, in pixels (MIKSPEC-0074.R56).
const CORNER_RADIUS: usize = 18;
/// How far a pixel of the haze may be from its colour: the noise of the
/// materials adds up to 2% of the range, 5 of 255, to each pixel.
const HAZE_TOLERANCE: u8 = 8;
/// The share of the screen that the colour must cover, and the share
/// that it may still cover on a text console's screen.
const COVERED: f64 = 0.9;
const GONE: f64 = 0.1;

/// The area of the pointer's arrow, which starts with its hotspot in the
/// middle of the screen, over the window: from this many pixels left of and
/// above the hotspot to this many right of and below it, the last two
/// excluded. The arrow's pixels are blended with what is under them, so the
/// check leaves the area out and wants every other pixel of the window to
/// have the window's colour.
const ARROW_AREA: (isize, isize, isize, isize) = (-2, -2, 15, 20);

/// The keys, as the monitor's `sendkey` names them, that type `text`, which
/// holds letters, digits and hyphens, such as the password of a stand-in
/// account.
fn keys_of(text: &str) -> Result<String> {
    let mut keys = Vec::new();

    for c in text.chars() {
        match c {
            'a'..='z' | '0'..='9' => keys.push(c.to_string()),
            'A'..='Z' => keys.push(format!("shift-{}", c.to_ascii_lowercase())),
            '-' => keys.push("minus".to_owned()),
            _ => bail!("the key for {c:?} is not known"),
        }
    }
    Ok(keys.join(" "))
}

/// How often the screen is dumped while the run waits for the colour.
const DUMP_EVERY: Duration = Duration::from_secs(1);

/// The window that the shell probe's switcher part shows, which the
/// compositor centres on the screen: its colour, its size, and what the
/// run is waiting for while it is not shown.
pub struct Window {
    pub colour: [u8; 3],
    pub size: (usize, usize),
    pub what: &'static str,
}

/// The window of the SDL probe, which the desktop run's system has by
/// default.
const SDL: Window = Window {
    colour: [230, 150, 20],
    size: (128, 96),
    what: "the SDL window showed",
};

/// The share of the pixels of the last `part` of the screen dump `ppm`,
/// its bottom rows, or all of it for 1, that show `colour`, or None when
/// it is not a PPM image.
fn colour_share(ppm: &[u8], colour: [u8; 3], part: f64) -> Option<f64> {
    let all = scenario::ppm_pixels(ppm)?;
    let pixels = &all[all.len() - (all.len() as f64 * part) as usize..];
    if pixels.is_empty() {
        return Some(0.0);
    }

    let tolerance = if colour == HAZE {
        HAZE_TOLERANCE
    } else {
        TOLERANCE
    };
    let near = |p: &[u8; 3]| {
        p.iter()
            .zip(colour)
            .all(|(&a, b)| a.abs_diff(b) <= tolerance)
    };
    let shown = pixels.iter().filter(|p| near(p)).count();
    Some(shown as f64 / pixels.len() as f64)
}

/// The share of the pixels of the `width` by `height` rectangle in the
/// middle of the work area of the screen dump `ppm`, which is the screen
/// less the `reserved` rows at its bottom, where the compositor places the
/// first window, that show `colour`,
/// or None when it is not a PPM image or has no such rectangle. With
/// `arrow` the pixels in the pointer's arrow area, which has its hotspot
/// in the middle of the screen, do not count.
fn window_share(
    ppm: &[u8],
    colour: [u8; 3],
    (width, height): (usize, usize),
    arrow: bool,
    reserved: usize,
) -> Option<f64> {
    let head = &ppm[..ppm.len().min(32)];

    let text = String::from_utf8_lossy(head);
    let screen_width: usize = text.split_ascii_whitespace().nth(1)?.parse().ok()?;
    let all = scenario::ppm_pixels(ppm)?;
    if width == 0 || height == 0 || screen_width == 0 || all.len() % screen_width != 0 {
        return None;
    }
    let screen_height = all.len() / screen_width;
    if width > screen_width || height + reserved > screen_height {
        return None;
    }

    let (left, top) = (
        (screen_width - width) / 2,
        (screen_height - reserved - height) / 2,
    );
    let (hotspot_x, hotspot_y) = ((screen_width / 2) as isize, (screen_height / 2) as isize);
    let (from_x, from_y, to_x, to_y) = ARROW_AREA;
    let in_arrow = |x: usize, y: usize| {
        let (dx, dy) = (x as isize - hotspot_x, y as isize - hotspot_y);
        arrow && (from_x..to_x).contains(&dx) && (from_y..to_y).contains(&dy)
    };
    let near = |p: &[u8; 3]| {
        p.iter()
            .zip(colour)
            .all(|(&a, b)| a.abs_diff(b) <= TOLERANCE)
    };

    // The corners of a window that holds no slot are rounded, with a radius
    // of 18 pixels, and show what lies beneath (MIKSPEC-0074.R56), so the
    // squares of the corners are not looked at in a window that is larger
    // than two of them.
    let rounded = width > 2 * CORNER_RADIUS && height > 2 * CORNER_RADIUS;
    let in_corner = |x: usize, y: usize| {
        let (dx, dy) = (x - left, y - top);
        let near_x = dx < CORNER_RADIUS || dx >= width - CORNER_RADIUS;
        let near_y = dy < CORNER_RADIUS || dy >= height - CORNER_RADIUS;
        rounded && near_x && near_y
    };

    let wanted: Vec<&[u8; 3]> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (left + x, top + y)))
        .filter(|&(x, y)| !in_arrow(x, y) && !in_corner(x, y))
        .map(|(x, y)| &all[y * screen_width + x])
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let shown = wanted.iter().filter(|p| near(p)).count();
    Some(shown as f64 / wanted.len() as f64)
}

/// The smallest rectangle, as its left, top, right and bottom pixels, that
/// holds every pixel of `ppm` that shows `colour`, or None when none does
/// or it is not a PPM image.
fn colour_bounds(ppm: &[u8], colour: [u8; 3]) -> Option<(usize, usize, usize, usize)> {
    let head = &ppm[..ppm.len().min(32)];
    let text = String::from_utf8_lossy(head);

    let width: usize = text.split_ascii_whitespace().nth(1)?.parse().ok()?;
    let all = scenario::ppm_pixels(ppm)?;
    let near = |p: &[u8; 3]| {
        p.iter()
            .zip(colour)
            .all(|(&a, b)| a.abs_diff(b) <= TOLERANCE)
    };

    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    for (i, _) in all.iter().enumerate().filter(|(_, p)| near(p)) {
        let (x, y) = (i % width, i / width);
        bounds = Some(match bounds {
            None => (x, y, x, y),
            Some((l, t, r, b)) => (l.min(x), t.min(y), r.max(x), b.max(y)),
        });
    }
    bounds
}

/// Whether the screen dump `ppm` shows what the protocols client draws, or
/// what is wrong with it: the toplevel, the subsurfaces and the popup in
/// their places and sizes, and the layer surface along the left edge.
fn protocols_shown(ppm: &[u8]) -> std::result::Result<(), String> {
    let bounds = |colour| colour_bounds(ppm, colour);
    let size = |(l, t, r, b): (usize, usize, usize, usize)| (r - l + 1, b - t + 1);
    let Some(parent) = bounds(PROTOCOLS_PARENT) else {
        return Err("the toplevel is not on the screen".into());
    };
    if size(parent) != PROTOCOLS_SIZE {
        return Err(format!("the toplevel is {:?}", size(parent)));
    }

    let at = |name: &str, colour, offset: (usize, usize), want: (usize, usize)| {
        let Some(found) = bounds(colour) else {
            return Err(format!("{name} is not on the screen"));
        };
        if size(found) != want {
            return Err(format!("{name} is {:?}, not {want:?}", size(found)));
        }

        let place = (
            found.0.wrapping_sub(parent.0),
            found.1.wrapping_sub(parent.1),
        );
        if place != offset {
            return Err(format!(
                "{name} lies at {place:?} of the toplevel, not {offset:?}"
            ));
        }
        Ok(())
    };

    at(
        "the synchronized subsurface",
        PROTOCOLS_CHILD,
        (10, 20),
        (50, 50),
    )?;
    at(
        "the cropped subsurface",
        PROTOCOLS_VIEW_LEFT,
        (100, 30),
        (60, 40),
    )?;

    at("the popup", PROTOCOLS_POPUP, (20, 120), (40, 30))?;
    if bounds(PROTOCOLS_VIEW_RIGHT).is_some() {
        return Err("the part of the buffer outside the crop is shown".into());
    }
    let Some(layer) = bounds(PROTOCOLS_LAYER) else {
        return Err("the layer surface is not on the screen".into());
    };
    if layer.0 != 0 || size(layer).0 != 24 || size(layer).1 < 600 {
        return Err(format!("the layer surface is {layer:?}"));
    }
    Ok(())
}

/// Waits until the serial log `log` has at least `count` lines with `text`.
fn wait_for_lines(
    log: &Path,
    text: &str,
    count: usize,
    qemu: &mut std::process::Child,
    deadline: Instant,
) -> Result<()> {
    loop {
        let serial = String::from_utf8_lossy(&fs::read(log).unwrap_or_default()).into_owned();

        if serial.lines().filter(|l| l.contains(text)).count() >= count {
            return Ok(());
        }
        if qemu.try_wait()?.is_some() {
            bail!("QEMU exited before {count} lines with {text:?}");
        }
        if Instant::now() > deadline {
            bail!("timed out waiting for {count} lines with {text:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The width of the screen dump `ppm`.
fn screen_width_of(ppm: &[u8]) -> Option<usize> {
    let head = &ppm[..ppm.len().min(32)];
    String::from_utf8_lossy(head)
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// Moves the pointer by `dx` and `dy` pixels in steps, as `pointer_to` does,
/// without going to a corner first.
fn pointer_by(socket: &Path, dx: i64, dy: i64) -> Result<()> {
    const STEP: i64 = 60;
    let (mut dx, mut dy) = (dx, dy);
    while dx != 0 || dy != 0 {
        let (sx, sy) = (dx.clamp(-STEP, STEP), dy.clamp(-STEP, STEP));
        scenario::monitor(socket, &format!("mouse_move {sx} {sy}"))?;
        (dx, dy) = (dx - sx, dy - sy);
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

/// Puts the pointer at `(x, y)` of the screen: it goes to the corner, which
/// stops it, and then to the place, in steps that one report of the mouse can
/// carry, each given time to be reported.
fn pointer_to(socket: &Path, x: usize, y: usize) -> Result<()> {
    const STEP: i64 = 60;
    for _ in 0..(3000 / STEP) {
        scenario::monitor(socket, &format!("mouse_move -{STEP} -{STEP}"))?;
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(300));

    let (mut dx, mut dy) = (x as i64, y as i64);
    while dx > 0 || dy > 0 {
        let (sx, sy) = (dx.min(STEP), dy.min(STEP));
        scenario::monitor(socket, &format!("mouse_move {sx} {sy}"))?;
        (dx, dy) = (dx - sx, dy - sy);
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

/// Whether the colour `a` is within `tolerance` of `b` in every channel.
fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= tolerance)
}

/// The pixel at `(x, y)` of the screen dump `ppm`.
fn pixel(ppm: &[u8], (x, y): (usize, usize)) -> Option<[u8; 3]> {
    let head = &ppm[..ppm.len().min(32)];
    let text = String::from_utf8_lossy(head);
    let width: usize = text.split_ascii_whitespace().nth(1)?.parse().ok()?;
    scenario::ppm_pixels(ppm)?.get(y * width + x).copied()
}

/// The screen of a run: its monitor's socket, the file of its dumps, and
/// when the run must have ended.
struct Screen<'a> {
    socket: &'a Path,
    dump: &'a Path,
    deadline: Instant,
}

impl Screen<'_> {
    /// Dumps the screen until the share of `colour` on it is as `wanted`
    /// says, which `what` names, while `qemu` runs.
    fn until(
        &mut self,
        qemu: &mut std::process::Child,
        colour: [u8; 3],
        wanted: &dyn Fn(f64) -> bool,
        what: &str,
    ) -> Result<()> {
        self.until_below(qemu, colour, 1.0, wanted, what)
    }

    /// As `until`, for the share of `colour` on the last `part` of the
    /// screen, its bottom rows.
    fn until_below(
        &mut self,
        qemu: &mut std::process::Child,
        colour: [u8; 3],
        part: f64,
        wanted: &dyn Fn(f64) -> bool,
        what: &str,
    ) -> Result<()> {
        loop {
            let ppm = scenario::screen_dump(self.socket, self.dump)?;

            let share =
                colour_share(&ppm, colour, part).context("the screen dump is not a PPM image")?;

            if wanted(share) {
                return Ok(());
            }
            if qemu.try_wait()?.is_some() {
                bail!("QEMU exited before {what}");
            }

            if Instant::now() > self.deadline {
                bail!(
                    "timed out before {what}, with the colour on {:.0}% of the screen",
                    share * 100.0
                );
            }
            std::thread::sleep(DUMP_EVERY);
        }
    }
}

impl Screen<'_> {
    /// Dumps the screen until the pixel at `at` is black, which `what`
    /// names, while `qemu` runs.
    fn until_black(
        &mut self,
        qemu: &mut std::process::Child,
        at: (usize, usize),
        what: &str,
    ) -> Result<()> {
        loop {
            let ppm = scenario::screen_dump(self.socket, self.dump)?;
            let shown = pixel(&ppm, at);

            if shown == Some([0, 0, 0]) {
                return Ok(());
            }
            if qemu.try_wait()?.is_some() {
                bail!("QEMU exited before {what}");
            }
            if Instant::now() > self.deadline {
                bail!("timed out before {what}, with {shown:?} at {at:?}");
            }
            std::thread::sleep(DUMP_EVERY);
        }
    }

    /// Dumps the screen until the bounds of the pixels of `colour`, their
    /// left, top, right and bottom, are the ones that `wanted` accepts, which
    /// `what` names, while `qemu` runs.
    fn until_bounds(
        &mut self,
        qemu: &mut std::process::Child,
        colour: [u8; 3],
        wanted: &dyn Fn((usize, usize, usize, usize)) -> bool,
        what: &str,
    ) -> Result<(usize, usize, usize, usize)> {
        loop {
            let ppm = scenario::screen_dump(self.socket, self.dump)?;
            let bounds = colour_bounds(&ppm, colour);

            if let Some(b) = bounds.filter(|b| wanted(*b)) {
                return Ok(b);
            }
            if qemu.try_wait()?.is_some() {
                bail!("QEMU exited before {what}");
            }
            if Instant::now() > self.deadline {
                bail!("timed out before {what}, with the colour at {bounds:?}");
            }
            std::thread::sleep(DUMP_EVERY);
        }
    }

    /// Dumps the screen until the pixels of `colour` fill a rectangle of
    /// `size` whose left edge is within 2 pixels of `left`, and returns its
    /// top left corner.
    fn until_colour_at(
        &mut self,
        qemu: &mut std::process::Child,
        colour: [u8; 3],
        size: (usize, usize),
        left: usize,
        what: &str,
    ) -> Result<(usize, usize)> {
        loop {
            let ppm = scenario::screen_dump(self.socket, self.dump)?;

            if let Some((l, t, r, b)) = colour_bounds(&ppm, colour)
                && (r - l + 1, b - t + 1) == size
                && l.abs_diff(left) <= 2
            {
                return Ok((l, t));
            }

            if qemu.try_wait()?.is_some() {
                bail!("QEMU exited before {what}");
            }
            if Instant::now() > self.deadline {
                bail!("timed out before {what}");
            }
            std::thread::sleep(DUMP_EVERY);
        }
    }

    /// Dumps the screen until the `window` in the middle of the screen shows
    /// `colour` all over, which `what` names, while `qemu` runs,
    /// and fails at once if `log` says that the part that shows it ended,
    /// which `ended` is the line of.
    fn until_window(
        &mut self,
        qemu: &mut std::process::Child,
        log: &Path,
        ended: &str,
        colour: [u8; 3],
        window: (usize, usize),
        what: &str,
    ) -> Result<()> {
        loop {
            let ppm = scenario::screen_dump(self.socket, self.dump)?;

            let share = window_share(&ppm, colour, window, true, TASKBAR_ROWS)
                .context("the screen dump is not a PPM image with that window")?;

            // The client draws all of its window in one colour, so a pixel
            // of another colour is a fault, except in the pointer's arrow,
            // which starts in the middle of the screen, over the window.
            if share >= 1.0 {
                return Ok(());
            }
            let serial = fs::read_to_string(log).unwrap_or_default();
            if let Some(line) = serial.lines().find(|l| l.contains(ended)) {
                bail!("before {what}: {}", line.trim_end());
            }

            if qemu.try_wait()?.is_some() {
                bail!("QEMU exited before {what}");
            }
            if Instant::now() > self.deadline {
                bail!(
                    "timed out before {what}, with the colour on {:.0}% of the window",
                    share * 100.0
                );
            }

            std::thread::sleep(DUMP_EVERY);
        }
    }
}

/// Boots the desktop run of the build kind `kind` in `dir`, and fails
/// unless the probe's colour covers the screen before `timeout`.
pub fn run(machine: &MachineArgs, kind: Kind, dir: &Path, timeout: Duration) -> Result<()> {
    let built = build::build_tests(kind)?;
    let system = built
        .desktop_image
        .as_deref()
        .context("the build of the system tests has no desktop system")?;
    run_with(machine, kind, dir, timeout, &built, system, &SDL, true)
}

/// Boots to the greeter, logs `dee` in at it, and goes on until the desktop
/// of the session has started: the steps that the desktop run and the real
/// shell's run share.
fn log_in_to_desktop(
    qemu: &mut std::process::Child,
    screen: &mut Screen<'_>,
    log: &Path,
    built: &build::Built,
) -> Result<()> {
    let socket = screen.socket;
    let deadline = screen.deadline;
    let gone = |share: f64| share <= GONE;
    let greeter_shown = |share: f64| share >= GREETER_COVERED;
    scenario::wait_for_line(log, STARTED, qemu, deadline)?;
    scenario::wait_for_line(log, GREETER, qemu, deadline)?;
    // The greeter lists the users in order, and the first is dee.
    let password = crate::standin_build::password_of(
        built
            .stand_in_account
            .as_ref()
            .and_then(|a| a.names.first())
            .context("the system has no stand-in account to log in")?,
    );

    let users_listed = |share: f64| share >= GREETER_LISTED;
    // The greeter lists the users, and the first of them is dee.
    screen.until(
        qemu,
        GREETER_BACKGROUND,
        &greeter_shown,
        "the greeter showed",
    )?;

    screen.until(
        qemu,
        GREETER_USER,
        &users_listed,
        "the greeter listed the users",
    )?;

    crate::console::type_keys(socket, &keys_of(&password)?)?;
    crate::console::type_keys(socket, "ret")?;
    scenario::wait_for_line(log, LOGGED_IN, qemu, deadline)?;
    screen.until(
        qemu,
        GREETER_BACKGROUND,
        &gone,
        "the session's console showed",
    )?;
    // The greeter's compositor ended with the login, and screen 1
    // starts one again.
    scenario::monitor(socket, "sendkey ctrl-alt-f1")?;

    screen.until(
        qemu,
        GREETER_BACKGROUND,
        &greeter_shown,
        "the greeter showed again",
    )?;
    scenario::monitor(socket, "sendkey ctrl-alt-f2")?;

    screen.until(qemu, GREETER_BACKGROUND, &gone, "the console showed again")?;
    crate::console::type_keys(socket, "d e s k t o p ret")?;
    scenario::wait_for_line(log, DESKTOP_STARTED, qemu, deadline)?;
    Ok(())
}

/// Boots the desktop run's scenario of `built` with the system `system`,
/// whose shell probe's switcher part shows `window`, and with the login of
/// a desktop user at the greeter after dee's desktop when `desktop_login`.
#[allow(clippy::too_many_arguments)]
pub fn run_with(
    machine: &MachineArgs,
    kind: Kind,
    dir: &Path,
    timeout: Duration,
    built: &build::Built,
    system: &Path,
    window: &Window,
    desktop_login: bool,
) -> Result<()> {
    // The run drives windows with the keyboard and the pointer, snaps one to
    // slots and, for the desktop run, logs two users in, which takes the
    // time of two runs.
    let timeout = timeout * 2;
    fs::create_dir_all(dir)?;

    let disk = dir.join("disk.img");
    image::create_with_system(kind, built, system, &disk, "")?;
    let log = dir.join("serial.log");
    let socket = scenario::monitor_socket(dir);
    let mut qemu = scenario::start(machine, dir, false)?;
    let deadline = Instant::now() + timeout;

    let ended = (|| -> Result<()> {
        let dump = dir.join("desktop.ppm");
        let mut screen = Screen {
            socket: &socket,
            dump: &dump,
            deadline,
        };
        let gone = |share: f64| share <= GONE;
        let covered = |share: f64| share >= COVERED;
        let greeter_shown = |share: f64| share >= GREETER_COVERED;
        let users_listed = |share: f64| share >= GREETER_LISTED;
        log_in_to_desktop(&mut qemu, &mut screen, &log, built)?;
        let what = "dee's desktop showed";
        screen.until(&mut qemu, WALLPAPER, &covered, what)?;
        let what = "the taskbar's haze showed";

        screen.until_below(&mut qemu, HAZE, HAZE_PART, &covered, what)?;
        // The taskbar probe asks for corners of 16 pixels on its haze
        // (MIKSPEC-0076.R32): the haze lies in the middle of its edge, and
        // the wallpaper shows in the corner of the screen.
        let dump_bytes = fs::read(&dump)?;
        let inside = pixel(&dump_bytes, HAZE_INSIDE);
        let corner = pixel(&dump_bytes, ROUNDED_CORNER);
        if !inside.is_some_and(|p| near(p, HAZE, HAZE_TOLERANCE)) {
            bail!("the taskbar's haze is not in the middle of its edge: {inside:?}");
        }
        if corner.is_none_or(|p| near(p, HAZE, HAZE_TOLERANCE)) {
            bail!("the taskbar's haze has square corners: {corner:?}");
        }
        let Window { colour, size, what } = *window;
        screen.until_window(&mut qemu, &log, SDL_EXITED, colour, size, what)?;
        let shown = pixel(&fs::read(&dump)?, ARROW_PIXEL);
        if shown != Some([0, 0, 0]) {
            bail!("the pointer's arrow is not in the middle of the screen: {shown:?}");
        }

        scenario::monitor(&socket, MOVE_TO_WALLPAPER)?;
        let what = "the arrow followed the mouse";
        screen.until_black(&mut qemu, MOVED_ARROW_PIXEL, what)?;
        // Where the arrow was, the frame drew the wallpaper again.
        let left = pixel(&fs::read(&dump)?, ARROW_PIXEL);
        if left == Some([0, 0, 0]) {
            bail!("the arrow stayed where it was before it moved");
        }

        scenario::monitor(&socket, MOVE_TO_PANEL)?;
        let what = "the panel's hand showed";
        screen.until_black(&mut qemu, HAND_PIXEL, what)?;
        // The taskbar probe's window list tells that the window has the
        // focus, and a click on the taskbar activates it through the list.
        scenario::wait_for_line(&log, LIST_FOCUSED, &mut qemu, deadline)?;
        scenario::monitor(&socket, "mouse_button 1")?;

        scenario::monitor(&socket, "mouse_button 0")?;
        scenario::wait_for_line(&log, LIST_ACTIVATED, &mut qemu, deadline)?;
        // Super and the primary button drag the window, which moves by what
        // the pointer moved.
        scenario::monitor(&socket, MOVE_INTO_WINDOW)?;
        let left = (screen_width_of(&fs::read(&dump)?).unwrap_or(1280) - size.0) / 2;
        scenario::monitor(&socket, "sendkey meta_l 3000")?;
        std::thread::sleep(Duration::from_secs(1));

        scenario::monitor(&socket, "mouse_button 1")?;
        scenario::monitor(&socket, &format!("mouse_move {DRAG} 0"))?;
        scenario::monitor(&socket, "mouse_button 0")?;
        let what = "the window was dragged with Super";
        screen.until_colour_at(&mut qemu, colour, size, left + DRAG as usize, what)?;
        // Super is let go after its hold.
        std::thread::sleep(Duration::from_secs(4));

        // Super and F leave the window where it was dragged: its client
        // gives it a minimum and a maximum size of 128 by 96, which no
        // maximized frame fits (MIKSPEC-0110.R2, MIKSPEC-0110.R24). Super
        // and R then change nothing for a window that is neither maximized
        // nor in a slot.
        scenario::monitor(&socket, "sendkey meta_l-f")?;
        std::thread::sleep(Duration::from_secs(2));
        let what = "the window stayed where it was dragged after Super and F";
        screen.until_colour_at(&mut qemu, colour, size, left + DRAG as usize, what)?;
        scenario::monitor(&socket, "sendkey meta_l-r")?;
        std::thread::sleep(Duration::from_secs(1));
        let what = "the window stayed where it was dragged after Super and R";
        screen.until_colour_at(&mut qemu, colour, size, left + DRAG as usize, what)?;

        // Alt and Tab take the keyboard from the window, which is a keyboard
        // leave for its client, and give it back. A part that ends with it
        // is started again, so its end is in the log, not on the screen.
        scenario::monitor(&socket, "sendkey alt-tab 2000")?;
        std::thread::sleep(KEYBOARD_LEAVE);
        let serial = fs::read_to_string(&log).unwrap_or_default();

        if let Some(line) = serial.lines().find(|l| l.contains(SDL_EXITED)) {
            bail!(
                "the window's part ended at a keyboard leave: {}",
                line.trim_end()
            );
        }
        let what = "the window showed after Alt and Tab";
        screen.until_colour_at(&mut qemu, colour, size, left + DRAG as usize, what)?;
        // An ordinary client's window, from the text session.
        scenario::monitor(&socket, "sendkey ctrl-alt-f2")?;

        screen.until(
            &mut qemu,
            WALLPAPER,
            &gone,
            "the console showed from the desktop",
        )?;

        crate::console::type_keys(&socket, WINDOW_COMMAND)?;
        std::thread::sleep(Duration::from_secs(2));
        scenario::monitor(&socket, "sendkey ctrl-alt-f1")?;
        // The desktop shows again with the window that was dragged where it
        // was put.
        let what = "the desktop showed the dragged window again";
        screen.until_colour_at(&mut qemu, colour, size, left + DRAG as usize, what)?;

        let (app_left, app_top) = screen.until_colour_at(
            &mut qemu,
            APP_COLOUR,
            APP_SIZE,
            (screen_width_of(&fs::read(&dump)?).unwrap_or(1280) - APP_SIZE.0) / 2,
            "the client's window showed",
        )?;
        // The pointer drags the band at its bottom right corner.
        pointer_to(&socket, app_left + APP_ARC.0, app_top + APP_ARC.1)?;
        // Where the pointer is, which `arc.ppm` keeps for a failure.
        fs::write(dir.join("arc.ppm"), scenario::screen_dump(&socket, &dump)?)?;
        scenario::monitor(&socket, "mouse_button 1")?;

        scenario::monitor(&socket, &format!("mouse_move {} {}", GROW.0, GROW.1))?;
        scenario::monitor(&socket, "mouse_button 0")?;
        let what = "the client's window was resized with the pointer";
        screen.until_colour_at(
            &mut qemu,
            APP_COLOUR,
            (APP_SIZE.0 + GROW.0, APP_SIZE.1 + GROW.1),
            app_left,
            what,
        )?;

        // A click in the client's window gives it the keyboard, and Super and
        // Right snap it to the right slot of a layout of two columns, a gap
        // of 6 pixels from the edges and the other slot (MIKSPEC-0110.R24,
        // MIKSPEC-0110.R7).
        pointer_to(&socket, app_left + 50, app_top + 50)?;
        scenario::monitor(&socket, "mouse_button 1")?;
        scenario::monitor(&socket, "mouse_button 0")?;
        // While the window is free the wallpaper shows as it is.
        let free = scenario::screen_dump(&socket, &dump)?;
        let undimmed = pixel(&free, WALLPAPER_PIXEL);
        if !undimmed.is_some_and(|p| near(p, WALLPAPER, TOLERANCE)) {
            bail!("the wallpaper is not as it is while the window is free: {undimmed:?}");
        }
        scenario::monitor(&socket, "sendkey meta_l-right")?;

        let width = screen_width_of(&fs::read(&dump)?).unwrap_or(1280);
        let slot = (width - 3 * MAXIMIZED_GAP) / 2;
        let right = 2 * MAXIMIZED_GAP + slot;
        let what = "the client's window was snapped to the right slot";
        screen.until_bounds(
            &mut qemu,
            APP_COLOUR,
            &|(l, t, r, _)| {
                l.abs_diff(right) <= 2
                    && (r + 1 - l).abs_diff(slot) <= 2
                    && t.abs_diff(MAXIMIZED_GAP) <= 2
            },
            what,
        )?;

        // The window holds a slot and has the focus: the wallpaper in the
        // empty slot is checked against DIMMED after the fade (MIKSPEC-0074.R48).
        std::thread::sleep(Duration::from_millis(DIM_SETTLE));
        let dim = scenario::screen_dump(&socket, &dump)?;
        fs::write(dir.join("dim.ppm"), &dim)?;
        let dimmed = pixel(&dim, WALLPAPER_PIXEL);
        if !dimmed.is_some_and(|p| near(p, DIMMED, TOLERANCE)) {
            bail!("the wallpaper is not dimmed while a window holds a slot: {dimmed:?}");
        }

        // The layout picker (MIKSPEC-0110.R21, MIKSPEC-0110.R22): this window
        // is moved with Super and the primary button to the middle of the top
        // edge, the screen is checked for the panel, and Escape ends the move
        // with the window back in the right slot. Super is held by the same command as Escape,
        // which comes after HOLD; a key sent in another command would wait
        // behind the hold, and Super comes up at 3 HOLD.
        const PICKER_HOLD: u64 = 5000;
        pointer_to(&socket, right + slot / 2, 300)?;
        let before = scenario::screen_dump(&socket, &dump)?;
        fs::write(dir.join("before-picker.ppm"), &before)?;
        let pressed = Instant::now();
        scenario::monitor(&socket, &format!("sendkey meta_l-esc {PICKER_HOLD}"))?;
        std::thread::sleep(Duration::from_millis(300));
        scenario::monitor(&socket, "mouse_button 1")?;
        // The pointer goes further up than the top edge, where the compositor
        // keeps it at the first row.
        pointer_by(&socket, width as i64 / 2 - (right + slot / 2) as i64, -360)?;
        std::thread::sleep(Duration::from_millis(1000));

        let late = pressed.elapsed();
        if late + Duration::from_millis(1000) > Duration::from_millis(PICKER_HOLD) {
            bail!("the drag took {late:?}; Escape at {PICKER_HOLD} ms would end the move first");
        }
        let held = scenario::screen_dump(&socket, &dump)?;
        fs::write(dir.join("picker.ppm"), &held)?;

        // The window follows the pointer out of its slot.
        let slot_now = pixel(&held, (right + slot / 2, 500));
        if slot_now.is_none_or(|p| near(p, APP_COLOUR, TOLERANCE)) {
            bail!("the window did not follow the pointer out of its slot: {slot_now:?}");
        }
        // The panel is 728 pixels wide at 1280, centred, so its edges are at
        // width / 2 plus or minus 364; each sample is 4 pixels in, in the
        // padding beside the first or last thumbnail and below the rounded
        // corner, and outside the frame of the dragged window. The pixel must
        // differ from the one before the move and from the wallpaper (the
        // dragged window has left its slot, so the wallpaper is undimmed).
        const PICKER_SAMPLE_DX: usize = 364 - 4;
        for x in [width / 2 - PICKER_SAMPLE_DX, width / 2 + PICKER_SAMPLE_DX] {
            let (was, shown) = (pixel(&before, (x, 40)), pixel(&held, (x, 40)));
            let differs = |a: Option<[u8; 3]>, b: [u8; 3]| a.is_some_and(|p| !near(p, b, 8));
            if !differs(shown, WALLPAPER) || was.is_none_or(|w| !differs(shown, w)) {
                bail!(
                    "the layout picker is not shown at x {x} during a move: {was:?} then {shown:?}"
                );
            }
        }

        // Escape comes down at HOLD; the button is let go after it, and the
        // keys after that. The window is in the right slot again.
        std::thread::sleep(
            Duration::from_millis(PICKER_HOLD + 500).saturating_sub(pressed.elapsed()),
        );
        scenario::monitor(&socket, "mouse_button 0")?;
        std::thread::sleep(
            Duration::from_millis(3 * PICKER_HOLD + 500).saturating_sub(pressed.elapsed()),
        );
        let what = "the client's window was in the right slot after Escape ended its move";
        screen.until_bounds(
            &mut qemu,
            APP_COLOUR,
            &|(l, t, r, _)| {
                l.abs_diff(right) <= 2
                    && (r + 1 - l).abs_diff(slot) <= 2
                    && t.abs_diff(MAXIMIZED_GAP) <= 2
            },
            what,
        )?;

        // The gap between the slots shows the wallpaper, dimmed as above.
        // Beside an empty slot it has no handle, so the pointer resting at it shows no fill
        // either (MIKSPEC-0110.R25).
        // The pointer rests at the top of the gap, and a pixel lower down the
        // same gap, away from the pointer's arrow and from the handle's indicator in its middle, is looked at.
        let rests = (MAXIMIZED_GAP + slot + MAXIMIZED_GAP / 2, 100);
        let gap = (rests.0, 250);
        let ppm = fs::read(&dump)?;
        let shown = pixel(&ppm, gap);
        if !shown.is_some_and(|p| near(p, DIMMED, TOLERANCE)) {
            bail!("the gap between the slots does not show the wallpaper: {shown:?}");
        }
        pointer_to(&socket, rests.0, rests.1)?;
        std::thread::sleep(Duration::from_millis(1500));

        let hovered = pixel(&scenario::screen_dump(&socket, &dump)?, gap);
        if !hovered.is_some_and(|p| near(p, DIMMED, TOLERANCE)) {
            bail!("the gap beside an empty slot shows a fill at the pointer: {hovered:?}");
        }

        // Super and Left held show the outline of the left slot that the
        // window would take, once the fade has run, and Escape cancels the
        // operation: when the keys are let go the window is still in the
        // right slot and the outline is gone (MIKSPEC-0110.R22).
        //
        // QEMU waits HOLD after pressing each key and after releasing each,
        // the last first: Super goes down at once, Left after HOLD and Escape
        // after 2 HOLD, and Escape, Left and Super come up at 3, 4 and 5
        // HOLD. A key sent in another command waits behind all of them, so
        // Escape is one of these keys.
        const HOLD: u64 = 2000;
        let before = pixel(&scenario::screen_dump(&socket, &dump)?, GHOST_PIXEL);
        scenario::monitor(&socket, &format!("sendkey meta_l-left-esc {HOLD}"))?;
        let pressed = Instant::now();
        let wait_until = |ms: u64| {
            std::thread::sleep(Duration::from_millis(ms).saturating_sub(pressed.elapsed()));
        };

        // Left has been down for a second and Escape is not down yet.
        wait_until(HOLD + 1000);
        let held = scenario::screen_dump(&socket, &dump)?;
        fs::write(dir.join("ghost.ppm"), &held)?;
        let outlined = pixel(&held, GHOST_PIXEL);

        // Escape has been down for a second, with Super and Left still held.
        wait_until(2 * HOLD + 1000);
        let canceled = pixel(&scenario::screen_dump(&socket, &dump)?, GHOST_PIXEL);

        // Left is let go at 4 HOLD and Super at 5 HOLD; the next keys wait
        // until 6 HOLD.
        wait_until(6 * HOLD + 500);
        let after = pixel(&scenario::screen_dump(&socket, &dump)?, GHOST_PIXEL);

        if before.zip(outlined).is_none_or(|(a, b)| near(a, b, 40)) {
            bail!(
                "the empty slot shows no outline while Super and Left are held: \
                 {before:?} before, {outlined:?} during"
            );
        }
        if before.zip(canceled).is_none_or(|(a, b)| !near(a, b, 40)) {
            bail!("the outline stayed after Escape: {before:?} before, {canceled:?} after");
        }
        if before.zip(after).is_none_or(|(a, b)| !near(a, b, 40)) {
            bail!(
                "the window left the right slot or the outline came back when the keys \
                 were let go: {before:?} before, {after:?} after"
            );
        }

        // Super and Left, then Super and Down, which gives the quarter below
        // it, and Super and R, which restores the window to the frame it had.
        scenario::monitor(&socket, "sendkey meta_l-left")?;
        let what = "the client's window was snapped to the left slot";
        screen.until_bounds(
            &mut qemu,
            APP_COLOUR,
            &|(l, _, r, _)| l.abs_diff(MAXIMIZED_GAP) <= 2 && (r + 1 - l).abs_diff(slot) <= 2,
            what,
        )?;
        scenario::monitor(&socket, "sendkey meta_l-down")?;
        std::thread::sleep(Duration::from_secs(1));
        scenario::monitor(&socket, "sendkey meta_l-r")?;
        std::thread::sleep(Duration::from_secs(1));
        let what = "the client's window was restored after the slots";

        screen.until_colour_at(
            &mut qemu,
            APP_COLOUR,
            (APP_SIZE.0 + GROW.0, APP_SIZE.1 + GROW.1),
            app_left,
            what,
        )?;
        // The click gave the client's window the keyboard, which the rest of
        // the run expects another window to have: Super and M minimize it,
        // and the keyboard goes to the window below it.
        scenario::monitor(&socket, "sendkey meta_l-m")?;
        let what = "the client's window was minimized";
        screen.until(&mut qemu, APP_COLOUR, &|share| share < 0.0005, what)?;
        // A click in the window that showed before gives it the keyboard back.
        let (width, height) = (screen_width_of(&fs::read(&dump)?).unwrap_or(1280), 800);
        pointer_to(&socket, width / 2 + 40, height / 2)?;
        scenario::monitor(&socket, "mouse_button 1")?;
        scenario::monitor(&socket, "mouse_button 0")?;

        scenario::wait_for_line(&log, CANCELLED, &mut qemu, deadline)?;
        let serial = scenario::wait_for_line(&log, SHELL_EXITED, &mut qemu, deadline)?;
        let exited = serial
            .lines()
            .find(|l| l.contains(SHELL_EXITED))
            .unwrap_or("");

        if !exited.trim_end().ends_with(SHELL_EXITED) {
            bail!("the shell probe was not refused: {}", exited.trim_end());
        }
        scenario::wait_for_line(&log, SHELL_RESTARTED, &mut qemu, deadline)?;
        scenario::wait_for_line(&log, SHELL_GAVE_UP, &mut qemu, deadline)?;
        scenario::monitor(&socket, "sendkey ctrl-alt-f2")?;
        let what = "the console showed from dee's desktop";
        screen.until(&mut qemu, WALLPAPER, &gone, what)?;

        // The protocols client, which has the keyboard once the other two
        // windows are minimized, and the screen it draws.
        crate::console::type_keys(&socket, PROTOCOLS_COMMAND)?;
        std::thread::sleep(Duration::from_secs(3));
        scenario::monitor(&socket, "sendkey ctrl-alt-f1")?;
        let what = "the desktop showed for the protocols client";
        // Its window floats, so the wallpaper is not dimmed.
        screen.until(&mut qemu, WALLPAPER, &|share: f64| share > GONE, what)?;

        // The client says that it waits for the keyboard once its shortcuts
        // inhibitor exists. Super and M minimize the two windows before it,
        // and the keyboard goes to the client.
        scenario::wait_for_line(&log, PROTOCOLS_WAITING, &mut qemu, deadline)?;
        for _ in 0..2 {
            scenario::monitor(&socket, "sendkey meta_l-m")?;
            std::thread::sleep(Duration::from_secs(1));
        }

        loop {
            let serial = fs::read_to_string(&log).unwrap_or_default();
            if let Some(line) = serial.lines().find(|l| l.contains(PROTOCOLS_FAILED)) {
                bail!("{}", line.trim_end());
            }
            if serial.contains(PROTOCOLS_READY) {
                break;
            }

            if qemu.try_wait()?.is_some() {
                bail!("QEMU exited before the protocols client was ready");
            }
            if Instant::now() > deadline {
                bail!("timed out waiting for the protocols client");
            }
            std::thread::sleep(Duration::from_millis(200));
        }

        let ppm = scenario::screen_dump(&socket, &dump)?;
        if let Err(why) = protocols_shown(&ppm) {
            fs::write(dir.join("protocols.ppm"), &ppm)?;
            bail!("the protocols client's screen is wrong: {why}");
        }
        scenario::monitor(&socket, "sendkey ctrl-alt-f2")?;
        let what = "the console showed after the protocols client";

        screen.until(&mut qemu, WALLPAPER, &gone, what)?;
        crate::console::type_keys(&socket, CLIENT_COMMAND)?;
        // The console after the command, which `client.ppm` keeps.
        std::thread::sleep(Duration::from_secs(5));
        fs::write(
            dir.join("client.ppm"),
            scenario::screen_dump(&socket, &dump)?,
        )?;

        // The windows of the app and of the protocols client connected as
        // well, so the client of this step is the third connection.
        wait_for_lines(&log, CLIENT_CONNECTED, 3, &mut qemu, deadline)?;
        crate::console::type_keys(&socket, "e x i t ret")?;
        scenario::wait_for_line(&log, DESKTOP_ENDED, &mut qemu, deadline)?;
        if !desktop_login {
            return Ok(());
        }

        // Ending the session showed the greeter again (MIKSPEC-0057.R44);
        // the run selects eve, the second user, and types the password,
        // whose desktop then owns the seat while the greeter's compositor
        // ends. The greeter's compositor ended for dee's login, for
        // `desktop`, and now.
        screen.until(
            &mut qemu,
            GREETER_BACKGROUND,
            &greeter_shown,
            "the greeter showed after the session",
        )?;

        screen.until(
            &mut qemu,
            GREETER_USER,
            &users_listed,
            "the greeter listed the users again",
        )?;

        crate::console::type_keys(&socket, "down")?;
        let eves = crate::standin_build::password_of("eve");
        crate::console::type_keys(&socket, &keys_of(&eves)?)?;
        crate::console::type_keys(&socket, "ret")?;
        scenario::wait_for_line(&log, EVE_STARTED, &mut qemu, deadline)?;
        wait_for_lines(&log, GREETER_ENDED, 3, &mut qemu, deadline)?;
        screen.until(&mut qemu, WALLPAPER, &covered, "eve's desktop showed")
    })();

    let _ = qemu.kill();
    let _ = qemu.wait();
    ended.with_context(|| {
        format!(
            "the desktop run failed; serial output in {}, the screen in {}",
            log.display(),
            dir.join("desktop.ppm").display()
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ppm(pixels: &[[u8; 3]]) -> Vec<u8> {
        let mut ppm = format!("P6\n{} 1\n255\n", pixels.len()).into_bytes();
        ppm.extend(pixels.iter().flatten());
        ppm
    }

    /// A screen of 1280 by 800 pixels of the wallpaper's colour, with the
    /// rectangles `(left, top, width, height, colour)` drawn in order.
    fn screen_with(rects: &[(usize, usize, usize, usize, [u8; 3])]) -> Vec<u8> {
        let mut pixels = vec![WALLPAPER; 1280 * 800];

        for &(left, top, width, height, colour) in rects {
            for y in top..top + height {
                for x in left..left + width {
                    pixels[y * 1280 + x] = colour;
                }
            }
        }
        let mut ppm = b"P6\n1280 800\n255\n".to_vec();
        ppm.extend(pixels.iter().flatten());
        ppm
    }

    /// What the protocols client draws, with its toplevel at (500, 300).
    fn protocols_screen(wrong: Option<&str>) -> Vec<u8> {
        let (l, t) = (500, 300);
        let mut rects = vec![
            (0, 0, 24, 800, PROTOCOLS_LAYER),
            (l, t, 240, 180, PROTOCOLS_PARENT),
            (l + 10, t + 20, 50, 50, PROTOCOLS_CHILD),
            (l + 100, t + 30, 60, 40, PROTOCOLS_VIEW_LEFT),
            (l + 20, t + 120, 40, 30, PROTOCOLS_POPUP),
        ];

        match wrong {
            Some("uncropped") => rects.push((l + 130, t + 30, 30, 40, PROTOCOLS_VIEW_RIGHT)),
            Some("moved") => rects[2] = (l + 12, t + 20, 50, 50, PROTOCOLS_CHILD),
            Some("narrow layer") => rects[0] = (0, 0, 20, 800, PROTOCOLS_LAYER),
            Some("no popup") => {
                rects.remove(4);
            }
            _ => {}
        }
        screen_with(&rects)
    }

    #[test]
    fn checks_what_the_protocols_client_draws() {
        assert_eq!(protocols_shown(&protocols_screen(None)), Ok(()));
        for wrong in ["uncropped", "moved", "narrow layer", "no popup"] {
            assert!(
                protocols_shown(&protocols_screen(Some(wrong))).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn the_dimmed_wallpaper_is_the_wallpaper_with_20_percent_black() {
        let dim = |c: u8| (f64::from(c) * 0.8).round() as u8;
        assert_eq!(DIMMED, WALLPAPER.map(dim));
    }

    #[test]
    fn counts_the_pixels_near_the_colour() {
        let screen = ppm(&[
            [200, 40, 120],
            [201, 39, 122],
            [40, 90, 160],
            [200, 40, 120],
        ]);

        const COLOUR: [u8; 3] = [200, 40, 120];
        assert_eq!(colour_share(&screen, COLOUR, 1.0), Some(0.75));
        assert_eq!(colour_share(&screen, WALLPAPER, 1.0), Some(0.25));
        assert_eq!(colour_share(b"not a picture", COLOUR, 1.0), None);
        assert_eq!(colour_share(&screen, COLOUR, 0.5), Some(0.5));
        assert_eq!(pixel(&screen, (2, 0)), Some([40, 90, 160]));
        assert_eq!(pixel(&screen, (4, 0)), None);
    }

    #[test]
    fn types_letters_and_digits_with_shift_for_capitals() {
        assert_eq!(keys_of("aB3").unwrap(), "a shift-b 3");
        assert_eq!(keys_of("").unwrap(), "");
        assert_eq!(
            keys_of("dee-password").unwrap().split(' ').nth(3),
            Some("minus")
        );
        assert!(keys_of("a_b").is_err());
    }

    #[test]
    fn finds_the_rectangle_of_a_colour() {
        let (c, w) = (SDL.colour, WALLPAPER);
        let rows = [[w, w, w, w], [w, c, c, w], [w, c, c, w], [w, w, w, w]];
        let mut screen = b"P6\n4 4\n255\n".to_vec();
        screen.extend(rows.iter().flatten().flatten());
        assert_eq!(colour_bounds(&screen, c), Some((1, 1, 2, 2)));
        assert_eq!(colour_bounds(&screen, [1, 2, 3]), None);
        assert_eq!(colour_bounds(b"not a picture", c), None);
        assert_eq!(screen_width_of(&screen), Some(4));
    }

    #[test]
    fn counts_the_pixels_of_the_window_in_the_middle() {
        let (c, w) = (SDL.colour, WALLPAPER);
        // A screen of 6 by 4 pixels, whose 2 by 2 middle, from (2, 1),
        // has one pixel of the wrong colour, and a window colour elsewhere
        // that does not count.
        let rows = [
            [c, w, w, w, w, c],
            [c, w, c, c, w, c],
            [c, w, c, w, w, c],
            [c, w, w, w, w, c],
        ];

        let mut screen = b"P6\n6 4\n255\n".to_vec();
        screen.extend(rows.iter().flatten().flatten());
        assert_eq!(
            window_share(&screen, SDL.colour, (2, 2), false, 0),
            Some(0.75)
        );
        assert_eq!(
            window_share(&screen, WALLPAPER, (2, 2), false, 0),
            Some(0.25)
        );
        assert_eq!(window_share(&screen, SDL.colour, (7, 1), false, 0), None);
        assert_eq!(window_share(&screen, SDL.colour, (2, 5), false, 0), None);
        assert_eq!(window_share(&screen, SDL.colour, (0, 2), false, 0), None);
        assert_eq!(
            window_share(b"not a picture", SDL.colour, (1, 1), false, 0),
            None
        );
    }

    #[test]
    fn leaves_the_pointers_arrow_out_of_the_window() {
        let (c, w) = (SDL.colour, WALLPAPER);
        // A screen of 40 by 30 pixels, whose middle, the arrow's hotspot, is
        // (20, 15), and a window of 10 by 6 from (15, 12) in one colour.
        let mut screen = b"P6\n40 30\n255\n".to_vec();
        let mut pixels = vec![w; 40 * 30];

        for y in 12..18 {
            for x in 15..25 {
                pixels[y * 40 + x] = c;
            }
        }
        let write = |pixels: &[[u8; 3]], screen: &mut Vec<u8>| {
            screen.truncate(b"P6\n40 30\n255\n".len());
            screen.extend(pixels.iter().flatten());
        };

        write(&pixels, &mut screen);
        assert_eq!(window_share(&screen, c, (10, 6), true, 0), Some(1.0));
        // A wrong pixel in the arrow's area does not count, and a wrong
        // pixel outside it, next to the hotspot's side of the window, does.
        pixels[15 * 40 + 20] = [0, 0, 0];
        write(&pixels, &mut screen);

        assert_eq!(window_share(&screen, c, (10, 6), true, 0), Some(1.0));
        assert_eq!(
            window_share(&screen, c, (10, 6), false, 0),
            Some(59.0 / 60.0)
        );
        pixels[12 * 40 + 16] = [0, 0, 0];
        write(&pixels, &mut screen);
        assert!(window_share(&screen, c, (10, 6), true, 0).unwrap() < 1.0);
    }
}
