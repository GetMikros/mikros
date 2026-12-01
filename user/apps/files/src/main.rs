//! Files, the default shell (MIKSPEC-0077.R9). For now it has one part, the
//! `desktop` (MIKSPEC-0075.R22), which shows the wallpaper
//! (MIKSPEC-0075.R43); started with `--desktop`.

#![cfg_attr(target_os = "mikros", feature(mikros_handles))]
#![cfg_attr(not(target_os = "mikros"), allow(dead_code))]

mod desktop;
mod image;
#[cfg(target_os = "mikros")]
mod program;
mod protocol;
// The taskbar's model is used by the tests until its part draws it.
#[cfg(test)]
mod taskbar;
mod wire;

#[cfg(target_os = "mikros")]
fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--desktop") {
        return program::run();
    }
    // The windows of Files come later.
    std::process::ExitCode::SUCCESS
}

#[cfg(not(target_os = "mikros"))]
fn main() {}
