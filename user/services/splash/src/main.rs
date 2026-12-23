//! splash, the boot splash service (MIKSPEC-0106): the logo's animation, the
//! progress bar and, on Mikros, the service that draws them on a display.

#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

// The parts that the service will use are only tested until it runs.
#[cfg(test)]
mod animation;
#[cfg(test)]
mod bar;
#[cfg(test)]
mod bmp;
#[cfg(test)]
mod draw;
#[cfg(test)]
mod show;

fn main() {}
