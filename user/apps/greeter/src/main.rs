//! The greeter, the login screen that the compositor starts in greeter
//! mode (MIKSPEC-0077.R10, MIKSPEC-0075.R34): it lists the users, asks for
//! a password and logs the user in through the `Login` protocol
//! (MIKSPEC-0075.R33), and offers to restart and to shut down by calling
//! the service manager's `Control` itself.

#![cfg_attr(target_os = "mikros", feature(mikros_handles))]
#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

mod model;
#[cfg(target_os = "mikros")]
mod program;

#[cfg(target_os = "mikros")]
fn main() -> std::process::ExitCode {
    program::run()
}

#[cfg(not(target_os = "mikros"))]
fn main() {}
