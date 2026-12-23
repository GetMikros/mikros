//! The Settings app (MIKSPEC-0105): the rows of its pages, the search over
//! them, and the connection to the compositor's `mikros_settings_v1`
//! through which it reads and changes the settings (MIKSPEC-0076.R37).

#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

// The parts that the program will use are only tested until it runs.
#[cfg(test)]
mod about;
#[cfg(test)]
mod model;
#[cfg(test)]
mod protocol;
#[cfg(test)]
mod rows;
#[cfg(test)]
mod session;

#[cfg(not(target_os = "mikros"))]
fn main() {}

#[cfg(target_os = "mikros")]
fn main() {}
