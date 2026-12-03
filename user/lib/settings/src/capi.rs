//! The library for C (MIKSPEC-0109.R1, MIKSPEC-0109.R14): the generic
//! functions that `mikros/settings_client.h` declares, over the one
//! connection that the process makes for its app (MIKSPEC-0109.R2). A read
//! never fails and never waits, a call that changes something is blocking
//! and fails with UNAVAILABLE after 5 seconds without a reply, and a watch is
//! kept until it is stopped.

#![allow(unsafe_code)]

use crate::error::{Error, Value};
use crate::shared::Settings;
use std::ffi::{CStr, c_char};
use std::sync::Mutex;
use std::time::Duration;

/// How long a call that changes something waits for the reply.
const WAIT: Duration = Duration::from_secs(5);

/// The handle of the app, which is opened with the first call, or put there
/// by a test.
static CURRENT: Mutex<Option<Settings>> = Mutex::new(None);

/// The status of a result, which is 0 for success and otherwise the number
/// of the `SettingsError`.
pub(crate) fn status(result: Result<(), Error>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(Error::UnknownKey) => 1,
        Err(Error::InvalidValue) => 2,
        Err(Error::NotAllowed) => 3,
        Err(Error::Denied) => 4,
        Err(Error::NoSpace) => 5,
        Err(Error::Unavailable) => 6,
        Err(Error::NoResources) => 7,
    }
}

/// The handle of the app: the one that is there, or else the one that the
/// first call opens. The error is why it could not be opened.
pub(crate) fn settings() -> Result<Settings, Error> {
    let mut current = CURRENT.lock().expect("the handle");
    if let Some(settings) = &*current {
        return Ok(settings.clone());
    }
    let opened = open()?;
    *current = Some(opened.clone());
    Ok(opened)
}

#[cfg(target_os = "mikros")]
fn open() -> Result<Settings, Error> {
    use crate::defaults::Defaults;
    let app = process::app_id().ok_or(Error::Unavailable)?;
    let defaults = Defaults::read_package(std::path::Path::new("/"), &app, false);
    crate::remote::open(&app, defaults)
}

/// Without the service there is no handle to open.
#[cfg(not(target_os = "mikros"))]
fn open() -> Result<Settings, Error> {
    Err(Error::Unavailable)
}

/// What the process manager says of the calling process.
#[cfg(target_os = "mikros")]
mod process {
    use std::ffi::{CStr, c_char};

    /// `struct mikros_process_info` of `mikros/process.h`.
    #[repr(C)]
    struct Info {
        pid: i32,
        parent: i32,
        process_group: i32,
        session: i32,
        login_session: u32,
        user: u32,
        koid: u64,
        app_id: [c_char; 129],
        path: [c_char; 1025],
    }

    unsafe extern "C" {
        fn getpid() -> i32;
        fn mikros_process_info(pid: i32, info: *mut Info) -> i32;
    }

    /// The app ID of the calling process.
    pub fn app_id() -> Option<String> {
        // SAFETY: `info` is a zeroed structure of the layout that the call
        // fills.
        let info = unsafe {
            let mut info: Info = std::mem::zeroed();
            if mikros_process_info(getpid(), &mut info) != 0 {
                return None;
            }
            info
        };

        // The app ID ends in a null byte, which is looked for inside the
        // field, so that a field without one is no read past it.
        let bytes: Vec<u8> = info.app_id.iter().map(|c| *c as u8).collect();
        let id = CStr::from_bytes_until_nul(&bytes).ok()?.to_str().ok()?;
        (!id.is_empty()).then(|| id.to_owned())
    }
}

/// Puts the handle that the calls use, which a test makes with the memory
/// backend. It replaces the one that is there.
#[cfg(test)]
pub(crate) fn install(settings: Settings) {
    *CURRENT.lock().expect("the handle") = Some(settings);
}

/// The key as text, or none when it is null or not UTF-8.
pub(crate) unsafe fn key<'a>(key: *const c_char) -> Option<&'a str> {
    if key.is_null() {
        return None;
    }
    // SAFETY: the caller gives a null-terminated string.
    unsafe { CStr::from_ptr(key) }.to_str().ok()
}

/// The value of `key`, if the service or the schema has one.
unsafe fn value_of(name: *const c_char) -> Option<Value> {
    // SAFETY: as for `key`.
    let name = unsafe { key(name) }?;
    settings().ok()?.value(name)
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_get_bool(name: *const c_char, fallback: bool) -> bool {
    // SAFETY: the caller's.
    match unsafe { value_of(name) } {
        Some(Value::Bool(flag)) => flag,
        _ => fallback,
    }
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_get_int(name: *const c_char, fallback: i64) -> i64 {
    // SAFETY: the caller's.
    match unsafe { value_of(name) } {
        Some(Value::Int(int)) => int,
        _ => fallback,
    }
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_get_number(name: *const c_char, fallback: f64) -> f64 {
    // SAFETY: the caller's.
    match unsafe { value_of(name) } {
        Some(Value::Number(number)) => number,
        Some(Value::Int(int)) => int as f64,
        _ => fallback,
    }
}

/// Writes at most `size` bytes of `text` and a null byte last when `size` is
/// above 0, which cuts the text where a byte of it ends.
unsafe fn put_text(text: &str, buffer: *mut c_char, size: usize) {
    if buffer.is_null() || size == 0 {
        return;
    }
    let len = text.len().min(size - 1);
    // SAFETY: the caller's buffer holds `size` bytes, and `len` is below it.
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), buffer.cast::<u8>(), len);
        *buffer.add(len) = 0;
    }
}

