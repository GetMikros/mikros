//! The schema that applies to a user: the one registered for the user, else
//! the one for every user, else the base copy (MIKSPEC-0108.R30).

use super::support::*;
use super::*;
use crate::store::SchemaFile;
use crate::watch;
use mikros_schema::Value;

/// A schema file of `owner` with one key, `key`, from 0 to `max`.
fn schema(owner: &str, key: &str, max: i64) -> Vec<SchemaFile> {
    let setting = format!("  - {{key: {key}, type: int, default: 1, min: 0, max: {max}}}\n");
    let text = format!("version: 1\nowner: {owner}\nsettings:\n{setting}");
    vec![SchemaFile {
        name: "settings.yaml".into(),
        data: text.into_bytes(),
    }]
}

fn fresh() -> (Engine, Fake) {
    let fake = Fake::default();
    (Engine::new(Store::default(), Box::new(fake.clone())), fake)
}

fn register(engine: &mut Engine, owner: &str, user: u32, key: &str, max: i64) {
    engine
        .register(owner, user, schema(owner, key, max), "", "")
        .unwrap();
}

#[test]
fn owners_lists_those_with_a_schema_that_applies_to_the_user() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 9);
    register(&mut engine, "app.b", 1, "size", 9);
    assert!(engine.load_base("app.c", &schema("app.c", "size", 9)[0].data, &[]));

    let names = |user| engine.owners(user, "").0;
    assert_eq!(names(1), ["app.a", "app.b", "app.c"]);
    assert_eq!(names(2), ["app.a", "app.c"]);
    assert_eq!(engine.owners(2, "app.a"), (vec!["app.c".to_string()], true));
}

#[test]
fn the_system_defaults_are_checked_against_the_schema_for_every_user() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 100);
    register(&mut engine, "app.a", 1, "size", 9);

    let big = [("app.a/size".to_string(), Some(Value::Int(50)))];
    assert_eq!(engine.admin_validate(1, &big, true), Ok(()));
    // A change of the user's own value is checked against its schema.
    assert_eq!(
        engine.admin_validate(1, &big, false),
        Err(Error::InvalidValue)
    );
    assert_eq!(engine.admin_validate(2, &big, false), Ok(()));
}

#[test]
fn a_value_for_a_key_that_the_schema_that_applies_does_not_declare_is_kept_and_not_served() {
    let (mut engine, fake) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 100);
    let one = client(1, "app.a");
    engine
        .set(&one, &[("size".to_string(), Value::Int(40))])
        .unwrap();

    // A schema for the user that declares another key.
    register(&mut engine, "app.a", 1, "other", 9);
    assert_eq!(engine.get(&one, "size"), Err(Error::UnknownKey));
    let shown: Vec<String> = watch::initial(&mut engine, &one, "")
        .unwrap()
        .into_iter()
        .flatten()
        .map(|e| e.key)
        .collect();
    assert_eq!(shown, ["other"]);
    assert!(engine.get(&client(2, "app.a"), "other").is_err());

    // The value is still in the store.
    let kept = fake.written.borrow().last().unwrap().users[&1].clone();
    assert_eq!(kept["app.a/size"], Value::Int(40));

    // And it is served again when the schema that applies declares the key.
    engine.unregister("app.a", 1, true).unwrap();
    assert_eq!(engine.get(&one, "size").unwrap().value, Value::Int(40));
}

#[test]
fn a_schema_for_one_user_changes_what_applies_to_that_user_only() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", 1, "size", 9);

    assert!(engine.applying_changed("app.a", 1, 1));
    assert!(!engine.applying_changed("app.a", 1, 2));
}

#[test]
fn a_schema_for_every_user_changes_what_applies_to_the_users_without_their_own() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", 1, "size", 9);
    register(&mut engine, "app.b", 2, "size", 9);

    // User 1 has its own schema for app.a, which the one for every user
    // does not replace, and has none for app.b.
    assert!(!engine.applying_changed("app.a", ALL_USERS, 1));
    assert!(engine.applying_changed("app.a", ALL_USERS, 2));
    assert!(engine.applying_changed("app.b", ALL_USERS, 1));
    assert!(!engine.applying_changed("app.b", ALL_USERS, 2));
    assert!(engine.applying_changed("app.z", ALL_USERS, 3));
}

