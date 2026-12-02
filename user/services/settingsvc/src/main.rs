//! settingsvc, the settings service (MIKSPEC-0108.R1): `crc` is the
//! checksum of a generation, `store` what the service keeps, `codec` how a
//! generation holds it, and `disk` the generations in a folder
//! (MIKSPEC-0108.R4, MIKSPEC-0108.R5).

// Until the service module serves the store, nothing but the tests uses it.
#![cfg_attr(target_os = "mikros", feature(mikros_handles))]
#![allow(dead_code)]

mod codec;
mod crc;
mod disk;
mod engine;
mod rate;
#[cfg(target_os = "mikros")]
mod service;
mod store;
mod watch;

#[cfg(target_os = "mikros")]
fn main() -> std::process::ExitCode {
    service::main()
}

#[cfg(not(target_os = "mikros"))]
fn main() {}
