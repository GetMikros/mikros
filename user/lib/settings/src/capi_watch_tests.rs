//! The watches of the library for C over the memory backend
//! (MIKSPEC-0109.R5, MIKSPEC-0109.R14).

use crate::capi_tests::{c, handle};
use crate::capi_watch::*;
use std::ffi::{CStr, c_void};
use std::sync::Mutex;
use std::time::Duration;

/// What the test watcher was told: the kind and the integer of the value,
/// its text, and the origin.
static TOLD: Mutex<Vec<(i32, i64, String, i32)>> = Mutex::new(Vec::new());

unsafe extern "C" fn trampoline(
    value: *const CValue,
    origin: i32,
    function: Option<unsafe extern "C" fn()>,
    context: *mut c_void,
) {
    assert!(function.is_some());
    assert_eq!(context as usize, 77);
    let value = unsafe { &*value };
    let text = if value.text.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(value.text) }
            .to_str()
            .unwrap()
            .to_owned()
    };
    let told = (value.kind, value.integer, text, origin);
    TOLD.lock().unwrap().push(told);
}

unsafe extern "C" fn named() {}

#[test]
fn a_watch_is_told_of_the_changes_of_its_key_until_it_is_stopped() {
    let (memory, _held) = handle();
    TOLD.lock().unwrap().clear();
    let mut watch = 0;
    let name = c("n");
    let status = unsafe {
        mikros_settings_watch(
            name.as_ptr(),
            trampoline,
            Some(named),
            77 as *mut c_void,
            &mut watch,
        )
    };
    assert_eq!(status, 0);
    assert_ne!(watch, 0);

    let other = memory.handle();
    let second = Duration::from_secs(1);
    other
        .set(&[("n", crate::Value::Int(9))])
        .wait_timeout(second)
        .unwrap();
    other
        .set(&[("t", crate::Value::Text("no".into()))])
        .wait_timeout(second)
        .unwrap();

    assert_eq!(mikros_settings_unwatch(watch), 0);
    other
        .set(&[("n", crate::Value::Int(10))])
        .wait_timeout(second)
        .unwrap();
    assert_eq!(mikros_settings_unwatch(watch), 1);

    let told = TOLD.lock().unwrap().clone();
    assert_eq!(told, [(2, 9, String::new(), 3)]);
}

#[test]
fn a_text_and_a_list_reach_the_function_as_strings() {
    let (memory, _held) = handle();
    TOLD.lock().unwrap().clear();

    let (mut text, mut list) = (0, 0);
    unsafe {
        let a = mikros_settings_watch(
            c("t").as_ptr(),
            trampoline,
            Some(named),
            77 as *mut c_void,
            &mut text,
        );
        let b = mikros_settings_watch(
            c("l").as_ptr(),
            trampoline,
            Some(named),
            77 as *mut c_void,
            &mut list,
        );
        assert_eq!((a, b), (0, 0));
    }
    let other = memory.handle();

    let second = Duration::from_secs(1);
    other
        .set(&[("t", crate::Value::Text("hello".into()))])
        .wait_timeout(second)
        .unwrap();

    other
        .set(&[("l", crate::Value::List(vec!["b".into(), "a".into()]))])
        .wait_timeout(second)
        .unwrap();
    assert_eq!(mikros_settings_unwatch(text), 0);
    assert_eq!(mikros_settings_unwatch(list), 0);

    let told = TOLD.lock().unwrap().clone();
    assert_eq!(told[0], (4, 0, "hello".to_string(), 3));
    assert_eq!((told[1].0, told.len()), (5, 2));
}
