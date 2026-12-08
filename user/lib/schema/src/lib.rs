//! The schema of the settings that an owner declares (MIKSPEC-0107): the
//! form of keys, the values and the bounds that a setting gives them, and
//! the checks of a schema file.

#![no_std]

extern crate alloc;

mod decimal;
mod file;
mod key;
mod kinds;
mod l10n;
mod l10n_text;
mod layout;
mod members;
mod options;
mod pages;
mod problem;
mod read;
mod setting;
mod value;

#[cfg(test)]
mod l10n_tests;
#[cfg(test)]
mod l10n_text_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod pages_tests;
#[cfg(test)]
mod tests;

pub use file::{Parsed, Schema, Source, parse};
pub use key::{Key, KeyError, MAX_KEY};
pub use l10n::{Against, check as check_l10n};
pub use l10n_text::{Selected, is_id_of, select as select_l10n};
pub use layout::{Entry, NoteLevel, Section, split_place};
pub use options::{Choices, Opt};
pub use pages::{Page, PageSection, Pages, check as check_pages, ids as page_ids};
pub use problem::{Code, Problem};
pub use setting::{Condition, OwnerMethod, Setting, View};
pub use value::{Definition, Invalid, Kind, Options, Protection, Scope, Value};
