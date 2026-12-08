//! The version of the catalog, which a file of its own holds and which does
//! not fall when the store is recovered (MIKSPEC-0108.R28).

use super::support::*;
use super::*;
use crate::store::SchemaFile;

fn files(owner: &str) -> Vec<SchemaFile> {
    let setting = "  - {key: size, type: int, default: 1, min: 0, max: 9}\n";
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

#[test]
fn a_start_takes_the_version_of_the_file_plus_one_or_the_clock_without_one() {
    let (mut engine, fake) = fresh();
    engine.start_catalog(Some(41), 1_000, 5).unwrap();
    assert_eq!(engine.catalog_version(), 42);
    assert_eq!(*fake.versions.borrow(), [42]);

    let (mut engine, fake) = fresh();
    engine.start_catalog(None, 1_700_000_000_123, 5).unwrap();
    assert_eq!(engine.catalog_version(), 1_700_000_000_123);
    assert_eq!(*fake.versions.borrow(), [1_700_000_000_123]);
}

#[test]
fn a_start_that_cannot_write_the_file_still_has_the_greater_version() {
    let (mut engine, fake) = fresh();
    fake.fail_version.set(Some(WriteError::Unavailable));

    assert_eq!(
        engine.start_catalog(Some(41), 0, 7_000_000_000),
        Err(Error::Unavailable)
    );
    // The version in use is the random one, so that a restart from the file
    // as it was, which gives 42, does not give it again.
    assert_eq!(engine.catalog_version(), 7_000_000_000);
    assert!(!engine.catalog_file_current());
}

#[test]
fn the_file_is_current_again_when_a_change_that_grows_the_version_writes_it() {
    let (mut engine, fake) = fresh();
    fake.fail_version.set(Some(WriteError::Unavailable));
    let _ = engine.start_catalog(Some(41), 0, 7_000_000_000);

    fake.fail_version.set(None);
    engine
        .register("app.a", ALL_USERS, files("app.a"), "", "")
        .unwrap();
    assert!(engine.catalog_file_current());
    assert_eq!(engine.catalog_version(), 7_000_000_001);
    assert_eq!(*fake.versions.borrow(), [7_000_000_001]);
}

#[test]
fn the_file_is_current_after_a_start_that_wrote_it() {
    let (mut engine, _) = fresh();
    assert!(engine.catalog_file_current());
    engine.start_catalog(Some(1), 0, 5).unwrap();
    assert!(engine.catalog_file_current());
}

#[test]
fn an_older_generation_does_not_lower_the_version_of_the_file() {
    // The store that was recovered says 3, and the file says 99.
    let store = Store {
        catalog_version: 3,
        ..Store::default()
    };
    let mut engine = Engine::new(store, Box::new(Fake::default()));
    engine.start_catalog(Some(99), 0, 5).unwrap();
    assert_eq!(engine.catalog_version(), 100);
}

#[test]
fn a_registration_and_a_removal_for_every_user_write_the_version_before_the_generation() {
    let (mut engine, fake) = fresh();
    engine.start_catalog(Some(10), 0, 5).unwrap();

    engine
        .register("app.a", ALL_USERS, files("app.a"), "", "")
        .unwrap();
    assert_eq!(*fake.versions.borrow(), [11, 12]);
    assert_eq!(fake.written.borrow().last().unwrap().catalog_version, 12);

    engine.unregister("app.a", ALL_USERS, true).unwrap();
    assert_eq!(*fake.versions.borrow(), [11, 12, 13]);
    assert_eq!(engine.catalog_version(), 13);
}

#[test]
fn a_schema_for_one_user_writes_no_version() {
    let (mut engine, fake) = fresh();
    engine.start_catalog(Some(10), 0, 5).unwrap();

    engine.register("app.a", 1, files("app.a"), "", "").unwrap();
    engine.unregister("app.a", 1, true).unwrap();
    assert_eq!(*fake.versions.borrow(), [11]);
    assert_eq!(engine.catalog_version(), 11);
}

#[test]
fn a_version_that_cannot_be_written_fails_the_change_and_changes_nothing() {
    let (mut engine, fake) = fresh();
    engine.start_catalog(Some(10), 0, 5).unwrap();
    let written = fake.written.borrow().len();

    fake.fail_version.set(Some(WriteError::NoSpace));
    assert_eq!(
        engine.register("app.a", ALL_USERS, files("app.a"), "", ""),
        Err(Error::NoSpace)
    );
    assert_eq!(engine.catalog_version(), 11);
    assert_eq!(fake.written.borrow().len(), written);
    assert!(engine.catalog().settings.is_empty());

    fake.fail_version.set(Some(WriteError::Unavailable));
    assert_eq!(
        engine.unregister("app.a", ALL_USERS, true),
        Err(Error::Unavailable)
    );
}

#[test]
fn a_version_that_was_written_is_not_used_again_when_the_generation_fails() {
    let (mut engine, fake) = fresh();
    engine.start_catalog(Some(10), 0, 5).unwrap();

    fake.fail.set(Some(WriteError::NoSpace));
    assert_eq!(
        engine.register("app.a", ALL_USERS, files("app.a"), "", ""),
        Err(Error::NoSpace)
    );
    assert_eq!(engine.catalog_version(), 12);

    fake.fail.set(None);
    engine
        .register("app.a", ALL_USERS, files("app.a"), "", "")
        .unwrap();
    assert_eq!(engine.catalog_version(), 13);
    assert_eq!(*fake.versions.borrow(), [11, 12, 13]);
}
