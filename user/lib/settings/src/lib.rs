//! The library that apps use for their own preferences (MIKSPEC-0109):
//! `defaults` is what the schema of the app says without the service,
//! `cache` the last values that the service reported, `listeners` what the
//! app registered for keys, `link` when to connect again, `change` what a
//! change must satisfy, and `outbox` the transient changes.

pub mod cache;
pub mod change;
pub mod defaults;
pub mod error;
pub mod link;
pub mod listeners;
pub mod outbox;

pub use cache::{Cache, Change, Mode};
pub use defaults::Defaults;
pub use error::{Error, Origin, Source, Value};
pub use link::Link;
pub use listeners::{Call, Listeners};
pub use outbox::Outbox;
