// SPDX-License-Identifier: GPL-2.0
//! The nodes of a mounted btrfs, which the program walks one name at a
//! time: the calls of `shim/file.c` and `shim/write.c`.

use crate::linux::{Mount, result};
use alloc::vec::Vec;
use core::ffi::{CStr, c_char, c_int, c_long, c_void};
use core::marker::PhantomData;

unsafe extern "C" {
    fn mikros_btrfs_root(mount: *mut c_void, node: *mut *mut c_void) -> i32;
    fn mikros_btrfs_share(node: *mut c_void, cookie: u64) -> i32;
    fn mikros_btrfs_lend_page(node: *mut c_void, index: u64, page: *mut *mut u8) -> i32;
    fn mikros_btrfs_lent(node: *mut c_void);
    #[cfg(test)]
    fn mikros_btrfs_unpin(node: *mut c_void, max: usize) -> usize;
    fn mikros_btrfs_harvest(node: *mut c_void);
    fn mikros_btrfs_unchangeable(node: *mut c_void) -> bool;
    #[allow(dead_code)]
    fn mikros_btrfs_unshare(node: *mut c_void);

    fn mikros_btrfs_lookup(
        dir: *mut c_void,
        name: *const c_char,
        len: u32,
        node: *mut *mut c_void,
    ) -> i32;

    fn mikros_btrfs_lookup_cached(
        dir: *mut c_void,
        name: *const c_char,
        len: u32,
        node: *mut *mut c_void,
    ) -> i32;
    fn mikros_btrfs_put(node: *mut c_void);
    fn mikros_btrfs_get_attributes(node: *mut c_void, attributes: *mut Attributes) -> i32;

    fn mikros_btrfs_read(
        node: *mut c_void,
        offset: u64,
        buf: *mut u8,
        count: usize,
        nowait: bool,
    ) -> c_long;

    fn mikros_btrfs_read_link(node: *mut c_void, buf: *mut u8, size: c_int) -> i32;
    fn mikros_btrfs_read_dir(
        dir: *mut c_void,
        cookie: *mut u64,
        entry: extern "C" fn(*mut c_void, *const u8, c_int, u64, u32) -> bool,
        arg: *mut c_void,
    ) -> i32;

    fn mikros_btrfs_create(
        dir: *mut c_void,
        name: *const c_char,
        len: u32,
        kind: c_int,
        mode: u32,
        target: *const c_char,
        node: *mut *mut c_void,
    ) -> i32;
    fn mikros_btrfs_remove(dir: *mut c_void, name: *const c_char, len: u32, directory: bool)
    -> i32;

    fn mikros_btrfs_rename(
        dir: *mut c_void,
        name: *const c_char,
        len: u32,
        new_dir: *mut c_void,
        new_name: *const c_char,
        new_len: u32,
        flags: u32,
    ) -> i32;

    fn mikros_btrfs_link(
        node: *mut c_void,
        new_dir: *mut c_void,
        new_name: *const c_char,
        new_len: u32,
    ) -> i32;
    fn mikros_btrfs_write(node: *mut c_void, offset: u64, buf: *const u8, count: usize) -> c_long;

    fn mikros_btrfs_append(
        node: *mut c_void,
        buf: *const u8,
        count: usize,
        offset: *mut u64,
    ) -> c_long;
    fn mikros_btrfs_truncate(node: *mut c_void, size: u64) -> i32;

    fn mikros_btrfs_set_attributes(
        node: *mut c_void,
        mask: u32,
        mode: u32,
        accessed: *const Time,
        modified: *const Time,
        owner: u32,
        group: u32,
    ) -> i32;

    fn mikros_btrfs_sync(node: *mut c_void) -> i32;
    fn mikros_btrfs_get_xattr(
        node: *mut c_void,
        name: *const c_char,
        buf: *mut u8,
        size: core::ffi::c_ulong,
    ) -> i32;

    fn mikros_btrfs_set_xattr(
        node: *mut c_void,
        name: *const c_char,
        value: *const u8,
        size: core::ffi::c_ulong,
    ) -> i32;

    fn mikros_btrfs_clone_range(
        dst: *mut c_void,
        dst_offset: u64,
        src: *mut c_void,
        src_offset: u64,
        len: u64,
    ) -> i64;
}

/// A time, in seconds and nanoseconds since 1970 in UTC.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Time {
    pub seconds: i64,
    pub nanoseconds: u32,
    unused: u32,
}

