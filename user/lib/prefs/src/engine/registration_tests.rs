//! The schemas for one user and for every user, the floor that a base copy
//! sets for a registration, and the versions of the catalog
//! (MIKSPEC-0108.R24, MIKSPEC-0108.R25).

use super::support::*;
use super::*;
use crate::store::SchemaFile;
use mikros_schema::Value;

fn text(version: u32, default: i64) -> String {
    let setting = format!("  - {{key: size, type: int, default: {default}, min: 0, max: 100}}\n");
    format!("version: 1\nowner: app.a\nschema_version: {version}\nsettings:\n{setting}")
}

fn files(version: u32, default: i64) -> Vec<SchemaFile> {
    let data = text(version, default).into_bytes();
    vec![SchemaFile {
        name: "settings.yaml".into(),
        data,
    }]
}

fn fresh() -> Engine {
    Engine::new(Store::default(), Box::new(Fake::default()))
}

fn size(engine: &mut Engine, user: u32) -> Value {
    engine.get(&client(user, "app.a"), "size").unwrap().value
}

#[test]
fn a_base_copy_is_the_floor_of_the_version_of_a_registration_for_every_user() {
    let mut engine = fresh();
    assert!(engine.load_base("app.a", text(5, 10).as_bytes(), &[]));

    assert_eq!(
        engine.register("app.a", ALL_USERS, files(4, 10), "", ""),
        Err(Error::InvalidValue)
    );
    assert!(
        engine
            .register("app.a", ALL_USERS, files(5, 10), "", "")
            .is_ok()
    );

    // With a schema registered the floor is that schema.
    assert_eq!(
        engine.register("app.a", ALL_USERS, files(4, 10), "", ""),
        Err(Error::InvalidValue)
    );
    assert!(
        engine
            .register("app.a", ALL_USERS, files(6, 10), "", "")
            .is_ok()
    );
}

#[test]
fn a_registration_for_one_user_is_compared_with_the_schema_of_that_user() {
    let mut engine = fresh();
    engine
        .register("app.a", ALL_USERS, files(5, 10), "", "")
        .unwrap();

    // The schema for every user does not set a floor for one user.
    assert!(engine.register("app.a", 1, files(2, 20), "", "").is_ok());
    assert_eq!(
        engine.register("app.a", 1, files(1, 20), "", ""),
        Err(Error::InvalidValue)
    );
    assert!(engine.register("app.a", 2, files(1, 30), "", "").is_ok());
}

#[test]
fn a_schema_for_one_user_applies_to_that_user_instead_of_the_other_schemas() {
    let mut engine = fresh();
    engine.load_base("app.a", text(1, 10).as_bytes(), &[]);
    engine.register("app.a", 1, files(1, 20), "", "").unwrap();

    assert_eq!(size(&mut engine, 1), Value::Int(20));
    assert_eq!(size(&mut engine, 2), Value::Int(10));

    engine
        .register("app.a", ALL_USERS, files(2, 30), "", "")
        .unwrap();
    assert_eq!(size(&mut engine, 1), Value::Int(20));
    assert_eq!(size(&mut engine, 2), Value::Int(30));

    // When it goes, the schema for every user applies to the user again.
    engine.unregister("app.a", 1, true).unwrap();
    assert_eq!(size(&mut engine, 1), Value::Int(30));
}

#[test]
fn the_base_copy_applies_to_a_user_again_when_the_schema_of_that_user_goes() {
    let mut engine = fresh();
    engine.load_base("app.a", text(1, 10).as_bytes(), &[]);
    engine.register("app.a", 1, files(1, 20), "", "").unwrap();
    assert_eq!(size(&mut engine, 1), Value::Int(20));

    engine.unregister("app.a", 1, true).unwrap();
    assert_eq!(size(&mut engine, 1), Value::Int(10));
}

#[test]
fn a_schema_for_one_user_is_not_in_the_catalog_and_does_not_change_its_version() {
    let mut engine = fresh();
    engine.bump_catalog().unwrap();
    let start = engine.catalog_version();

    engine.register("app.a", 1, files(1, 20), "", "").unwrap();
    assert_eq!(engine.catalog_version(), start);
    assert!(engine.catalog().settings.is_empty());

    engine.unregister("app.a", 1, true).unwrap();
    assert_eq!(engine.catalog_version(), start);
}

#[test]
fn a_registration_and_a_removal_for_every_user_make_the_version_greater() {
    let mut engine = fresh();
    engine.bump_catalog().unwrap();
    let start = engine.catalog_version();

    engine
        .register("app.a", ALL_USERS, files(1, 10), "", "")
        .unwrap();
    assert_eq!(engine.catalog_version(), start + 1);
    assert_eq!(engine.catalog().settings.len(), 1);

    engine.unregister("app.a", ALL_USERS, true).unwrap();
    assert_eq!(engine.catalog_version(), start + 2);
    assert!(engine.catalog().settings.is_empty());
}

#[test]
fn the_base_copy_is_in_the_catalog_again_after_the_schema_for_every_user_goes() {
    let mut engine = fresh();
    engine.bump_catalog().unwrap();
    engine
        .register("app.a", ALL_USERS, files(1, 10), "", "")
        .unwrap();
    let registered = engine.catalog_version();

    engine.unregister("app.a", ALL_USERS, true).unwrap();
    assert!(engine.load_base("app.a", text(1, 15).as_bytes(), &[]));

    let catalog = engine.catalog();
    assert!(catalog.version > registered);
    assert_eq!(catalog.settings.len(), 1);
    assert_eq!(catalog.settings[0].default, Value::Int(15));
}

#[test]
fn a_removed_user_loses_the_schemas_registered_for_that_user() {
    let fake = Fake::default();
    let mut engine = Engine::new(Store::default(), Box::new(fake.clone()));
    engine.bump_catalog().unwrap();
    engine
        .register("app.a", ALL_USERS, files(1, 10), "", "")
        .unwrap();
    engine.register("app.a", 1, files(1, 20), "", "").unwrap();
    let version = engine.catalog_version();

    engine.user_removed(1).unwrap();
    assert_eq!(size(&mut engine, 1), Value::Int(10));
    assert_eq!(engine.catalog_version(), version);

    // Nothing for the user is stored, and the schema for every user is.
    let stored = fake.written.borrow().last().unwrap().schemas.clone();
    assert!(stored.iter().all(|r| r.user != 1));
    assert!(stored.iter().any(|r| r.user == ALL_USERS));
}

#[test]
fn the_name_and_the_icon_of_the_manifest_are_stored_with_the_schema() {
    let fake = Fake::default();
    let mut engine = Engine::new(Store::default(), Box::new(fake.clone()));
    engine
        .register("app.a", ALL_USERS, files(1, 10), "Alpha", "icons/a.svg")
        .unwrap();

    let stored = fake.written.borrow().last().unwrap().schemas.clone();
    assert_eq!(
        (&*stored[0].name, &*stored[0].icon),
        ("Alpha", "icons/a.svg")
    );
}
