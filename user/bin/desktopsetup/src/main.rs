//! The graphical setup program of the first boot, which the compositor in
//! greeter mode starts while no user account exists (MIKSPEC-0104.R1): it
//! takes the steps of MIKSPEC-0104.R2 in order, the keyboard layout, the
//! time zone, the name of the computer and the first user, and exits with 0
//! once the person confirmed that the setup is complete.

#![cfg_attr(target_os = "mikros", feature(mikros_handles))]
#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

mod keyboard_file;
mod layouts;
mod model;
#[cfg(target_os = "mikros")]
mod program;
mod zones;

#[cfg(target_os = "mikros")]
fn main() -> std::process::ExitCode {
    program::run()
}

#[cfg(not(target_os = "mikros"))]
fn main() {}
