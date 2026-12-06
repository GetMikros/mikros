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
use super::files::{self, Files};
use crate::accessibility;
use crate::haze::Look;
use crate::keyboard::{self, Layout, Repeat};
use crate::settings::{self, File, Layers, User, Values};
use crate::shellconf;
use crate::theme::{self, Theme};
use std::rc::Rc;

/// The time that reading the files may take before it is logged, in
/// milliseconds.
const SLOW_RELOAD_MS: i64 = 5;

/// How often what the reading thread read is taken, in nanoseconds.
const TAKE_EVERY: i64 = 100_000_000;

/// The pointer size of the accessibility settings, the key repeat and the
/// keyboard layout, read as the theme is, and what was wrong with their
/// files.
fn settings(files: &Files, problems: &mut Vec<String>) -> (u32, Repeat, Layout) {
    let mut values = |path: &str, user: bool| {
        let text = files.get(path)?;
        accessibility::parse(text, user)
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

    let keyboard = match files.get(keyboard::PATH) {
        Some(text) => match keyboard::parse(text) {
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
        None => keyboard::Settings::default(),
    };

    let system = keyboard.repeat;
    let repeat = Repeat {
        rate: user.repeat_rate.unwrap_or(system.rate),
        delay: user.repeat_delay.unwrap_or(system.delay),
    };
    (size, repeat, keyboard.layout)
}

/// The forms of the taskbar that the files chose while no window is maximized
/// and while one is, 1 for auto when they chose none (MIKSPEC-0075.R49), and the name of the wallpaper that the
/// files give, the user's key first, then the configuration's file or else
/// the system's, empty for none (MIKSPEC-0075.R44).
fn shell_settings(files: &Files, problems: &mut Vec<String>) -> ((u32, u32), String) {
    let mut read = |path: &str| {
        let text = files.get(path)?;
        shellconf::parse(text)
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
    let form = user.taskbar_form.or(base.taskbar_form).unwrap_or(1);
    let maximized = user
        .taskbar_form_maximized
        .or(base.taskbar_form_maximized)
        .unwrap_or(1);
    (
        (form, maximized),
        shellconf::wallpaper_name(wallpaper.as_deref()),
    )
}

/// The theme of the files, and what was wrong with them.
fn read(files: &Files) -> (Theme, theme::Accents, Vec<String>) {
    let mut problems = Vec::new();
    let mut values = |path: &str| {
        let text = files.get(path)?;
        let (values, ignored) = theme::parse(text)
            .map_err(|e| problems.push(format!("{path}: {e}")))
            .ok()?;
        problems.extend(ignored.into_iter().map(|note| format!("{path}: {note}")));
        Some(values)
    };

    let base = values(theme::CONFIG).or_else(|| values(theme::SYSTEM));
    let user = std::env::var("HOME")
        .ok()
        .and_then(|home| values(&format!("{home}/{}", theme::USER)));
    let accents = match files.get(theme::ACCENTS) {
        Some(text) => theme::Accents::parse(text).unwrap_or_else(|e| {
            problems.push(format!("{}: {e}", theme::ACCENTS));
            theme::Accents::default()
        }),
        None => theme::Accents::default(),
    };

    let theme = [base, user]
        .iter()
        .flatten()
        .fold(Theme::default(), |theme, values| theme.with(values))
        .resolve(&accents);
    (theme, accents, problems)
}

/// Reads the settings file `file` of a layer, which `parses` as the reader
/// of its keys does, as the files give it: None when there is none, and
/// Err when it is not valid.
fn layer(
    files: &Files,
    path: &str,
    file: File,
    parses: impl Fn(&[u8]) -> Result<(), String>,
) -> Option<Result<Values, String>> {
    let text = files.get(path)?;
    Some(parses(text).and_then(|()| settings::parse(file, text)))
}

/// What the files of the settings give: the system's, the configuration's
/// file instead of it when it is valid, the user's, and the key repeat of
/// the keyboard settings (MIKSPEC-0076.R34).
fn layers(files: &Files, problems: &mut Vec<String>) -> Layers {
    let mut layers = Layers::default();
    let home = std::env::var("HOME").ok();

    for file in File::ALL {
        let (system, config, user): (&str, &str, &str) = match file {
            File::Theme => (theme::SYSTEM, theme::CONFIG, theme::USER),
            File::Shell => (shellconf::SYSTEM, shellconf::CONFIG, shellconf::USER),
            File::Accessibility => (
                accessibility::SYSTEM,
                accessibility::CONFIG,
                accessibility::USER,
            ),
        };
        let parses = move |text: &[u8]| match file {
            File::Theme => theme::parse(text).map(drop),
            File::Shell => shellconf::parse(text).map(drop),
            File::Accessibility => accessibility::parse(text, true).map(drop),
        };

        let mut base = |path: &str| match layer(files, path, file, parses)? {
            Ok(values) => Some(values),
            Err(e) => {
                problems.push(format!("{path}: {e}"));
                None
            }
        };
        let values = base(config).or_else(|| base(system)).unwrap_or_default();
        layers.base[file as usize] = values;

        let user = home.as_ref().map(|home| format!("{home}/{user}"));
        if let Some(Some(user_file)) = user.as_deref().map(|path| layer(files, path, file, parses))
        {
            layers.user[file as usize] = match user_file {
                Ok(values) => User::Present(values),
                Err(_) => User::Invalid,
            };
        }
    }

    if let Some(text) = files.get(keyboard::PATH)
        && let Ok(values) = settings::parse(File::Accessibility, text)
    {
        layers.repeat = values
            .into_iter()
            .filter(|(key, _)| key.starts_with("repeat_"))
            .collect();
    }
    layers
}

impl Compositor {
    /// Applies what the files say: the pointer, the key repeat, the layout,
    /// the shell's settings and the theme, and tells the Settings app what
    /// changed.
    fn reload_settings(&self, files: &Files) {
        let mut reported = self.reported.borrow_mut();
        let (theme, accents, mut problems) = read(files);
        let (size, repeat, layout) = settings(files, &mut problems);
        let (form, wallpaper) = shell_settings(files, &mut problems);
        let layers = layers(files, &mut problems);
        if problems != *reported {
            for problem in &problems {
                mikros_rt::log!(Error, "compositor: the settings file {problem}");
            }
            *reported = problems;
        }
        drop(reported);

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

        self.server.borrow_mut().set_taskbar_forms(form.0, form.1);
        self.server.borrow_mut().set_wallpaper_name(&wallpaper);
        self.server
            .borrow_mut()
            .set_settings(layers, accents.rows());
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
    }

    /// Gives the server the theme whenever the files change it. The files
    /// are read by a thread of their own, so that a slow read delays no
    /// frame, and what it read is taken every tenth of a second; a write of
    /// the Settings app asks for a reading at once.
    pub(super) async fn themes(self: Rc<Self>) {
        // The first frame has the settings, so the first reading is made here.
        self.reload_settings(&files::read_all());
        let reader = files::Reader::start();
        let (mut seen, mut not_before) = (0, 0);

        loop {
            let next = mikros_rt::objects::now() + TAKE_EVERY;
            if self.reactor.sleep_until(next).await.is_err() {
                mikros_rt::log!(Error, "compositor: no timer for reading the theme");
                return;
            }

            if self.settings_written.take() {
                not_before = reader.request();
            }
            if let Some((sequence, files)) = reader.take(seen, not_before) {
                seen = sequence;
                let started = mikros_rt::objects::now();
                self.reload_settings(&files);
                let took = (mikros_rt::objects::now() - started) / 1_000_000;
                if took >= SLOW_RELOAD_MS {
                    mikros_rt::log!(Info, "compositor: applying the settings took {took} ms");
                }
            }
        }
    }
}
