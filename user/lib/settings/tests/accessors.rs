//! The accessors that `settingsgen` writes for `accessors/settings.yaml`,
//! used against the memory backend (MIKSPEC-0109.R4, MIKSPEC-0109.R8): their
//! defaults are compiled in, and each reads, changes, resets and watches
//! exactly its own key. The file is the one that the program writes, which
//! its own test compares.

#[path = "accessors/settings_accessors.rs"]
mod settings_accessors;

use mikros_settings::{Error, Memory, Origin, Reply};
use settings_accessors::{Accessors, keys, values};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const YAML: &str = include_str!("accessors/settings.yaml");

fn done(reply: Reply) -> Result<(), Error> {
    reply.wait_timeout(Duration::from_secs(1))
}

fn memory() -> Memory {
    Memory::new("app.test", YAML).unwrap()
}

#[test]
fn the_defaults_are_compiled_in() {
    let accessors = Accessors::new(
        &Memory::new("app.test", "version: 1\nowner: app.test\nsettings: []\n")
            .unwrap()
            .handle(),
    );
    assert_eq!(accessors.name.get(), "Guest");
    assert!(accessors.notifications.get());
    assert_eq!(accessors.ratio.get(), 1.5);
    assert_eq!(accessors.size.get(), 48);
    assert_eq!(accessors.theme.get(), values::Theme::Dark);
    assert_eq!(accessors.view_layers.get(), [values::ViewLayers::Grid]);
    assert!(!accessors.type_.get());
    assert_eq!(accessors.wallpaper.get(), "plain.png");
}

#[test]
fn a_key_is_changed_and_reset_with_its_own_type() {
    let accessors = Accessors::new(&memory().handle());
    assert_eq!(done(accessors.size.set(&64)), Ok(()));
    assert_eq!(accessors.size.get(), 64);
    assert_eq!(
        done(accessors.theme.set(&values::Theme::HighContrast)),
        Ok(())
    );
    assert_eq!(accessors.theme.get(), values::Theme::HighContrast);
    assert_eq!(done(accessors.size.reset()), Ok(()));
    assert_eq!(accessors.size.get(), 48);
    assert_eq!(accessors.theme.get(), values::Theme::HighContrast);
}

#[test]
fn the_service_still_refuses_what_the_schema_does_not_allow() {
    let accessors = Accessors::new(&memory().handle());
    assert_eq!(done(accessors.size.set(&40)), Err(Error::InvalidValue));
    assert_eq!(accessors.size.get(), 48);
}

#[test]
fn a_list_of_options_is_a_list_of_the_enumeration() {
    let accessors = Accessors::new(&memory().handle());
    let both = [values::ViewLayers::List, values::ViewLayers::Tiles];
    assert_eq!(done(accessors.view_layers.set(&both.to_vec())), Ok(()));
    assert_eq!(accessors.view_layers.get(), both);
}

#[test]
fn a_watcher_hears_of_its_key_only() {
    let memory = memory();
    let (one, two) = (
        Accessors::new(&memory.handle()),
        Accessors::new(&memory.handle()),
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let _subscription = two
        .size
        .on_change(move |size, origin| seen.lock().unwrap().push((size, origin)));

    done(one.theme.set(&values::Theme::Light)).unwrap();
    done(one.size.set(&32)).unwrap();
    assert_eq!(*log.lock().unwrap(), [(32, Origin::Other)]);
}

#[test]
fn an_option_that_the_app_does_not_know_reads_as_the_default() {
    let newer = YAML.replace(
        "high_contrast: High contrast",
        "high_contrast: High contrast, sepia: Sepia",
    );
    let memory = Memory::new("app.test", &newer).unwrap();
    let handle = memory.handle();
    done(handle.set(&[("theme", mikros_settings::Value::Text("sepia".into()))])).unwrap();
    assert_eq!(Accessors::new(&handle).theme.get(), values::Theme::Dark);
}

#[test]
fn a_batch_of_generated_keys_is_one_change() {
    let handle = memory().handle();
    let sent = handle
        .batch()
        .set::<keys::Size>(&32)
        .set::<keys::Theme>(&values::Theme::Light)
        .send();
    assert_eq!(done(sent), Ok(()));
    assert_eq!(handle.setting::<keys::Size>().get(), 32);
}
