#![cfg_attr(target_os = "mikros", feature(mikros_handles))]

//! The library that apps use for their own preferences (MIKSPEC-0109):
//! `defaults` is what the schema of the app says without the service,
//! `cache` the last values that the service reported, `listeners` what the
//! app registered for keys, `link` when to connect again, `change` what a
//! change must satisfy, `outbox` the transient changes, `core` what they
//! make of one connection, `reply` the answer to a call, `shared` the
//! handle that an app uses, `memory` the backend for tests, `typed` keys
//! with a type, and, on Mikros, `remote` the connection to the service.

pub mod cache;
pub mod capi;
pub mod capi_watch;
pub mod change;
pub mod core;
pub mod defaults;
pub mod error;
pub mod link;
pub mod listeners;
pub mod memory;
pub mod outbox;
#[cfg(target_os = "mikros")]
pub mod remote;
pub mod reply;
pub mod shared;
pub mod typed;

pub use cache::{Cache, Change, Mode};
pub use core::{Action, Core, Poll};
pub use defaults::Defaults;
pub use error::{Error, Origin, Source, Value};
pub use link::Link;
pub use listeners::{Call, Listeners};
pub use memory::Memory;
pub use outbox::Outbox;
pub use reply::{Reply, ReplyTx};
pub use shared::{Backend, Settings, Subscription, WeakSettings};
pub use typed::{Batch, Key, Setting};

#[cfg(test)]
mod capi_tests;
#[cfg(test)]
mod capi_watch_tests;
#[cfg(test)]
mod memory_tests;
