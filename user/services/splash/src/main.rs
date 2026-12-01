//! splash, the boot splash service (MIKSPEC-0106): the logo's animation, the
//! progress bar and, on Mikros, the service that draws them on a display.

#![cfg_attr(target_os = "mikros", feature(mikros_handles))]
#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

mod animation;
mod bar;

fn main() {}
