//! The schema of the settings that an owner declares (MIKSPEC-0107): the
//! form of keys, the values and the bounds that a setting gives them, and
//! the checks of a schema file.

// Until the readers that use them are added, parts of the library are not
// used.
#![allow(dead_code)]
#![no_std]

extern crate alloc;

mod decimal;
mod key;
mod kinds;
mod options;
mod problem;
mod read;
mod setting;
mod value;

pub use key::{Key, KeyError, MAX_KEY};
pub use value::{Definition, Invalid, Kind, Options, Protection, Scope, Value};
