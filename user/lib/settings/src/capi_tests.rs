//! The functions for C over the memory backend (MIKSPEC-0109.R1,
//! MIKSPEC-0109.R14).

use crate::capi::*;
use crate::memory::Memory;
use std::ffi::{CStr, CString, c_char};
use std::sync::Mutex;

const YAML: &str = "version: 1
owner: app.test
settings:
  - {key: n, type: int, default: 5, min: 0, max: 100}
  - {key: t, type: string, default: hi}
  - {key: l, type: multi_enum, default: [a], options: {a: A, b: B, c: C}, max_count: 3}
  - {key: f, type: bool, default: false}
  - {key: x, type: number, default: 1.5}
";

/// The tests share the one handle of the process, so they take turns.
static TURN: Mutex<()> = Mutex::new(());

pub(crate) fn handle() -> (Memory, std::sync::MutexGuard<'static, ()>) {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let memory = Memory::new("app.test", YAML).unwrap();
    crate::capi::install(memory.handle());
    (memory, turn)
}

pub(crate) fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

#[test]
fn a_read_gives_the_value_or_the_fallback() {
    let _held = handle();
    unsafe {
        assert_eq!(mikros_settings_get_int(c("n").as_ptr(), -1), 5);
        assert_eq!(mikros_settings_set_int(c("n").as_ptr(), 40), 0);
        assert_eq!(mikros_settings_get_int(c("n").as_ptr(), -1), 40);
        assert_eq!(mikros_settings_get_int(c("none").as_ptr(), -1), -1);
        assert!(!mikros_settings_get_bool(c("f").as_ptr(), true));
        assert_eq!(mikros_settings_set_bool(c("f").as_ptr(), true), 0);
        assert!(mikros_settings_get_bool(c("f").as_ptr(), false));
        assert_eq!(mikros_settings_get_number(c("x").as_ptr(), 0.0), 1.5);
        assert_eq!(mikros_settings_set_number(c("x").as_ptr(), 2.5), 0);
        assert_eq!(mikros_settings_get_number(c("x").as_ptr(), 0.0), 2.5);
    }
}

#[test]
fn a_change_that_the_schema_refuses_returns_its_error() {
    let _held = handle();
    unsafe {
        assert_eq!(mikros_settings_set_int(c("n").as_ptr(), 500), 2);
        assert_eq!(mikros_settings_set_int(c("none").as_ptr(), 1), 1);
        assert_eq!(mikros_settings_set_int(std::ptr::null(), 1), 1);
        assert_eq!(mikros_settings_get_int(c("n").as_ptr(), -1), 5);
    }
}

#[test]
fn a_text_is_cut_to_the_buffer_and_its_length_is_returned() {
    let _held = handle();
    let mut buffer = [1 as c_char; 8];
    unsafe {
        let len = mikros_settings_get_text(
            c("t").as_ptr(),
            c("fallback").as_ptr(),
            buffer.as_mut_ptr(),
            8,
        );
        assert_eq!(len, 2);
        assert_eq!(CStr::from_ptr(buffer.as_ptr()).to_str().unwrap(), "hi");

        assert_eq!(
            mikros_settings_set_text(c("t").as_ptr(), c("a longer text").as_ptr()),
            0
        );
        let len = mikros_settings_get_text(
            c("t").as_ptr(),
            c("fallback").as_ptr(),
            buffer.as_mut_ptr(),
            4,
        );
        assert_eq!(len, 13);
        assert_eq!(CStr::from_ptr(buffer.as_ptr()).to_str().unwrap(), "a l");

        let len = mikros_settings_get_text(
            c("none").as_ptr(),
            c("fallback").as_ptr(),
            buffer.as_mut_ptr(),
            8,
        );
        assert_eq!(
            (len, CStr::from_ptr(buffer.as_ptr()).to_str().unwrap()),
            (8, "fallbac")
        );
        assert_eq!(
            mikros_settings_get_text(c("t").as_ptr(), c("x").as_ptr(), std::ptr::null_mut(), 0),
            13
        );
    }
}

#[test]
fn a_list_is_written_item_by_item_with_its_count() {
    let _held = handle();
    let mut buffer = [0 as c_char; 16];
    let mut count = 0;
    let (a, b) = (c("a"), c("b"));
    let fallback = [a.as_ptr(), b.as_ptr()];
    unsafe {
        let name = c("l");
        let needed = mikros_settings_get_list(
            name.as_ptr(),
            fallback.as_ptr(),
            2,
            buffer.as_mut_ptr(),
            16,
            &mut count,
        );
        assert_eq!((needed, count), (2, 1));
        assert_eq!(CStr::from_ptr(buffer.as_ptr()).to_str().unwrap(), "a");

        let items = [b.as_ptr(), a.as_ptr()];
        assert_eq!(
            mikros_settings_set_list(name.as_ptr(), items.as_ptr(), 2),
            0
        );
        let needed = mikros_settings_get_list(
            name.as_ptr(),
            std::ptr::null(),
            0,
            buffer.as_mut_ptr(),
            16,
            &mut count,
        );
        assert_eq!((needed, count), (4, 2));
        assert_eq!(buffer[..4], [b'b' as c_char, 0, b'a' as c_char, 0]);

        let none = mikros_settings_get_list(
            c("none").as_ptr(),
            fallback.as_ptr(),
            2,
            buffer.as_mut_ptr(),
            3,
            &mut count,
        );
        assert_eq!((none, count), (4, 2));
    }
}
