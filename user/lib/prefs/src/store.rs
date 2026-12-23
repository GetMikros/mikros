//! What the service keeps (MIKSPEC-0108.R3): the values of the three
//! layers, and the schemas that the registry registered.

use mikros_schema::Value;
use std::collections::BTreeMap;

/// The values of keys, by full key.
pub type Values = BTreeMap<String, Value>;

/// A file of a registered schema (MIKSPEC-0108.R26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaFile {
    pub name: String,
    pub data: Vec<u8>,
}

/// The schema that was registered for an owner, for every user or for one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub owner: String,
    pub user: u32,
    pub files: Vec<SchemaFile>,
    /// The `name` and the `icon` of the package manifest, which the page
    /// of the schema takes when it has none of its own (MIKSPEC-0107.R21).
    pub name: String,
    pub icon: String,
}

/// The whole store, which a generation holds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Store {
    /// The version of the catalog, which only grows (MIKSPEC-0108.R29).
    pub catalog_version: u64,
    /// The system defaults that an administrator set for every user.
    pub defaults: Values,
    /// The values of the keys of scope system.
    pub system: Values,
    /// The values of each user, by user ID.
    pub users: BTreeMap<u32, Values>,
    /// The registered schemas.
    pub schemas: Vec<Registered>,
}
