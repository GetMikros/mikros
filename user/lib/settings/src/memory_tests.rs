//! Tests of the backend that works in memory (MIKSPEC-0109.R10).

use crate::error::{Error, Origin, Value};
use crate::memory::Memory;
use crate::reply::Reply;
use crate::shared::{Settings, Subscription};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const YAML: &str = "version: 1
owner: app.test
settings:
  - {key: size, type: int, default: 10, min: 0, max: 100}
  - {key: name, type: string, default: none}
";

const SECOND: i64 = 1_000_000_000;

type Log = Arc<Mutex<Vec<(Value, Origin)>>>;

fn listen(settings: &Settings, key: &str) -> (Log, Subscription) {
    let log: Log = Arc::default();
    let seen = log.clone();
    let subscription =
        settings.on_change(key, move |v, o| seen.lock().unwrap().push((v.clone(), o)));
    (log, subscription)
}

fn done(reply: Reply) -> Result<(), Error> {
    reply.wait_timeout(Duration::from_secs(1))
}

#[test]
fn a_new_handle_is_up_and_reads_the_defaults() {
    let memory = Memory::new("app.test", YAML).unwrap();
    let settings = memory.handle();
    assert!(settings.connected());
    assert_eq!(settings.value("size"), Some(Value::Int(10)));
    assert_eq!(memory.stored("size"), Some(Value::Int(10)));
    assert_eq!(settings.value("other"), None);
}

#[test]
fn a_file_that_is_not_valid_gives_its_problems() {
    let bad =
        "version: 1\nowner: app.test\nsettings:\n  - {key: a, type: int, default: 500, max: 10}\n";
    let problems = Memory::new("app.test", bad).err().unwrap();
    assert_eq!(problems[0].code.name(), "default_out_of_range");
}

#[test]
fn a_change_is_self_for_its_handle_and_other_for_another() {
    let memory = Memory::new("app.test", YAML).unwrap();
    let (one, two) = (memory.handle(), memory.handle());
    let (log_one, _a) = listen(&one, "size");
    let (log_two, _b) = listen(&two, "size");

    assert_eq!(done(one.set(&[("size", Value::Int(40))])), Ok(()));
    assert_eq!(
        *log_one.lock().unwrap(),
        [(Value::Int(40), Origin::SelfMade)]
    );
    assert_eq!(*log_two.lock().unwrap(), [(Value::Int(40), Origin::Other)]);
    assert_eq!(two.value("size"), Some(Value::Int(40)));
    assert_eq!(memory.stored("size"), Some(Value::Int(40)));

    // A handle made later starts with the value.
    assert_eq!(memory.handle().value("size"), Some(Value::Int(40)));
}

#[test]
fn limits_and_validation_are_the_services() {
    let memory = Memory::new("app.test", YAML).unwrap();
    let settings = memory.handle();
    assert_eq!(
        done(settings.set(&[("size", Value::Int(500))])),
        Err(Error::InvalidValue)
    );
    assert_eq!(
        done(settings.set(&[("nope", Value::Int(1))])),
        Err(Error::UnknownKey)
    );
    let many: Vec<(&str, Value)> = (0..33).map(|_| ("size", Value::Int(1))).collect();
    assert_eq!(done(settings.set(&many)), Err(Error::NoResources));
    assert_eq!(memory.stored("size"), Some(Value::Int(10)));
}

#[test]
fn a_reset_falls_back_to_the_default_and_is_told() {
    let memory = Memory::new("app.test", YAML).unwrap();
    let (one, two) = (memory.handle(), memory.handle());
    done(one.set(&[("size", Value::Int(40))])).unwrap();
    let (log, _subscription) = listen(&two, "size");

    assert_eq!(done(one.reset(&["size"])), Ok(()));
    assert_eq!(*log.lock().unwrap(), [(Value::Int(10), Origin::Other)]);
    assert_eq!(two.value("size"), Some(Value::Int(10)));
}

#[test]
fn a_transient_change_is_told_at_once_and_given_back_when_its_handle_ends() {
    let memory = Memory::new("app.test", YAML).unwrap();
    let (one, two) = (memory.handle(), memory.handle());
    let (log, _subscription) = listen(&two, "size");

    one.transient(&[("size", Value::Int(70))]).unwrap();
    assert_eq!(*log.lock().unwrap(), [(Value::Int(70), Origin::Other)]);
    assert_eq!(memory.stored("size"), Some(Value::Int(70)));

    // The handle renews it, so time alone does not end it.
    memory.advance(20 * SECOND);
    assert_eq!(memory.stored("size"), Some(Value::Int(70)));

    drop(one);
    assert_eq!(memory.stored("size"), Some(Value::Int(10)));
    assert_eq!(
        log.lock().unwrap().last(),
        Some(&(Value::Int(10), Origin::Other))
    );
}

#[test]
fn a_durable_change_ends_a_transient_one() {
    let memory = Memory::new("app.test", YAML).unwrap();
    let settings = memory.handle();
    settings.transient(&[("size", Value::Int(70))]).unwrap();
    done(settings.set(&[("size", Value::Int(30))])).unwrap();

    memory.advance(20 * SECOND);
    assert_eq!(memory.stored("size"), Some(Value::Int(30)));
    drop(settings);
    assert_eq!(memory.stored("size"), Some(Value::Int(30)));
}