impl Time {
    pub const fn new(seconds: i64, nanoseconds: u32) -> Self {
        Time {
            seconds,
            nanoseconds,
            unused: 0,
        }
    }
}

/// The attributes that `Node::set_attributes()` sets, with their values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// The permission bits.
    pub mode: Option<u32>,
    pub accessed: Option<Time>,
    pub modified: Option<Time>,
    pub owner: Option<u32>,
    pub group: Option<u32>,
}

/// Flags of `Node::rename()`, as Linux's `RENAME_` flags. The driver
/// passes neither yet; the tests do.
#[allow(dead_code)]
pub const RENAME_NOREPLACE: u32 = 1;
#[allow(dead_code)]
pub const RENAME_EXCHANGE: u32 = 2;

/// The attributes of a node.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    /// The type and permission bits, as Linux's `st_mode`.
    pub mode: u32,
    pub owner: u32,
    pub group: u32,
    /// The device of the node's file system, which each subvolume has
    /// one of its own of: with `inode`, what tells nodes apart.
    pub device: u32,

    pub size: u64,
    /// The bytes of the disk that the node takes.
    pub allocated: u64,
    pub links: u64,
    pub inode: u64,
    /// Zero when the file system does not know it.
    pub created: Time,
    pub modified: Time,
    pub accessed: Time,
    pub changed: Time,
}

/// The type bits of `Attributes::mode`.
pub const MODE_TYPE: u32 = 0o170000;
pub const MODE_DIRECTORY: u32 = 0o040000;
#[allow(dead_code)]
pub const MODE_FILE: u32 = 0o100000;
pub const MODE_SYMLINK: u32 = 0o120000;

/// The errno of an extended attribute that is not there.
const ENODATA: i32 = -61;

/// The types of directory entries, as Linux's `DT_` values, which the
/// tests use. The driver has its own constants for the types it serves.
#[allow(dead_code)]
pub const ENTRY_DIRECTORY: u32 = 4;
#[allow(dead_code)]
pub const ENTRY_FILE: u32 = 8;
#[allow(dead_code)]
pub const ENTRY_SYMLINK: u32 = 10;

/// A node of a mount, which it cannot outlive.
pub struct Node<'m> {
    pub(crate) node: *mut c_void,
    mount: PhantomData<&'m Mount>,
}

// SAFETY: the shim's calls on a node may come from any thread.
unsafe impl Send for Node<'_> {}
unsafe impl Sync for Node<'_> {}

impl Mount {
    /// The root directory of the mount.
    pub fn root(&self) -> Result<Node<'_>, i32> {
        let mut node = core::ptr::null_mut();
        // SAFETY: the mount is mounted, and the pointer is valid for the
        // call.
        result(unsafe { mikros_btrfs_root(self.0, &mut node) })?;

        Ok(Node {
            node,
            mount: PhantomData,
        })
    }
}

/// What `Node::read_dir()` hands its callback.
type EntryFn<'f> = &'f mut dyn FnMut(&[u8], u64, u32) -> bool;

extern "C" fn entry(arg: *mut c_void, name: *const u8, len: c_int, inode: u64, kind: u32) -> bool {
    // SAFETY: `read_dir()` passes a pointer to its callback, and the shim
    // the entry's name, both for the call.
    unsafe {
        let callback = &mut *arg.cast::<EntryFn<'_>>();
        callback(core::slice::from_raw_parts(name, len as usize), inode, kind)
    }
}

impl<'m> Node<'m> {
    /// The node that `name` names in this directory, without following
    /// it if it is a symbolic link.
    pub fn lookup(&self, name: &[u8]) -> Result<Node<'m>, i32> {
        let len = u32::try_from(name.len()).map_err(|_| -36)?;
        let mut node = core::ptr::null_mut();

