//! Reading the theme's files (MIKSPEC-0066.R27), the pointer size of the
//! accessibility settings (MIKSPEC-0102.R6) and the key repeat and layout
//! of the keyboard settings (MIKSPEC-0066.R29) when the compositor starts
//! and once a second after, so that a change applies within a second. Of the theme
//! and the accessibility settings, the configuration's file is used when
//! it exists and can be parsed, the system's otherwise, and then the
//! user's file, below the home folder that the session manager gives,
//! whose key repeat replaces that of the keyboard settings
//! (MIKSPEC-0102.R14).

use super::Compositor;
use crate::accessibility;
use crate::haze::Look;
use crate::keyboard::{self, Layout, Repeat};
use crate::shellconf;
use crate::theme::{self, Theme};
use std::rc::Rc;

/// How often the files are read, in nanoseconds.
const PERIOD: i64 = 1_000_000_000;

/// The pointer size of the accessibility settings, the key repeat and the
/// keyboard layout, read as the theme is, and what was wrong with their
/// files.
fn settings(problems: &mut Vec<String>) -> (u32, Repeat, Layout) {
    let mut values = |path: &str, user: bool| {
        let text = std::fs::read(path).ok()?;
        accessibility::parse(&text, user)
            .map_err(|e| problems.push(format!("{path}: {e}")))
            .ok()
    };

    let base = values(accessibility::CONFIG, false)
        .or_else(|| values(accessibility::SYSTEM, false))
        .unwrap_or_default();
    let home = std::env::var("HOME").ok();
    let user = home
        .and_then(|home| values(&format!("{home}/{}", accessibility::USER), true))
        .unwrap_or_default();
    let size = user
        .pointer_size
        .or(base.pointer_size)
        .unwrap_or(accessibility::POINTER_SIZE);

    let keyboard = match std::fs::read(keyboard::PATH) {
        Ok(text) => match keyboard::parse(&text) {
            Ok((settings, ignored)) => {
                let notes = ignored
                    .into_iter()
                    .map(|n| format!("{}: {n}", keyboard::PATH));
                problems.extend(notes);
                settings
            }

            Err(e) => {
                problems.push(format!("{}: {e}", keyboard::PATH));
                keyboard::Settings::default()
            }
        },
        Err(_) => keyboard::Settings::default(),
    };

    let system = keyboard.repeat;
    let repeat = Repeat {
        rate: user.repeat_rate.unwrap_or(system.rate),
        delay: user.repeat_delay.unwrap_or(system.delay),
    };
    (size, repeat, keyboard.layout)
}

/// The form of the taskbar that the user's file chose, 1 for auto when it
/// chose none (MIKSPEC-0075.R42), and the name of the wallpaper that the
/// files give, the user's key first, then the configuration's file or else
/// the system's, empty for none (MIKSPEC-0075.R43).
fn shell_settings(problems: &mut Vec<String>) -> (u32, String) {
    let mut read = |path: &str| {
        let text = std::fs::read(path).ok()?;
        shellconf::parse(&text)
            .map_err(|e| problems.push(format!("{path}: {e}")))
            .ok()
    };

    let base = read(shellconf::CONFIG)
        .or_else(|| read(shellconf::SYSTEM))
        .unwrap_or_default();
    let user = std::env::var("HOME")
        .ok()
        .and_then(|home| read(&format!("{home}/{}", shellconf::USER)))
        .unwrap_or_default();

    let wallpaper = user.wallpaper.or(base.wallpaper);
    (
        user.taskbar_form.unwrap_or(1),
        shellconf::wallpaper_name(wallpaper.as_deref()),
    )
}

/// The theme of the files, and what was wrong with them.
fn read() -> (Theme, Vec<String>) {
    let mut problems = Vec::new();
    let mut values = |path: &str| {
        let text = std::fs::read(path).ok()?;
        let (values, ignored) = theme::parse(&text)
            .map_err(|e| problems.push(format!("{path}: {e}")))
            .ok()?;
        problems.extend(ignored.into_iter().map(|note| format!("{path}: {note}")));
        Some(values)
    };

    let base = values(theme::CONFIG).or_else(|| values(theme::SYSTEM));
    let user = std::env::var("HOME")
        .ok()
        .and_then(|home| values(&format!("{home}/{}", theme::USER)));
    let accents = match std::fs::read(theme::ACCENTS) {
        Ok(text) => theme::Accents::parse(&text).unwrap_or_else(|e| {
            problems.push(format!("{}: {e}", theme::ACCENTS));
            theme::Accents::default()
        }),
        Err(_) => theme::Accents::default(),
    };

    let theme = [base, user]
        .iter()
        .flatten()
        .fold(Theme::default(), |theme, values| theme.with(values))
        .resolve(&accents);
    (theme, problems)
}

impl Compositor {
    /// Gives the server the theme whenever the files change it.
    pub(super) async fn themes(self: Rc<Self>) {
        let mut reported = Vec::new();

        loop {
            let (theme, mut problems) = read();
            let (size, repeat, layout) = settings(&mut problems);
            let (form, wallpaper) = shell_settings(&mut problems);
            if problems != reported {
                for problem in &problems {
                    mikros_rt::log!(Error, "compositor: the settings file {problem}");
                }
                reported = problems;
            }

            {
                let mut pointer = self.pointer.borrow_mut();
                let themed = pointer.set_theme(&theme.cursor, &self.renderer);
                if pointer.set_size(size, &self.renderer) || themed {
                    self.damaged_all.set(true);
                    self.changed.notify();
                }
            }

            if self
                .server
                .borrow_mut()
                .set_repeat(repeat.rate, repeat.delay)
            {
                self.flush_all();
            }

            self.server.borrow_mut().set_taskbar_form(form);
            self.server.borrow_mut().set_wallpaper_name(&wallpaper);
            self.flush_all();
            self.relayout(&layout);
            if *self.server.borrow().theme() != theme {
                // The haze is made with the scheme, the noise, the vibrancy
                // and the transparency.
                let mut store = self.store.borrow_mut();
                let look = Look::of(&theme);
                if store.look != look {
                    store.look = look;
                    store.remake_haze(&self.renderer);
                }

                drop(store);
                self.server.borrow_mut().set_theme(theme);
                self.flush_all();
                self.changed.notify();
            }

            let next = mikros_rt::objects::now() + PERIOD;
            if self.reactor.sleep_until(next).await.is_err() {
                mikros_rt::log!(Error, "compositor: no timer for reading the theme");
                return;
            }
        }
    }
}
