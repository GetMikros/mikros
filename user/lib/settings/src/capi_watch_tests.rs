//! The watches of the library for C over the memory backend
//! (MIKSPEC-0109.R5, MIKSPEC-0109.R14).

use crate::capi_tests::{c, handle};
use crate::capi_watch::*;
use std::ffi::{CStr, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// The numbers of two watches of one key, which the first function stops
/// the second with, and how often each was called.
static PAIR: Mutex<(u64, u64)> = Mutex::new((0, 0));
static FIRST_TOLD: Mutex<u32> = Mutex::new(0);
static SECOND_TOLD: Mutex<u32> = Mutex::new(0);

unsafe extern "C" fn stops_the_second(
    _value: *const CValue,
    _origin: i32,
    _function: Option<unsafe extern "C" fn()>,
    _context: *mut c_void,
) {
    *FIRST_TOLD.lock().unwrap() += 1;
    let second = PAIR.lock().unwrap().1;
    assert_eq!(mikros_settings_unwatch(second), 0);
}

unsafe extern "C" fn counts(
    _value: *const CValue,
    _origin: i32,
    _function: Option<unsafe extern "C" fn()>,
    _context: *mut c_void,
) {
    *SECOND_TOLD.lock().unwrap() += 1;
}

#[test]
fn a_watch_that_another_stops_in_the_same_change_is_not_called() {
    let (memory, _held) = handle();
    *FIRST_TOLD.lock().unwrap() = 0;
    *SECOND_TOLD.lock().unwrap() = 0;
    let (mut first, mut second) = (0, 0);
    let null = std::ptr::null_mut();
    unsafe {
        let name = c("n");
        let a = mikros_settings_watch(name.as_ptr(), stops_the_second, None, null, &mut first);
        let b = mikros_settings_watch(name.as_ptr(), counts, None, null, &mut second);
        assert_eq!((a, b), (0, 0));
    }
    *PAIR.lock().unwrap() = (first, second);

    let other = memory.handle();
    other
        .set(&[("n", crate::Value::Int(9))])
        .wait_timeout(Duration::from_secs(1))
        .unwrap();

    assert_eq!(*FIRST_TOLD.lock().unwrap(), 1);
    assert_eq!(*SECOND_TOLD.lock().unwrap(), 0);
    assert_eq!(mikros_settings_unwatch(first), 0);
    assert_eq!(mikros_settings_unwatch(second), 1);
}

/// What happened, in order, in the test that stops a watch whose function
/// runs on another thread.
static STEPS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static HOLD: AtomicBool = AtomicBool::new(true);
static ENTERED: AtomicBool = AtomicBool::new(false);

fn step(what: &'static str) {
    STEPS.lock().unwrap().push(what);
}

unsafe extern "C" fn slow(
    _value: *const CValue,
    _origin: i32,
    _function: Option<unsafe extern "C" fn()>,
    _context: *mut c_void,
) {
    ENTERED.store(true, Ordering::SeqCst);
    while HOLD.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    step("function ends");
}

#[test]
fn stopping_a_watch_waits_for_its_function_on_another_thread() {
    let (memory, _held) = handle();
    STEPS.lock().unwrap().clear();
    HOLD.store(true, Ordering::SeqCst);
    ENTERED.store(false, Ordering::SeqCst);
    let mut watch = 0;
    unsafe {
        let name = c("n");
        let null = std::ptr::null_mut();
        let status = mikros_settings_watch(name.as_ptr(), slow, None, null, &mut watch);
        assert_eq!(status, 0);
    }

    // A change on another thread runs the function there, which waits.
    let other = memory.handle();
    let sender = std::thread::spawn(move || {
        let second = Duration::from_secs(5);
        other
            .set(&[("n", crate::Value::Int(9))])
            .wait_timeout(second)
            .unwrap();
    });
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while !ENTERED.load(Ordering::SeqCst) {
        // Whatever stops the function from running, the test fails.
        if std::time::Instant::now() > end {
            HOLD.store(false, Ordering::SeqCst);
            panic!("the function of the watch did not run");
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    // Stopping the watch on this thread does not return while it runs.
    let stopper = std::thread::spawn(move || {
        assert_eq!(mikros_settings_unwatch(watch), 0);
        step("unwatch returns");
    });
    std::thread::sleep(Duration::from_millis(150));
    assert!(STEPS.lock().unwrap().is_empty());

    HOLD.store(false, Ordering::SeqCst);
    stopper.join().unwrap();
    sender.join().unwrap();
    assert_eq!(*STEPS.lock().unwrap(), ["function ends", "unwatch returns"]);
}

unsafe extern "C" fn stops_itself(
    _value: *const CValue,
    _origin: i32,
    _function: Option<unsafe extern "C" fn()>,
    _context: *mut c_void,
) {
    *FIRST_TOLD.lock().unwrap() += 1;
    let own = PAIR.lock().unwrap().0;
    assert_eq!(mikros_settings_unwatch(own), 0);
}

#[test]
fn a_watch_may_stop_itself_from_its_function() {
    let (memory, _held) = handle();
    *FIRST_TOLD.lock().unwrap() = 0;
    let mut watch = 0;
    unsafe {
        let name = c("n");
        let null = std::ptr::null_mut();
        let status = mikros_settings_watch(name.as_ptr(), stops_itself, None, null, &mut watch);
        assert_eq!(status, 0);
    }
    *PAIR.lock().unwrap() = (watch, 0);

    let other = memory.handle();
    let second = Duration::from_secs(1);
    other
        .set(&[("n", crate::Value::Int(9))])
        .wait_timeout(second)
        .unwrap();
    other
        .set(&[("n", crate::Value::Int(10))])
        .wait_timeout(second)
        .unwrap();
    assert_eq!(*FIRST_TOLD.lock().unwrap(), 1);
}