        // SAFETY: the node is alive, and the pointers are valid for the
        // call.
        result(unsafe { mikros_btrfs_lookup(self.node, name.as_ptr().cast(), len, &mut node) })?;
        Ok(Node {
            node,
            mount: PhantomData,
        })
    }

    /// The node that `name` names in this directory, as `lookup` finds
    /// it, but only from the dentry cache, so that it never waits for the
    /// disk: `-ENOENT` when the cache knows there is none, and `-EAGAIN`
    /// when the cache does not know the name.
    pub fn lookup_cached(&self, name: &[u8]) -> Result<Node<'m>, i32> {
        let len = u32::try_from(name.len()).map_err(|_| -36)?;
        let mut node = core::ptr::null_mut();

        // SAFETY: as for `lookup()`.
        result(unsafe {
            mikros_btrfs_lookup_cached(self.node, name.as_ptr().cast(), len, &mut node)
        })?;
        Ok(Node {
            node,
            mount: PhantomData,
        })
    }

    pub fn attributes(&self) -> Result<Attributes, i32> {
        let mut attributes = Attributes::default();
        // SAFETY: as for `lookup()`.
        result(unsafe { mikros_btrfs_get_attributes(self.node, &mut attributes) })?;
        Ok(attributes)
    }

    /// Reads a file from `offset` into `buf`: how many bytes it read, 0 at
    /// the end.
    pub fn read(&self, offset: u64, buf: &mut [u8]) -> Result<usize, i32> {
        self.read_at(offset, buf, false)
    }

    /// Reads what the page cache holds of a file from `offset` into
    /// `buf`, as `read()` does, without waiting for the disk, whose
    /// reading it starts for the rest: fewer bytes than asked, or
    /// `EAGAIN` when it would have waited before reading any.
    pub fn read_nowait(&self, offset: u64, buf: &mut [u8]) -> Result<usize, i32> {
        self.read_at(offset, buf, true)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], nowait: bool) -> Result<usize, i32> {
        // SAFETY: as for `lookup()`; the shim writes at most `buf.len()`
        // bytes.
        let read =
            unsafe { mikros_btrfs_read(self.node, offset, buf.as_mut_ptr(), buf.len(), nowait) };
        usize::try_from(read).map_err(|_| read as i32)
    }

    /// Copies the target of a symbolic link into `buf`: its length.
    pub fn read_link(&self, buf: &mut [u8]) -> Result<usize, i32> {
        let size = c_int::try_from(buf.len()).unwrap_or(c_int::MAX);
        // SAFETY: as for `read()`.
        let len = unsafe { mikros_btrfs_read_link(self.node, buf.as_mut_ptr(), size) };
        usize::try_from(len).map_err(|_| len)
    }

    /// Lists the directory from position `cookie`, 0 at its start, "."
    /// and ".." too, calling `entry(name, inode, type)` with an
    /// `ENTRY_` type for each entry until it returns false, which leaves
    /// that entry for the next call, or the directory ends. `cookie`
    /// becomes the position to go on from.
    pub fn read_dir(
        &self,
        cookie: &mut u64,
        mut entry_fn: impl FnMut(&[u8], u64, u32) -> bool,
    ) -> Result<(), i32> {
        let mut callback: EntryFn<'_> = &mut entry_fn;

        // SAFETY: as for `lookup()`; the shim calls `entry` with the
        // callback only during the call.
        result(unsafe {
            mikros_btrfs_read_dir(
                self.node,
                cookie,
                entry,
                (&mut callback as *mut EntryFn<'_>).cast(),
            )
        })
    }
}

/// What `Node::create()` makes.
#[derive(Clone, Copy, Debug)]
pub enum Kind<'t> {
    File,
    Directory,
    /// A symbolic link to the target.
    Symlink(&'t core::ffi::CStr),
}

fn name_len(name: &[u8]) -> Result<u32, i32> {
    u32::try_from(name.len()).map_err(|_| -36)
}

