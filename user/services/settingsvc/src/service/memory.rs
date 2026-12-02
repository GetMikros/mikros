//! Files that the protocols pass as memory objects.

use mikros_rt::interfaces::__midl::OwnedHandle;
use mikros_rt::sys;

/// The most bytes of a file that the service takes (MIKSPEC-0107.R13).
pub const FILE_MAX: u64 = 1 << 20;
const PAGE: u64 = 4096;

/// The rights of an object that is given out: it can be moved to the
/// client, read and mapped, and inspected, but not written.
const TRANSFER: u32 = 1 << 1;
const READ: u32 = 1 << 2;
const MAP: u32 = 1 << 5;
const INSPECT: u32 = 1 << 9;

/// The `size` bytes of the memory object `handle`, when it is not larger
/// than a file may be.
pub fn read(handle: &OwnedHandle, size: u64) -> Option<Vec<u8>> {
    if size > FILE_MAX {
        return None;
    }

    let mut data = vec![0u8; size as usize];
    // SAFETY: the pointer and length describe `data`.
    let status = unsafe { sys::mem_read(handle.raw(), 0, data.as_mut_ptr(), size) };
    (status == mikros_rt::OK).then_some(data)
}

/// A memory object that holds `bytes`, which its holder can read and map.
pub fn make(bytes: &[u8]) -> Option<OwnedHandle> {
    let size = (bytes.len() as u64).next_multiple_of(PAGE).max(PAGE);
    let mut raw = 0;

    // SAFETY: the out pointer is valid for the call.
    if unsafe { sys::mem_create(size, 0, &mut raw) } != mikros_rt::OK {
        return None;
    }
    // SAFETY: the kernel just created the handle for us.
    let memory = unsafe { OwnedHandle::from_raw(raw) };
    // SAFETY: the pointer and length describe `bytes`.
    let written = unsafe { sys::mem_write(raw, 0, bytes.as_ptr(), bytes.len() as u64) };
    if written != mikros_rt::OK {
        return None;
    }

    let mut given = 0;
    // SAFETY: the out pointer is valid for the call.
    let status =
        unsafe { sys::handle_duplicate(memory.raw(), TRANSFER | READ | MAP | INSPECT, &mut given) };
    // SAFETY: the kernel just created the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(given) })
}
