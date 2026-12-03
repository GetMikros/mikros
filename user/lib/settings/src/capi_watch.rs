//! The watches of the library for C (MIKSPEC-0109.R5, MIKSPEC-0109.R14): a
//! watch calls the function of the caller, through the trampoline that the
//! accessors give, with the value of each change of its key, until it is
//! stopped.

#![allow(unsafe_code)]

use crate::capi::{key, settings, status};
use crate::error::{Error, Origin, Value};
use crate::shared::Subscription;
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::sync::Mutex;

/// The kinds of the value that a watch is called with.
const BOOL: i32 = 1;
const INT: i32 = 2;
const NUMBER: i32 = 3;
const TEXT: i32 = 4;
const LIST: i32 = 5;

/// The watches that are started, by their number.
static WATCHES: Mutex<Watches> = Mutex::new(Watches::new());

struct Watches {
    next: u64,
    started: Option<HashMap<u64, Subscription>>,
}

impl Watches {
    const fn new() -> Watches {
        Watches {
            next: 1,
            started: None,
        }
    }
}

/// The value that a watch is called with, which is `mikros_settings_value_t`
/// of the header.
#[repr(C)]
pub struct CValue {
    pub(crate) kind: i32,
    pub(crate) boolean: bool,
    pub(crate) integer: i64,
    pub(crate) number: f64,
    pub(crate) text: *const c_char,
    pub(crate) items: *const *const c_char,
    pub(crate) count: usize,
}

pub type Trampoline =
    unsafe extern "C" fn(*const CValue, i32, Option<unsafe extern "C" fn()>, *mut c_void);

/// What a watch calls, with the context that the caller gave, which the
/// caller promises can be used from the thread that tells of changes.
struct Call {
    trampoline: Trampoline,
    function: Option<unsafe extern "C" fn()>,
    context: *mut c_void,
}

// SAFETY: the caller of `mikros_settings_watch` gives the context for use
// from the thread of the library.
unsafe impl Send for Call {}

impl Call {
    /// Calls the function of the caller with `value`.
    fn call(&self, value: &Value, origin: Origin) {
        let texts: Vec<CString> = match value {
            Value::Text(text) => vec![c_string(text)],
            Value::List(items) => items.iter().map(|i| c_string(i)).collect(),
            _ => Vec::new(),
        };
        let pointers: Vec<*const c_char> = texts.iter().map(|t| t.as_ptr()).collect();
        let is_text = matches!(value, Value::Text(_));
        let (kind, boolean, integer, number) = match value {
            Value::Bool(b) => (BOOL, *b, 0, 0.0),
            Value::Int(i) => (INT, false, *i, 0.0),
            Value::Number(n) => (NUMBER, false, 0, *n),
            Value::Text(_) => (TEXT, false, 0, 0.0),
            Value::List(_) => (LIST, false, 0, 0.0),
        };

        let text = if is_text {
            pointers[0]
        } else {
            std::ptr::null()
        };

        let items = if is_text {
            std::ptr::null()
        } else {
            pointers.as_ptr()
        };

        let count = if is_text { 0 } else { pointers.len() };
        let raw = CValue {
            kind,
            boolean,
            integer,
            number,
            text,
            items,
            count,
        };

        let number = match origin {
            Origin::Initial => 1,
            Origin::SelfMade => 2,
            Origin::Other => 3,
        };
        // SAFETY: the value and the strings it points to are alive for the
        // call.
        unsafe { (self.trampoline)(&raw, number, self.function, self.context) };
    }
}

/// A text that has no null byte in it, which a value never has.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// # Safety
/// `key` is a null-terminated string, `trampoline` can be called with
/// `function` and `context` from any thread of the library until the watch
/// is stopped, and `watch` can be written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_watch(
    name: *const c_char,
    trampoline: Trampoline,
    function: Option<unsafe extern "C" fn()>,
    context: *mut c_void,
    watch: *mut u64,
) -> i32 {
    // SAFETY: as for `key`.
    let Some(name) = (unsafe { key(name) }) else {
        return status(Err(Error::UnknownKey));
    };
    let settings = match settings() {
        Ok(settings) => settings,
        Err(error) => return status(Err(error)),
    };
    let call = Call {
        trampoline,
        function,
        context,
    };
    let subscription = settings.on_change(name, move |value, origin| call.call(value, origin));

    let mut watches = WATCHES.lock().expect("the watches");
    let number = watches.next;
    watches.next += 1;
    watches
        .started
        .get_or_insert_with(HashMap::new)
        .insert(number, subscription);
    if !watch.is_null() {
        // SAFETY: the caller's.
        unsafe { *watch = number };
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn mikros_settings_unwatch(watch: u64) -> i32 {
    let mut watches = WATCHES.lock().expect("the watches");
    let removed = watches.started.as_mut().and_then(|w| w.remove(&watch));
    status(removed.map(drop).ok_or(Error::UnknownKey))
}