#[test]
fn a_watch_of_an_administrator_gets_the_keys_of_the_owner_under_its_prefix_only() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 9);
    register(&mut engine, "app.b", ALL_USERS, "size", 9);

    let keys = |engine: &mut Engine, prefix: &str| -> Vec<String> {
        let found = engine.admin_owner_entries(1, "app.a", prefix);
        found.into_iter().map(|(key, _)| key).collect()
    };
    assert_eq!(keys(&mut engine, ""), ["app.a/size"]);
    assert_eq!(keys(&mut engine, "app.a/"), ["app.a/size"]);
    assert_eq!(keys(&mut engine, "app.a/si"), ["app.a/size"]);
    // A watch of another owner's keys, or of keys that the owner has none
    // of, gets nothing.
    assert!(keys(&mut engine, "app.b/").is_empty());
    assert!(keys(&mut engine, "app.a/other").is_empty());
}

#[test]
fn a_watch_of_an_app_gets_entries_only_for_its_own_keys() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 9);
    register(&mut engine, "app.b", ALL_USERS, "size", 9);

    let own = client(1, "app.a");
    let groups = watch::initial_of_owner(&mut engine, &own, "app.a", "").unwrap();
    let keys: Vec<String> = groups.into_iter().flatten().map(|e| e.key).collect();
    assert_eq!(keys, ["size"]);

    // A change of the schema of another owner is no business of this watch.
    let none = watch::initial_of_owner(&mut engine, &own, "app.b", "").unwrap();
    assert!(none.is_empty());
}

#[test]
fn get_schema_fails_when_no_schema_applies_to_the_user() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", 1, "size", 9);

    assert!(engine.schema_text(1, "app.a").is_some());
    assert!(engine.schema_text(2, "app.a").is_none());
}

#[test]
fn a_system_default_that_does_not_fit_the_schema_that_applies_counts_as_absent() {
    use crate::engine::Source;

    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 100);
    register(&mut engine, "app.a", 1, "size", 9);
    engine
        .set_default(&[("app.a/size".to_string(), Value::Int(50))])
        .unwrap();
    let _ = engine.take_log();

    // User 1 has a schema where 50 is out of range: the default of that
    // schema, from the source DEFAULT.
    let (one, two) = (client(1, "app.a"), client(2, "app.a"));
    let entry = engine.get(&one, "size").unwrap();
    assert_eq!(
        (entry.value, entry.source),
        (Value::Int(1), Source::Default)
    );
    // Their own value wins.
    engine
        .set(&one, &[("size".to_string(), Value::Int(5))])
        .unwrap();
    let entry = engine.get(&one, "size").unwrap();
    assert_eq!((entry.value, entry.source), (Value::Int(5), Source::User));
    // The user whose schema it fits reads it.
    let entry = engine.get(&two, "size").unwrap();
    assert_eq!(
        (entry.value, entry.source),
        (Value::Int(50), Source::System)
    );
}

#[test]
fn a_system_default_that_does_not_fit_is_logged_once_for_each_key_and_user() {
    let (mut engine, _) = fresh();
    register(&mut engine, "app.a", ALL_USERS, "size", 100);
    register(&mut engine, "app.a", 1, "size", 9);
    register(&mut engine, "app.a", 3, "size", 9);
    engine
        .set_default(&[("app.a/size".to_string(), Value::Int(50))])
        .unwrap();
    let _ = engine.take_log();

    for _ in 0..3 {
        engine.get(&client(1, "app.a"), "size").unwrap();
    }
    engine.get(&client(3, "app.a"), "size").unwrap();
    engine.get(&client(2, "app.a"), "size").unwrap();

    let log = engine.take_log();
    let lines: Vec<&String> = log.iter().filter(|l| l.contains("app.a/size")).collect();
    // Once for user 1, once for user 3, and none for user 2.
    assert_eq!(lines.len(), 2, "{log:?}");
}
