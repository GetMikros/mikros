//! The records of msh's progress on Mikros (MIKSPEC-0084.R73): when they
//! are written, and how they reach the log service. The texts are made by
//! `crate::report`.

use crate::report::Reporter;
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle};
use std::sync::Mutex;

/// The rights of a handle that is the same as the original's.
const SAME_RIGHTS: u32 = 1 << 31;

/// What decides whether a record is written, and the count.
struct State {
    reporter: Reporter,
    /// Whether the environment variable `MSH_REPORT` is set in the shell's
    /// environment.
    variable: bool,
    /// How many files that `source` runs are being run.
    sourcing: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    reporter: Reporter::new(),
    variable: false,
    sourcing: 0,
});

/// The name of the environment variable.
pub const VARIABLE: &str = "MSH_REPORT";

/// Connects to the log service, before anything else of msh uses the
/// channel of its directory: a failure is ignored, and then no record is
/// written.
pub fn connect() {
    let raw = std::os::mikros::directory().as_raw_handle();
    let mut out = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { mikros_rt::sys::handle_duplicate(raw, SAME_RIGHTS, &mut out) };
    if status != mikros_rt::OK {
        return;
    }
    // SAFETY: the kernel just created the handle for us.
    let second = unsafe { OwnedHandle::from_raw(out) };
    mikros_rt::log::connect(&ClientEnd::new(second));
}

/// Whether the variable is set in the environment that the shell starts
/// with, or is set or removed by a line.
pub fn variable(set: bool) {
    STATE.lock().expect("the report state").variable = set;
}

/// A file that `source` runs is entered or left.
pub fn sourcing(entered: bool) {
    let mut state = STATE.lock().expect("the report state");
    state.sourcing = match entered {
        true => state.sourcing + 1,
        false => state.sourcing.saturating_sub(1),
    };
}

/// Writes the record that `make` gives, unless the variable is not set or a
/// file that `source` runs is being run.
fn write(make: impl FnOnce(&mut Reporter) -> Option<String>) {
    let record = {
        let mut state = STATE.lock().expect("the report state");
        let reporting = state.variable && state.sourcing == 0;
        reporting.then(|| make(&mut state.reporter)).flatten()
    };
    if let Some(record) = record {
        mikros_rt::log!(Info, "{record}");
    }
}

/// msh starts to wait for a line from its terminal.
pub fn ready() {
    write(|r| Some(r.ready()));
}

/// The line editor returned `line` to be run.
pub fn accepted(line: &str) {
    write(|r| r.accept(line));
}

/// A job of msh becomes the foreground job of its terminal.
pub fn foreground() {
    write(|r| Some(r.foreground()));
}
