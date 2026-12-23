//! Between the types of the protocol and those of the core.

use mikros_prefs::engine::{Entry, Error, KeyInfo, Source};
use mikros_prefs::watch::Origin;
use mikros_rt::interfaces::mikros::settings as wire;
use mikros_schema::{Kind, Protection, Scope, Value};

/// The value of a request, which is refused when it is of a member that
/// this version does not know.
pub fn value_in(value: &wire::Value) -> Result<Value, wire::SettingsError> {
    Ok(match value {
        wire::Value::Boolean(b) => Value::Bool(*b),
        wire::Value::Integer(i) => Value::Int(*i),
        wire::Value::Number(n) => Value::Number(*n),
        wire::Value::Text(t) => Value::Text(t.clone()),
        wire::Value::List(l) => Value::List(l.clone()),
        wire::Value::Unknown(_) => return Err(wire::SettingsError::InvalidValue),
    })
}

pub fn value_out(value: &Value) -> wire::Value {
    match value {
        Value::Bool(b) => wire::Value::Boolean(*b),
        Value::Int(i) => wire::Value::Integer(*i),
        Value::Number(n) => wire::Value::Number(*n),
        Value::Text(t) => wire::Value::Text(t.clone()),
        Value::List(l) => wire::Value::List(l.clone()),
    }
}

pub fn source_out(source: Source) -> wire::Source {
    match source {
        Source::Default => wire::Source::Default,
        Source::System => wire::Source::System,
        Source::User => wire::Source::User,
    }
}

pub fn origin_out(origin: Origin) -> wire::Origin {
    match origin {
        Origin::Initial => wire::Origin::Initial,
        Origin::SelfMade => wire::Origin::Self_,
        Origin::Other => wire::Origin::Other,
    }
}

pub fn error_out(error: Error) -> wire::SettingsError {
    match error {
        Error::UnknownKey => wire::SettingsError::UnknownKey,
        Error::InvalidValue => wire::SettingsError::InvalidValue,
        Error::NotAllowed => wire::SettingsError::NotAllowed,
        Error::Denied => wire::SettingsError::Denied,
        Error::NoSpace => wire::SettingsError::NoSpace,
        Error::Unavailable => wire::SettingsError::Unavailable,
        Error::NoResources => wire::SettingsError::NoResources,
    }
}

pub fn entry_out(entry: &Entry) -> wire::Entry {
    wire::Entry {
        key: entry.key.clone(),
        value: value_out(&entry.value),
        source: source_out(entry.source),
    }
}

pub fn entries_out(entries: &[Entry]) -> Vec<wire::Entry> {
    entries.iter().map(entry_out).collect()
}

/// The changes of a request as the core takes them.
pub fn changes_in(changes: &[wire::Change]) -> Result<Vec<(String, Value)>, wire::SettingsError> {
    changes
        .iter()
        .map(|c| Ok((c.key.clone(), value_in(&c.value)?)))
        .collect()
}

/// The entries of an event for an administrator: a key whose reading a
/// permission protects has no value (MIKSPEC-0108.R12).
pub fn admin_entries_out(entries: &[Entry], shown: impl Fn(&str) -> bool) -> Vec<wire::AdminEntry> {
    entries
        .iter()
        .map(|e| wire::AdminEntry {
            key: e.key.clone(),
            value: shown(&e.key).then(|| value_out(&e.value)),
            source: source_out(e.source),
        })
        .collect()
}

fn value_type_out(kind: &Kind) -> wire::ValueType {
    match kind {
        Kind::Bool => wire::ValueType::Bool,
        Kind::Int { .. } => wire::ValueType::Int,
        Kind::Number { .. } => wire::ValueType::Number,
        Kind::String { .. } => wire::ValueType::String,
        Kind::Enum { .. } => wire::ValueType::Enum,
        Kind::MultiEnum { .. } => wire::ValueType::MultiEnum,
        Kind::Color { .. } => wire::ValueType::Color,
    }
}

pub fn scope_out(scope: Scope) -> wire::Scope {
    match scope {
        Scope::User => wire::Scope::User,
        Scope::System => wire::Scope::System,
    }
}

pub fn protection_out(protection: Protection) -> wire::Protection {
    match protection {
        Protection::Open => wire::Protection::Open,
        Protection::Admin => wire::Protection::Admin,
    }
}

/// What `Get` and `List` say of a key.
pub fn key_info_out(info: &KeyInfo) -> wire::KeyInfo {
    let def = &info.def;
    let (value, source) = match &info.value {
        Some((value, source)) => (Some(value_out(value)), source_out(*source)),
        None => (None, wire::Source::Default),
    };

    wire::KeyInfo {
        key: def.key.clone(),
        scope: scope_out(def.scope),
        protection: protection_out(def.protection),
        hidden: def.hidden,
        owner_backed: def.owner_backed,
        r#type: value_type_out(&def.kind),
        value,
        source,
    }
}