/// # Safety
/// `key` and `fallback` are null-terminated strings, and `buffer` holds
/// `size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_get_text(
    name: *const c_char,
    fallback: *const c_char,
    buffer: *mut c_char,
    size: usize,
) -> usize {
    // SAFETY: the caller's.
    let held = unsafe { value_of(name) };
    // SAFETY: the caller's.
    let text = match (held, unsafe { key(fallback) }) {
        (Some(Value::Text(text)), _) => text,
        (_, Some(fallback)) => fallback.to_owned(),
        _ => String::new(),
    };
    // SAFETY: the caller's.
    unsafe { put_text(&text, buffer, size) };
    text.len()
}

/// # Safety
/// `key` is a null-terminated string, `fallback` holds `fallback_count`
/// null-terminated strings, `buffer` holds `size` bytes, and `count` is
/// null or can be written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_get_list(
    name: *const c_char,
    fallback: *const *const c_char,
    fallback_count: usize,
    buffer: *mut c_char,
    size: usize,
    count: *mut usize,
) -> usize {
    // SAFETY: the caller's.
    let items = match unsafe { value_of(name) } {
        Some(Value::List(items)) => items,
        _ => (0..fallback_count)
            .filter_map(|i| unsafe { key(*fallback.add(i)) }.map(str::to_owned))
            .collect(),
    };

    // SAFETY: the caller's.
    let needed = unsafe { put_items(&items, buffer, size) };
    if !count.is_null() {
        // SAFETY: the caller's.
        unsafe { *count = items.len() };
    }
    needed
}

/// Writes the items one after the other, each with its null byte, as far
/// as `size` allows, and returns the bytes that all of them need.
unsafe fn put_items(items: &[String], buffer: *mut c_char, size: usize) -> usize {
    let mut at = 0;
    for item in items {
        if at + item.len() < size && !buffer.is_null() {
            // SAFETY: the item and its null byte fit in the rest of the buffer.
            unsafe {
                let to = buffer.cast::<u8>().add(at);
                std::ptr::copy_nonoverlapping(item.as_ptr(), to, item.len());
                *buffer.add(at + item.len()) = 0;
            }
        }
        at += item.len() + 1;
    }
    at
}

/// Sends the change and waits for the reply.
unsafe fn change(name: *const c_char, value: Value) -> i32 {
    // SAFETY: as for `key`.
    let Some(name) = (unsafe { key(name) }) else {
        return status(Err(Error::UnknownKey));
    };
    let result = settings().and_then(|s| s.set(&[(name, value)]).wait_timeout(WAIT));
    status(result)
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_set_bool(name: *const c_char, value: bool) -> i32 {
    // SAFETY: the caller's.
    unsafe { change(name, Value::Bool(value)) }
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_set_int(name: *const c_char, value: i64) -> i32 {
    // SAFETY: the caller's.
    unsafe { change(name, Value::Int(value)) }
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_set_number(name: *const c_char, value: f64) -> i32 {
    // SAFETY: the caller's.
    unsafe { change(name, Value::Number(value)) }
}

/// # Safety
/// `key` and `value` are null-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_set_text(
    name: *const c_char,
    value: *const c_char,
) -> i32 {
    // SAFETY: the caller's.
    let Some(text) = (unsafe { key(value) }) else {
        return status(Err(Error::InvalidValue));
    };
    // SAFETY: the caller's.
    unsafe { change(name, Value::Text(text.to_owned())) }
}

/// # Safety
/// `key` is a null-terminated string, and `items` holds `count`
/// null-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_set_list(
    name: *const c_char,
    items: *const *const c_char,
    count: usize,
) -> i32 {
    let mut list = Vec::new();
    for i in 0..count {
        // SAFETY: the caller's.
        let Some(item) = (unsafe { key(*items.add(i)) }) else {
            return status(Err(Error::InvalidValue));
        };
        list.push(item.to_owned());
    }
    // SAFETY: the caller's.
    unsafe { change(name, Value::List(list)) }
}

/// # Safety
/// `key` is a null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mikros_settings_reset(name: *const c_char) -> i32 {
    // SAFETY: as for `key`.
    let Some(name) = (unsafe { key(name) }) else {
        return status(Err(Error::UnknownKey));
    };
    status(settings().and_then(|s| s.reset(&[name]).wait_timeout(WAIT)))
}
