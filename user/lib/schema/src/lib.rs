//! The schema of the settings that an owner declares (MIKSPEC-0107): the
//! form of keys, the values and the bounds that a setting gives them.

#![no_std]

extern crate alloc;

mod key;
mod value;

pub use key::{Key, KeyError, MAX_KEY};
pub use value::{Definition, Invalid, Kind, Options, Protection, Scope, Value};
