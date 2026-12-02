//! The preferences of the settings service (MIKSPEC-0108): `store` is what
//! it keeps, `engine` resolves and changes the values of the layers,
//! `watch` keeps who watches which keys, and `rate` limits the calls that
//! change values quickly.

pub mod engine;
pub mod rate;
pub mod store;
pub mod watch;
