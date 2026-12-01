//! Reading the settings files off the thread that draws: the compositor reads
//! them once a second and after the Settings app wrote one, and a read that
//! takes long would delay the frames. A thread of its own reads all of them,
//! and the compositor takes what it read.

use crate::{accessibility, keyboard, shellconf, theme};
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How often the thread reads the files.
const PERIOD: Duration = Duration::from_millis(500);
/// The stack of the thread, which only reads files.
const STACK: usize = 256 * 1024;

/// The contents of the files that the compositor reads, by path, none for a
/// file that cannot be read.
pub struct Files(BTreeMap<String, Option<Vec<u8>>>);

impl Files {
    /// The contents of the file `path`, if it was read.
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.0.get(path)?.as_deref()
    }
}

/// The paths of the files that the compositor reads: those of the theme, of
/// the accessibility settings, of the shell and of the keyboard, the user's
/// below the home folder that the session manager gives.
fn paths() -> Vec<String> {
    let mut paths: Vec<String> = [
        theme::CONFIG,
        theme::SYSTEM,
        theme::ACCENTS,
        accessibility::CONFIG,
        accessibility::SYSTEM,
        shellconf::CONFIG,
        shellconf::SYSTEM,
        keyboard::PATH,
    ]
    .iter()
    .map(|p| (*p).to_owned())
    .collect();

    if let Ok(home) = std::env::var("HOME") {
        for user in [theme::USER, accessibility::USER, shellconf::USER] {
            paths.push(format!("{home}/{user}"));
        }
    }
    paths
}

/// Reads all the files, on the thread that calls.
pub fn read_all() -> Files {
    Files(
        paths()
            .into_iter()
            .map(|path| {
                let text = std::fs::read(&path).ok();
                (path, text)
            })
            .collect(),
    )
}

struct State {
    /// How many readings were asked for, and the latest reading with the
    /// number of the request that it began after and its own number.
    requested: u64,
    sequence: u64,
    snapshot: Option<(u64, u64, Files)>,
}

/// The thread that reads, and what it read.
pub struct Reader {
    state: Mutex<State>,
    wake: Condvar,
}

impl Reader {
    /// Starts the thread, which reads every half second and at once when a
    /// reading is asked for.
    pub fn start() -> Arc<Reader> {
        let reader = Arc::new(Reader {
            state: Mutex::new(State {
                requested: 0,
                sequence: 0,
                snapshot: None,
            }),
            wake: Condvar::new(),
        });

        let thread = reader.clone();
        let started = std::thread::Builder::new()
            .name("settings-files".into())
            .stack_size(STACK)
            .spawn(move || thread.run());
        if let Err(e) = started {
            mikros_rt::log!(Error, "compositor: no thread for reading the settings: {e}");
        }
        reader
    }

    fn run(&self) {
        let mut done = 0;
        loop {
            let at = {
                let state = self.state.lock().expect("the reader's state");
                let (state, _) = self
                    .wake
                    .wait_timeout_while(state, PERIOD, |s| s.requested == done)
                    .expect("the reader's state");
                state.requested
            };
            done = at;

            let files = read_all();
            let mut state = self.state.lock().expect("the reader's state");
            state.sequence += 1;
            let sequence = state.sequence;
            state.snapshot = Some((at, sequence, files));
        }
    }

    /// Asks for a reading at once, and returns the number of the request,
    /// which a reading that began after it carries.
    pub fn request(&self) -> u64 {
        let mut state = self.state.lock().expect("the reader's state");
        state.requested += 1;
        self.wake.notify_all();
        state.requested
    }

    /// The latest reading, with its number, when it is newer than `seen` and
    /// began after the request `not_before`.
    pub fn take(&self, seen: u64, not_before: u64) -> Option<(u64, Files)> {
        let mut state = self.state.lock().expect("the reader's state");
        let fits = state
            .snapshot
            .as_ref()
            .is_some_and(|(at, sequence, _)| *sequence > seen && *at >= not_before);
        if !fits {
            return None;
        }
        state
            .snapshot
            .take()
            .map(|(_, sequence, files)| (sequence, files))
    }
}
