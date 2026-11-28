//! The part of the setup that runs on Mikros: the services that it calls
//! and the screens that it draws with Elegance (MIKSPEC-0066.R24).

mod data;
mod screen;
mod services;

use std::process::ExitCode;

/// The exit status when a user exists already, or the accounts service
/// cannot say that none does: the setup does nothing then.
const NOT_NEEDED: u8 = 2;

pub fn run() -> ExitCode {
    // Before the first step: the keyboard file, the time zone and the host
    // name are written without asking, so nothing is written when a user
    // exists, and the compositor starts the greeter then (MIKSPEC-0104.R1).
    match services::user_exists() {
        Ok(false) => {}
        Ok(true) | Err(_) => return ExitCode::from(NOT_NEEDED),
    }
    screen::run()
}
