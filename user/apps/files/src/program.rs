//! The program of the `desktop` part on Mikros: it reads the compositor's
//! messages from the channel that the session gave it as its startup handle,
//! lets `Desktop` decide, and sends what follows, with the wallpapers in
//! memory objects (MIKSPEC-0075.R22, MIKSPEC-0075.R44).

use crate::desktop::{self, Desktop, Wallpaper};
use crate::protocol;
use mikros_rt::interfaces::__midl::OwnedHandle;
use mikros_rt::{midl, objects};
use mikros_wlwire::{self as wire, Out};
use std::os::mikros::startup;
use std::process::ExitCode;

/// The role and the number of the startup handle that is the connection to
/// the compositor.
const USER: u32 = 16;
const WAYLAND: u32 = 1;

/// Reads the file `name` of the wallpapers' folder.
fn read(name: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(format!("{}/{name}", desktop::FOLDER))
}

/// A memory object that holds the pixels of `wallpaper`, whose handle is
/// given away with the message that names it.
fn memory_of(wallpaper: &Wallpaper) -> Option<u32> {
    let bytes: Vec<u8> = wallpaper
        .pixels
        .iter()
        .flat_map(|p| p.to_le_bytes())
        .collect();
    let memory = objects::memory((bytes.len() as u64).next_multiple_of(4096), 0).ok()?;
    objects::write_memory(memory.raw(), 0, &bytes).ok()?;
    Some(memory.into_raw())
}

/// Sends the requests in `out`, if there are any.
fn send(channel: u32, out: &Out) -> Result<(), i32> {
    if out.bytes.is_empty() {
        return Ok(());
    }
    midl::channel_write(channel, &out.bytes, &out.handles)
}

pub fn run() -> ExitCode {
    let Some(handle) = startup::take_handle(USER, WAYLAND) else {
        mikros_rt::log!(Error, "files: no connection to the compositor");
        return ExitCode::FAILURE;
    };
    // SAFETY: the handle is ours, and is handed over once.
    let channel = unsafe { OwnedHandle::from_raw(handle.into_raw_handle()) };
    let raw = channel.raw();

    let (mut desktop, first) = Desktop::new();
    if send(raw, &first).is_err() {
        return ExitCode::FAILURE;
    }

    loop {
        if midl::wait_readable(raw, i64::MAX).is_err() {
            break;
        }
        let (bytes, handles) = match midl::channel_read(raw) {
            Ok(message) => message,
            Err(midl::PEER_CLOSED) => break,
            Err(_) => continue,
        };
        // The compositor sends no handle that the part uses.
        handles.into_iter().for_each(midl::handle_close);

        let Ok(messages) = wire::parse(&bytes) else {
            mikros_rt::log!(Error, "files: a message of the compositor is damaged");
            return ExitCode::FAILURE;
        };
        let mut out = Out::default();

        for message in messages {
            let objects = desktop.objects();
            let event = protocol::event(&objects, message.object, message.opcode, message.args);
            let Ok(Some(event)) = event else {
                continue;
            };
            let (requests, wallpapers) = desktop.event(event, &read);
            out.bytes.extend(requests.bytes);
            out.handles.extend(requests.handles);

            for wallpaper in wallpapers {
                match memory_of(&wallpaper) {
                    Some(memory) => {
                        desktop.give(&mut out, &wallpaper, memory);
                    }
                    None => mikros_rt::log!(Error, "files: no memory for a wallpaper"),
                }
            }
        }
        for line in desktop.log.drain(..) {
            mikros_rt::log!(Error, "files: {line}");
        }
        if send(raw, &out).is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}