impl<'m> Node<'m> {
    /// Makes `name` in this directory, with the permission bits `mode`
    /// for a file or a directory.
    pub fn create(&self, name: &[u8], kind: Kind<'_>, mode: u32) -> Result<Node<'m>, i32> {
        let (kind, target) = match kind {
            Kind::File => (1, core::ptr::null()),
            Kind::Directory => (2, core::ptr::null()),
            Kind::Symlink(target) => (3, target.as_ptr()),
        };
        let mut node = core::ptr::null_mut();

        // SAFETY: the node is alive, and the pointers are valid for the
        // call.
        result(unsafe {
            mikros_btrfs_create(
                self.node,
                name.as_ptr().cast(),
                name_len(name)?,
                kind,
                mode,
                target,
                &mut node,
            )
        })?;

        Ok(Node {
            node,
            mount: PhantomData,
        })
    }

    /// Removes `name` from this directory: an empty directory if
    /// `directory`, anything else otherwise.
    pub fn remove(&self, name: &[u8], directory: bool) -> Result<(), i32> {
        // SAFETY: as for `create()`.
        result(unsafe {
            mikros_btrfs_remove(self.node, name.as_ptr().cast(), name_len(name)?, directory)
        })
    }

    /// Moves `name` of this directory to `new_name` in `new_dir`, with
    /// `RENAME_` flags.
    pub fn rename(
        &self,
        name: &[u8],
        new_dir: &Node<'m>,
        new_name: &[u8],
        flags: u32,
    ) -> Result<(), i32> {
        // SAFETY: as for `create()`.
        result(unsafe {
            mikros_btrfs_rename(
                self.node,
                name.as_ptr().cast(),
                name_len(name)?,
                new_dir.node,
                new_name.as_ptr().cast(),
                name_len(new_name)?,
                flags,
            )
        })
    }

    /// Names this node, which must not be a directory, `new_name` in
    /// `new_dir` too.
    pub fn link(&self, new_dir: &Node<'m>, new_name: &[u8]) -> Result<(), i32> {
        // SAFETY: as for `create()`.
        result(unsafe {
            mikros_btrfs_link(
                self.node,
                new_dir.node,
                new_name.as_ptr().cast(),
                name_len(new_name)?,
            )
        })
    }

    /// Writes `data` to a file at `offset`: how many bytes it wrote.
    pub fn write(&self, offset: u64, data: &[u8]) -> Result<usize, i32> {
        // SAFETY: as for `create()`; the shim reads at most `data.len()`
        // bytes.
        let written = unsafe { mikros_btrfs_write(self.node, offset, data.as_ptr(), data.len()) };
        usize::try_from(written).map_err(|_| written as i32)
    }

    /// Writes `data` at the end of a file: how many bytes it wrote, and
    /// where.
    pub fn append(&self, data: &[u8]) -> Result<(usize, u64), i32> {
        let mut offset = 0;
        // SAFETY: as for `write()`.
        let written =
            unsafe { mikros_btrfs_append(self.node, data.as_ptr(), data.len(), &mut offset) };
        let written = usize::try_from(written).map_err(|_| written as i32)?;
        Ok((written, offset))
    }

    pub fn truncate(&self, size: u64) -> Result<(), i32> {
        // SAFETY: as for `create()`.
        result(unsafe { mikros_btrfs_truncate(self.node, size) })
    }

    /// Makes `len` bytes of this file from `offset` share the data of the
    /// file `source` from `source_offset`, without copying it, a `len` of
    /// 0 meaning to the end of `source`: how many bytes.
    pub fn clone_range(
        &self,
        offset: u64,
        source: &Node<'_>,
        source_offset: u64,
        len: u64,
    ) -> Result<u64, i32> {
        // SAFETY: as for `create()`, for both nodes.
        let cloned =
            unsafe { mikros_btrfs_clone_range(self.node, offset, source.node, source_offset, len) };

        u64::try_from(cloned).map_err(|_| cloned as i32)
    }

    /// Sets the attributes that `changes` holds; the change time becomes
    /// the present.
    pub fn set_attributes(&self, changes: &Changes) -> Result<(), i32> {
        let mut mask = 0;
        let mut set = |bit: u32, present: bool| {
            if present {
                mask |= bit;
            }
        };

        set(0x1, changes.mode.is_some());
        set(0x2, changes.accessed.is_some());
        set(0x4, changes.modified.is_some());
        set(0x8, changes.owner.is_some());
        set(0x10, changes.group.is_some());

        let accessed = changes.accessed.unwrap_or_default();
        let modified = changes.modified.unwrap_or_default();

        // SAFETY: as for `create()`.
        result(unsafe {
            mikros_btrfs_set_attributes(
                self.node,
                mask,
                changes.mode.unwrap_or(0),
                &accessed,
                &modified,
                changes.owner.unwrap_or(0),
                changes.group.unwrap_or(0),
            )
        })
    }

    /// The value of the extended attribute `name`, none when the node has
    /// none, at most `max` bytes of it.
    pub fn xattr(&self, name: &CStr, max: usize) -> Result<Option<Vec<u8>>, i32> {
        let mut value = alloc::vec![0u8; max];
        // SAFETY: as for `create()`; the shim writes at most `max` bytes
        // to `value` and reads the name to its NUL.
        let ret = unsafe {
            mikros_btrfs_get_xattr(self.node, name.as_ptr(), value.as_mut_ptr(), max as _)
        };

        match ret {
            ENODATA => Ok(None),
            n if n < 0 => Err(n),
            n => {
                value.truncate(n as usize);
                Ok(Some(value))
            }
        }
    }

    /// Sets the extended attribute `name` to `value`, or removes it, which
    /// need not be there, without one; the change time becomes the
    /// present.
    pub fn set_xattr(&self, name: &CStr, value: Option<&[u8]>) -> Result<(), i32> {
        let (at, len) = value.map_or((core::ptr::null(), 0), |v| (v.as_ptr(), v.len()));
        // SAFETY: as for `create()`; the shim reads `len` bytes at `at`
        // and the name to its NUL.
        result(unsafe { mikros_btrfs_set_xattr(self.node, name.as_ptr(), at, len as _) })
    }

    /// Puts the node's data and attributes, and the entries that name
    /// it, on stable storage.
    pub fn sync(&self) -> Result<(), i32> {
        // SAFETY: as for `create()`.
        result(unsafe { mikros_btrfs_sync(self.node) })
    }
}

impl Drop for Node<'_> {
    fn drop(&mut self) {
        // SAFETY: the node is alive, and nothing uses it after this.
        unsafe { mikros_btrfs_put(self.node) }
    }
}

