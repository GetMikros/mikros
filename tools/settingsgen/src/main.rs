//! The program that turns the `settings.yaml` of an app into the typed
//! accessors that its code uses (MIKSPEC-0109.R8, MIKSPEC-0109.R12).

// The parts that the commands use come with them.
#![cfg_attr(not(test), allow(dead_code))]

mod accessor;
mod literal;
mod names;
mod rust;

fn main() {}
