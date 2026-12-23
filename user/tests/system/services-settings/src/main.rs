//! The settings service, as a system test, from the side of a program that
//! keeps preferences of its own: it stores and reads them, resets them, and
//! hears of a change as a watcher.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec;
use mikros_rt::Managed;
use mikros_rt::interfaces::__midl::endpoints;
use mikros_rt::interfaces::mikros::settings::{
    Admin, AdminClient, Change, Origin, Preferences, PreferencesClient, PreferencesEvent, Registry,
    RegistryClient, SettingsError, Source, Value,
};
use mikros_test::*;

mikros_rt::managed_main!(main);

const FOREVER: i64 = i64::MAX;

fn main(m: &Managed) -> i64 {
    mikros_test::run(
        m,
        &[
            ("stores_and_resets_text", stores_and_resets_text),
            ("tells_a_watcher_of_a_change", tells_a_watcher_of_a_change),
            (
                "refuses_the_registry_to_other_programs",
                refuses_the_registry_to_other_programs,
            ),
            (
                "refuses_the_admin_protocol_without_the_permission",
                refuses_the_admin_protocol_without_the_permission,
            ),
        ],
    )
}

/// A client of the settings service's `Preferences`.
fn preferences(s: &Own) -> Result<PreferencesClient> {
    let (client, server) = endpoints::<Preferences>().map_err(|_| Failure {
        what: "making a channel",
        status: 0,
    })?;

    let connected = s.services().connect(
        "mikros.settings.Preferences".into(),
        None,
        server.into_handle(),
        FOREVER,
    );
    ensure(
        "connecting to the preferences",
        matches!(connected, Ok(Ok(_))),
    )?;
    Ok(PreferencesClient::new(client))
}

fn text(key: &str, value: &str) -> Change {
    Change {
        key: key.into(),
        value: Value::Text(value.into()),
    }
}

/// A text that is stored is read back with the source of the user, and
/// after a reset the key is unknown again.
fn stores_and_resets_text(s: &Own) -> Result {
    let settings = preferences(s)?;
    ensure(
        "storing a text",
        matches!(
            settings.set(vec![text("note", "hello")], false, FOREVER),
            Ok(Ok(_))
        ),
    )?;

    let got = settings.get("note".into(), FOREVER);
    let Ok(Ok(got)) = got else {
        return ensure("reading the text", false);
    };
    ensure(
        "the text and its source",
        got.entry.value == Value::Text("hello".into()) && got.entry.source == Source::User,
    )?;

    ensure(
        "resetting the key",
        matches!(settings.reset(vec!["note".into()], FOREVER), Ok(Ok(_))),
    )?;
    ensure(
        "the key is unknown after a reset",
        matches!(
            settings.get("note".into(), FOREVER),
            Ok(Err(SettingsError::UnknownKey))
        ),
    )
}

/// A watcher hears of a change that its own connection made, with the
/// origin `SELF`.
fn tells_a_watcher_of_a_change(s: &Own) -> Result {
    let settings = preferences(s)?;
    ensure(
        "watching",
        matches!(settings.watch("".into(), FOREVER), Ok(Ok(_))),
    )?;
    ensure(
        "a transient change",
        matches!(
            settings.set(vec![text("live", "now")], true, FOREVER),
            Ok(Ok(_))
        ),
    )?;

    let event = settings.next_event(in_time());
    let Ok(PreferencesEvent::OnChanged(changed)) = event else {
        return ensure("an event", false);
    };
    ensure(
        "the event of the change",
        changed.origin == Origin::Self_
            && changed.entries.len() == 1
            && changed.entries[0].key == "live"
            && changed.entries[0].value == Value::Text("now".into()),
    )?;

    // The value goes back when the connection is gone, which a reset
    // makes certain of.
    ensure(
        "resetting the key",
        matches!(settings.reset(vec!["live".into()], FOREVER), Ok(Ok(_))),
    )
}

/// Only the package service and the accounts service use the registry: a
/// program that is neither has its connection closed, so that no call gets
/// an answer.
fn refuses_the_registry_to_other_programs(s: &Own) -> Result {
    let (client, server) = endpoints::<Registry>().map_err(|_| Failure {
        what: "making a channel",
        status: 0,
    })?;

    let connected = s.services().connect(
        "mikros.settings.Registry".into(),
        None,
        server.into_handle(),
        FOREVER,
    );
    ensure("connecting to the registry", matches!(connected, Ok(Ok(_))))?;

    let registry = RegistryClient::new(client);
    let answer =
        registry.register_schema("app.test".into(), 0, vec![], "".into(), "".into(), FOREVER);
    ensure(
        "no answer to a registration",
        matches!(answer, Err(_) | Ok(Err(_))),
    )?;
    let answer = registry.user_removed(1, FOREVER);
    ensure(
        "no answer to a removal of a user",
        matches!(answer, Err(_) | Ok(Err(_))),
    )
}

/// Only clients that hold `system.settings.manage` use the administrator's
/// protocol: for a program that does not, the connection is refused or
/// closed and no call gets an answer.
fn refuses_the_admin_protocol_without_the_permission(s: &Own) -> Result {
    let (client, server) = endpoints::<Admin>().map_err(|_| Failure {
        what: "making a channel",
        status: 0,
    })?;

    let connected = s.services().connect(
        "mikros.settings.Admin".into(),
        None,
        server.into_handle(),
        FOREVER,
    );
    if !matches!(connected, Ok(Ok(_))) {
        return Ok(());
    }

    let admin = AdminClient::new(client);
    let answer = admin.owners("".into(), FOREVER);
    ensure(
        "no answer to a list of the owners",
        matches!(answer, Err(_) | Ok(Err(_))),
    )
}
