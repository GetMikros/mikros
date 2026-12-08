use super::super::support::*;
use super::*;
use crate::engine::WriteError;
use mikros_schema::Protection;

/// An engine for `app.a` with an open key, a hidden key, a key of the
/// system, an administrator's key, a key that is read protected and a key
/// that its owner keeps.
fn admin_engine() -> (Engine, Fake) {
    let fake = Fake::default();
    let mut engine = Engine::new(Store::default(), Box::new(fake.clone()));
    let mut declared = Declared::new();

    let mut hidden = int("app.a/hidden", 1);
    hidden.hidden = true;
    let mut system = int("app.a/limit", 5);
    system.scope = Scope::System;
    system.protection = Protection::Admin;
    let mut admin = int("app.a/admin", 2);
    admin.protection = Protection::Admin;
    let mut secret = int("app.a/secret", 3);
    secret.read_permission = Some("user.secret.read".into());
    let mut owned = int("app.a/owned", 4);
    owned.owner_backed = true;

    for d in [int("app.a/size", 10), hidden, system, admin, secret, owned] {
        declared.insert(d.key.clone(), d);
    }
    engine.set_schema("app.a", ALL_USERS, declared);
    (engine, fake)
}

fn change(key: &str, value: i64) -> Vec<(String, Value)> {
    vec![(key.to_string(), Value::Int(value))]
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn value_of(engine: &mut Engine, user: u32, key: &str) -> (Value, Source) {
    engine.admin_get(user, key).unwrap().value.unwrap()
}

#[test]
fn get_says_what_a_key_is_and_hides_what_it_must() {
    let (mut engine, _) = admin_engine();
    let info = engine.admin_get(1, "app.a/size").unwrap();
    assert_eq!(info.value, Some((Value::Int(10), Source::Default)));
    assert!(!info.def.hidden && !info.def.owner_backed);

    assert!(engine.admin_get(1, "app.a/hidden").unwrap().def.hidden);
    // Read protected and owner-backed keys give no value.
    assert_eq!(engine.admin_get(1, "app.a/secret").unwrap().value, None);
    assert_eq!(engine.admin_get(1, "app.a/owned").unwrap().value, None);
    assert_eq!(engine.admin_get(1, "app.a/none"), Err(Error::UnknownKey));
    assert_eq!(engine.admin_get(1, "app.b/size"), Err(Error::UnknownKey));
}

#[test]
fn get_many_answers_in_the_order_asked() {
    let (mut engine, _) = admin_engine();
    let asked = keys(&["app.a/size", "app.a/admin"]);
    let infos = engine.admin_get_many(1, &asked).unwrap();
    assert_eq!(infos[0].def.key, "app.a/size");
    assert_eq!(infos[1].def.key, "app.a/admin");

    let missing = keys(&["app.a/size", "app.a/none"]);
    assert_eq!(engine.admin_get_many(1, &missing), Err(Error::UnknownKey));
}

#[test]
fn list_includes_hidden_keys_in_order_and_owners_are_in_order() {
    let (mut engine, _) = admin_engine();
    let (all, last) = engine.admin_list(1, "app.a", "").unwrap();
    let names: Vec<&str> = all.iter().map(|k| k.def.key.as_str()).collect();
    let expected = [
        "app.a/admin",
        "app.a/hidden",
        "app.a/limit",
        "app.a/owned",
        "app.a/secret",
        "app.a/size",
    ];
    assert_eq!(names, expected);
    assert!(last);

    let (rest, _) = engine.admin_list(1, "app.a", "app.a/owned").unwrap();
    assert_eq!(rest.len(), 2);
    assert_eq!(engine.admin_list(1, "app.z", ""), Err(Error::UnknownKey));

    assert_eq!(engine.owners(1, ""), (vec!["app.a".to_string()], true));
    assert_eq!(engine.owners(1, "app.a"), (vec![], true));
}

#[test]
fn set_changes_the_value_of_the_user_or_of_the_system() {
    let (mut engine, fake) = admin_engine();

    let notices = engine.admin_set(1, &change("app.a/size", 40)).unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].user, Some(1));
    let written = fake.written.borrow().last().unwrap().users[&1]["app.a/size"].clone();
    assert_eq!(written, Value::Int(40));
    // Another user is not changed.
    assert_eq!(value_of(&mut engine, 2, "app.a/size").0, Value::Int(10));

    // A key of the system has one value for every user.
    let notices = engine.admin_set(1, &change("app.a/limit", 50)).unwrap();
    assert_eq!(notices[0].user, None);
    assert_eq!(value_of(&mut engine, 2, "app.a/limit").0, Value::Int(50));

    // Keys of an administrator and of the system can be set here.
    assert!(engine.admin_set(1, &change("app.a/admin", 9)).is_ok());
}

