//! The schema of one user: not compared with the others, bounded, and the
//! user that stands for every user, which is none (MIKSPEC-0108.R26).

use super::support::*;
use super::*;
use crate::store::SchemaFile;
use mikros_schema::Value;

/// A schema file of `owner` with about `pad` bytes of comment after it.
fn owned(owner: &str, version: u32, extra: &str, pad: usize) -> Vec<SchemaFile> {
    let setting = format!("  - {{key: size, type: int, default: 1, min: 0, max: 9{extra}}}\n");
    let mut text =
        format!("version: 1\nowner: {owner}\nschema_version: {version}\nsettings:\n{setting}");
    let line = format!("# {}\n", "x".repeat(78));
    while text.len() < pad {
        text.push_str(&line);
    }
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
fn the_user_that_stands_for_every_user_cannot_be_removed_and_nothing_changes() {
    let (mut engine, fake) = fresh();
    engine
        .register("app.a", ALL_USERS, owned("app.a", 1, "", 0), "", "")
        .unwrap();
    let written = fake.written.borrow().len();

    assert_eq!(engine.user_removed(ALL_USERS), Err(Error::InvalidValue));
    assert_eq!(fake.written.borrow().len(), written);
    let entry = engine.get(&client(1, "app.a"), "size").unwrap();
    assert_eq!(entry.value, Value::Int(1));
}

#[test]
fn a_schema_for_one_user_is_not_compared_with_the_base_copy_or_the_schema_for_everyone() {
    let (mut engine, _) = fresh();
    assert!(engine.load_base("app.a", &owned("app.a", 5, "", 0)[0].data, &[]));
    assert!(
        engine
            .register("app.a", 1, owned("app.a", 1, "", 0), "", "")
            .is_ok()
    );

    // The one for the same user is the one that it is compared with.
    assert_eq!(
        engine.register("app.a", 1, owned("app.a", 0, "", 0), "", ""),
        Err(Error::InvalidValue)
    );
}

#[test]
fn a_schema_for_one_user_cannot_declare_a_key_of_scope_system() {
    let (mut engine, _) = fresh();
    let system = owned("app.a", 1, ", scope: system", 0);
    assert_eq!(
        engine.register("app.a", 1, system, "", ""),
        Err(Error::InvalidValue)
    );
}

#[test]
fn at_most_512_owners_have_a_schema_for_one_user() {
    let (mut engine, _) = fresh();
    for i in 0..512 {
        let owner = format!("app.n{i}");
        let files = owned(&owner, 1, "", 0);
        engine.register(&owner, 7, files, "", "").unwrap();
    }

    let more = owned("app.more", 1, "", 0);
    assert_eq!(
        engine.register("app.more", 7, more, "", ""),
        Err(Error::InvalidValue)
    );
    // A schema that is replaced is not a new owner, and the bound is
    // for each user.
    let again = owned("app.n0", 2, "", 0);
    assert!(engine.register("app.n0", 7, again, "", "").is_ok());
    let other = owned("app.more", 1, "", 0);
    assert!(engine.register("app.more", 8, other, "", "").is_ok());
}

#[test]
fn the_files_of_the_schemas_for_one_user_are_at_most_16_mib() {
    let (mut engine, _) = fresh();
    // 16 files of a million bytes are 16,000,000 bytes, a little under it.
    for i in 0..16 {
        let owner = format!("app.n{i}");
        let files = owned(&owner, 1, "", 1_000_000);
        engine.register(&owner, 7, files, "", "").unwrap();
    }

    let more = owned("app.more", 1, "", 1_000_000);
    assert_eq!(
        engine.register("app.more", 7, more, "", ""),
        Err(Error::InvalidValue)
    );
    // The bound is for one user, and not for the schemas for every user.
    let all = owned("app.more", 1, "", 1_000_000);
    assert!(engine.register("app.more", ALL_USERS, all, "", "").is_ok());
}
