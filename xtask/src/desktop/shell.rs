//! The run of the real shell: the desktop run's system with the settings that
//! name the Files app as the shell, so that the parts that run are the real
//! ones and not the shell probe's. Each real part adds what it must show to
//! this run (MIKSPEC-0075.R48); for now the `desktop` part shows the wallpaper
//! that the settings name (MIKSPEC-0075.R44).

use super::{Screen, log_in_to_desktop, near, pixel};
use crate::build::{self, Kind};
use crate::qemu::MachineArgs;
use crate::{image, scenario};
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// The line that the compositor logs when it starts the `desktop` part of
/// the Files app.
const DESKTOP_PART: &str = "compositor: started the part desktop of system.mikros.files";

/// Pixels of the screen, which is 1280 by 800, and the colours that the
/// purple wallpaper `default.png` shows there when it is scaled to cover the
/// screen, away from the pointer in the middle.
const WALLPAPER_PIXELS: [((usize, usize), [u8; 3]); 5] = [
    ((20, 20), [62, 0, 77]),
    ((640, 200), [62, 0, 98]),
    ((1260, 780), [126, 0, 126]),
    ((100, 700), [98, 0, 180]),
    ((1000, 100), [62, 0, 98]),
];

/// How far a pixel of the scaled wallpaper may be from what is expected.
const TOLERANCE: u8 = 6;

/// Whether the screen dump `ppm` shows the wallpaper, or why not.
fn wallpaper_shown(ppm: &[u8]) -> std::result::Result<(), String> {
    for (at, want) in WALLPAPER_PIXELS {
        match pixel(ppm, at) {
            Some(got) if near(got, want, TOLERANCE) => {}
            got => return Err(format!("the pixel at {at:?} is {got:?}, not {want:?}")),
        }
    }
    Ok(())
}

/// Boots the real shell's system, logs `dee` in, and checks what the real
/// parts show.
pub fn run(machine: &MachineArgs, kind: Kind, dir: &Path, timeout: Duration) -> Result<()> {
    let built = &build::build_tests(kind)?;
    // The run logs a user in at the greeter, which takes the time of a run.
    let timeout = timeout * 2;
    fs::create_dir_all(dir)?;

    let system = built
        .shell_desktop_image
        .as_deref()
        .context("the build of the system tests has no real shell's system")?;
    let disk = dir.join("disk.img");
    image::create_with_system(kind, built, system, &disk, "")?;
    let log = dir.join("serial.log");

    let socket = scenario::monitor_socket(dir);
    let mut qemu = scenario::start(machine, dir, false)?;
    let deadline = Instant::now() + timeout;

    let ended = (|| -> Result<()> {
        let dump = dir.join("shell.ppm");
        let mut screen = Screen {
            socket: &socket,
            dump: &dump,
            deadline,
        };
        log_in_to_desktop(&mut qemu, &mut screen, &log, built)?;
        scenario::wait_for_line(&log, DESKTOP_PART, &mut qemu, deadline)?;

        // The desktop part gives the compositor the wallpaper, which then
        // shows on the whole screen.
        loop {
            let ppm = scenario::screen_dump(&socket, &dump)?;
            match wallpaper_shown(&ppm) {
                Ok(()) => return Ok(()),
                Err(why) => {
                    if qemu.try_wait()?.is_some() {
                        bail!("QEMU exited before the wallpaper showed: {why}");
                    }
                    if Instant::now() > deadline {
                        bail!("timed out before the wallpaper showed: {why}");
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    })();

    let _ = qemu.kill();
    let _ = qemu.wait();
    ended.with_context(|| {
        format!(
            "the real shell's run failed; serial output in {}, the screen in {}",
            log.display(),
            dir.join("shell.ppm").display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen dump of 1280 by 800 pixels, all of `colour`.
    fn screen(colour: [u8; 3]) -> Vec<u8> {
        let mut ppm = b"P6\n1280 800\n255\n".to_vec();
        ppm.extend(colour.iter().copied().cycle().take(1280 * 800 * 3));
        ppm
    }

    #[test]
    fn tells_the_wallpaper_from_the_background_of_the_compositor() {
        assert!(wallpaper_shown(&screen([28, 30, 34])).is_err());
        let mut ppm = screen([62, 0, 98]);
        // A pixel of each of the places has its own colour.
        for ((x, y), colour) in WALLPAPER_PIXELS {
            let at = 16 + (y * 1280 + x) * 3;
            ppm[at..at + 3].copy_from_slice(&colour);
        }
        assert_eq!(wallpaper_shown(&ppm), Ok(()));
        assert!(wallpaper_shown(&ppm[..100]).is_err());
    }
}