#[test]
fn set_refuses_what_is_not_valid_or_kept_by_an_owner_and_changes_nothing() {
    let (mut engine, fake) = admin_engine();
    assert_eq!(
        engine.admin_set(1, &change("app.a/owned", 1)),
        Err(Error::NotAllowed)
    );
    assert_eq!(
        engine.admin_set(1, &change("app.a/size", 500)),
        Err(Error::InvalidValue)
    );
    assert_eq!(
        engine.admin_set(1, &change("app.a/none", 1)),
        Err(Error::UnknownKey)
    );

    let mixed = vec![
        ("app.a/size".to_string(), Value::Int(40)),
        ("app.a/hidden".to_string(), Value::Int(500)),
    ];
    assert_eq!(engine.admin_set(1, &mixed), Err(Error::InvalidValue));
    assert!(fake.written.borrow().is_empty());
}

#[test]
fn reset_falls_back_and_says_what_changed() {
    let (mut engine, _) = admin_engine();
    engine.admin_set(1, &change("app.a/size", 40)).unwrap();
    engine.admin_set(1, &change("app.a/limit", 50)).unwrap();

    let notices = engine
        .admin_reset(1, &keys(&["app.a/size", "app.a/limit"]))
        .unwrap();
    assert_eq!(notices.len(), 2);
    assert_eq!(notices[0].value, Value::Int(10));
    assert_eq!(notices[1].value, Value::Int(5));
    assert_eq!(notices[1].source, Source::Default);
}

#[test]
fn system_defaults_are_for_keys_of_scope_user_and_every_user() {
    let (mut engine, _) = admin_engine();
    let changed = engine.set_default(&change("app.a/size", 20)).unwrap();
    assert_eq!(changed, ["app.a/size"]);
    for user in [1, 2] {
        assert_eq!(
            value_of(&mut engine, user, "app.a/size"),
            (Value::Int(20), Source::System)
        );
    }

    // A key of the system, an owner's key and a bad value are refused.
    assert_eq!(
        engine.set_default(&change("app.a/limit", 6)),
        Err(Error::InvalidValue)
    );
    assert_eq!(
        engine.set_default(&change("app.a/owned", 6)),
        Err(Error::NotAllowed)
    );
    assert_eq!(
        engine.set_default(&change("app.a/size", 600)),
        Err(Error::InvalidValue)
    );

    engine.reset_default(&keys(&["app.a/size"])).unwrap();
    assert_eq!(value_of(&mut engine, 1, "app.a/size").1, Source::Default);
    assert_eq!(
        engine.reset_default(&keys(&["app.a/limit"])),
        Err(Error::InvalidValue)
    );
}

#[test]
fn a_failed_write_changes_nothing() {
    let (mut engine, fake) = admin_engine();
    fake.fail.set(Some(WriteError::NoSpace));
    assert_eq!(
        engine.admin_set(1, &change("app.a/size", 40)),
        Err(Error::NoSpace)
    );
    assert_eq!(
        engine.set_default(&change("app.a/size", 40)),
        Err(Error::NoSpace)
    );
    assert_eq!(value_of(&mut engine, 1, "app.a/size").1, Source::Default);
}

#[test]
fn says_which_changes_take_the_write_permission() {
    let (engine, _) = admin_engine();

    assert_eq!(engine.protected_key(1, &keys(&["app.a/size"]), false), None);
    let mixed = keys(&["app.a/size", "app.a/admin", "app.a/limit"]);
    assert_eq!(
        engine.protected_key(1, &mixed, false),
        Some("app.a/admin".to_string())
    );
    let system = keys(&["app.a/limit"]);
    assert_eq!(
        engine.protected_key(1, &system, false),
        Some("app.a/limit".to_string())
    );

    // A change of the system defaults always does.
    let open = keys(&["app.a/size"]);
    assert_eq!(
        engine.protected_key(1, &open, true),
        Some("app.a/size".to_string())
    );
    assert!(engine.read_protected(1, "app.a/secret"));
    assert!(!engine.read_protected(1, "app.a/size"));
}
