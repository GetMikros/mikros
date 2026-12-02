//! settingsvc, the settings service (MIKSPEC-0108.R1): `crc` is the
//! checksum of a generation, `store` what the service keeps, `codec` how a
//! generation holds it, and `disk` the generations in a folder
//! (MIKSPEC-0108.R4, MIKSPEC-0108.R5).

// Until the service module serves the store, nothing but the tests uses it.
#![allow(dead_code)]

mod codec;
mod crc;
mod disk;
mod engine;
mod store;
mod watch;

fn main() {}
