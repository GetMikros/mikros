//! The client library of the settings service, as a system test, in a
//! program that uses the standard library: it opens the preferences of an
//! app, stores, reads and resets text, hears of its own changes, shares the
//! connection with a second handle, and makes a transient change. It exits
//! with 0 when every check passed, and otherwise with the number of the first
//! that failed.

#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

#[cfg(target_os = "mikros")]
mod program;

#[cfg(target_os = "mikros")]
fn main() -> std::process::ExitCode {
    program::main()
}

#[cfg(not(target_os = "mikros"))]
fn main() {}