/// A file whose page cache the program shares with a paged memory object
/// of the host's, by lending the frames of its folios (`shim/share.c`):
/// a handle to its node that any thread may use, as long as the node is
/// alive.
#[derive(Clone, Copy, Debug)]
pub struct Shared(*mut c_void);

// SAFETY: the shim's calls on a node may come from any thread.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Node<'_> {
    /// Shares the page cache of this file with the host's paged memory
    /// object `cookie`, which the host's `mikros_host_share_` calls name,
    /// for as long as the program runs. Fails with `EINVAL` for a node
    /// that is not a file, and `EEXIST` for one shared already.
    pub fn share(&self, cookie: u64) -> Result<Shared, i32> {
        // SAFETY: as for `create()`.
        result(unsafe { mikros_btrfs_share(self.node, cookie) })?;
        Ok(Shared(self.node))
    }

    /// Whether the node can never change: it is on a read-only mount or
    /// in a read-only subvolume.
    pub fn unchangeable(&self) -> bool {
        // SAFETY: as for `create()`.
        unsafe { mikros_btrfs_unchangeable(self.node) }
    }
}

impl Shared {
    /// Gets page `index` of the file ready to lend: reads it, and returns
    /// its address in the shim's memory, which stays the page cache's
    /// while lent. `lent()` must follow once the host has lent it or
    /// given up. Fails with `ENXIO` past the end of the file.
    ///
    /// # Safety
    ///
    /// The node that shared the file must be alive.
    pub unsafe fn lend_page(&self, index: u64) -> Result<*mut u8, i32> {
        let mut page = core::ptr::null_mut();

        // SAFETY: the caller vouches for the node; the out pointer is
        // valid for the call.
        result(unsafe { mikros_btrfs_lend_page(self.0, index, &mut page) })?;
        Ok(page)
    }

    /// Ends a lend that `lend_page()` got ready.
    ///
    /// # Safety
    ///
    /// As for `lend_page()`.
    pub unsafe fn lent(&self) {
        // SAFETY: the caller vouches for the node.
        unsafe { mikros_btrfs_lent(self.0) }
    }

    /// Lets go of the folios of at most `max` lent pages that the object
    /// no longer has after its clean pages are evicted, as reclaim does:
    /// how many.
    ///
    /// # Safety
    ///
    /// As for `lend_page()`.
    #[cfg(test)]
    pub unsafe fn unpin(&self, max: usize) -> usize {
        // SAFETY: the caller vouches for the node.
        unsafe { mikros_btrfs_unpin(self.0, max) }
    }

    /// Stops sharing the file, once no page is lent any more nor a lend
    /// under way: the folios of the pages lent go back to the page
    /// cache's care, and the inode may go.
    ///
    /// # Safety
    ///
    /// As for `lend_page()`, and the pages lent must no longer be used.
    ///
    /// The driver does not call it yet, so a shared file keeps its pages.
    #[allow(dead_code)]
    pub unsafe fn unshare(&self) {
        // SAFETY: the caller vouches for the node and the pages.
        unsafe { mikros_btrfs_unshare(self.0) }
    }

    /// Marks the folios of the object's dirty pages dirty, so that btrfs
    /// writes back what clients wrote through mappings.
    ///
    /// # Safety
    ///
    /// As for `lend_page()`.
    pub unsafe fn harvest(&self) {
        // SAFETY: the caller vouches for the node.
        unsafe { mikros_btrfs_harvest(self.0) }
    }
}
