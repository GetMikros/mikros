// SPDX-License-Identifier: GPL-2.0
//! The requests of a connection about a node's contents and attributes:
//! reading and writing files at an offset or the cursor
//! (MIKSPEC-0049.R14), truncating them, making ranges of them share data
//! (MIKSPEC-0049.R18, MIKSPEC-0053.R5), setting attributes, cloning the
//! connection, and reading symbolic links.

use crate::driver::change::koids;
use crate::driver::dir::link_target;
use crate::driver::fs::{self, error};
use crate::driver::node::{Connection, MODE_BITS};
use crate::driver::work::blocking;
use crate::linux::node::Changes;
use alloc::vec;
use alloc::vec::Vec;
use mikros_rt::interfaces::mikros::fs::*;

/// The most bytes one read returns, the limit of its reply.
const READ_MAX: u32 = 32768;
/// What a read that must not wait fails with when it would.
const EAGAIN: i32 = -11;

impl Connection {
    pub(crate) fn set_attributes(
        &self,
        q: NodeSetAttributesRequest,
    ) -> Result<NodeSetAttributesResponse, Error> {
        self.require_write()?;
        self.allowed(&self.open, Rights::WRITE)?;

        let changes = Changes {
            mode: q
                .mask
                .contains(AttributeMask::MODE)
                .then_some(q.mode & MODE_BITS),
            accessed: q
                .mask
                .contains(AttributeMask::ACCESSED)
                .then(|| fs::time(q.accessed)),

            modified: q
                .mask
                .contains(AttributeMask::MODIFIED)
                .then(|| fs::time(q.modified)),
            owner: None,
            group: None,
        };

        self.open.node.set_attributes(&changes).map_err(error)?;
        self.fs.changed(&self.open, WatchKind::Attributes);
        Ok(NodeSetAttributesResponse {})
    }

    /// Makes `owner` the node's owner, leaving its mode as it is
    /// (MIKSPEC-0049.R27).
    pub(crate) fn set_owner(&self, owner: u32) -> Result<NodeSetOwnerResponse, Error> {
        self.require_write()?;
        if self.subject.is_some_and(|s| s.user != 0) {
            return Err(Error::AccessDenied);
        }

        let changes = Changes {
            mode: None,
            accessed: None,
            modified: None,
            owner: Some(owner),
            group: None,
        };
        self.open.node.set_attributes(&changes).map_err(error)?;
        self.fs.changed(&self.open, WatchKind::Attributes);
        Ok(NodeSetOwnerResponse {})
    }

    pub(crate) fn clone(&self, q: NodeCloneRequest) -> Result<NodeCloneResponse, Error> {
        self.require(q.rights)?;
        self.fs.serve(
            q.node,
            self.open.clone(),
            q.rights,
            self.subject,
            self.append,
            self.folded,
        );
        Ok(NodeCloneResponse {})
    }

    /// The bytes of the file from `offset`, at most `count` of them: what
    /// the page cache holds at once, and the rest on a thread of its own,
    /// as reading it waits for the disk.
    pub(crate) async fn read(&self, offset: u64, count: u32) -> Result<Vec<u8>, Error> {
        self.allowed(&self.open, Rights::READ)?;
        self.file()?;
        let mut data = vec![0u8; count.min(READ_MAX) as usize];

        let done = match self.open.node.read_nowait(offset, &mut data) {
            Ok(n) if n == 0 || n == data.len() => {
                data.truncate(n);
                return Ok(data);
            }
            Ok(n) => n,
            Err(EAGAIN) => 0,
            Err(e) => return Err(error(e)),
        };

        let node = self.open.node.clone();
        blocking(&self.fs.reactor, move || {
            let n = node
                .read(offset + done as u64, &mut data[done..])
                .map_err(error)?;
            data.truncate(done + n);
            Ok(data)
        })
        .await
    }

    pub(crate) async fn read_next(&mut self, count: u32) -> Result<NodeReadNextResponse, Error> {
        let data = self.read(self.cursor, count).await?;
        self.cursor += data.len() as u64;
        Ok(NodeReadNextResponse { data })
    }

    /// Writes `data` at `offset`, or at the end without one, on a thread
    /// of its own, as the writer may wait for writeback: how many bytes
    /// it wrote, and where.
    pub(crate) async fn write(
        &self,
        offset: Option<u64>,
        data: Vec<u8>,
    ) -> Result<(u32, u64), Error> {
        self.require_write()?;

        self.allowed(&self.open, Rights::WRITE)?;
        self.file()?;
        self.not_run()?;
        // An object to run from is not given while this write is under
        // way, as it would change the file under the runner.
        let _writing = self.fs.shares.writing(self.open.key);
        let node = self.open.node.clone();

        let written = blocking(&self.fs.reactor, move || {
            let mut done = 0;
            let mut at = offset;
            let mut start = None;

            // The shim writes a piece at a time; one request writes all.
            while done < data.len() {
                let (n, wrote_at) = match at {
                    Some(at) => (node.write(at, &data[done..]).map_err(error)?, at),
                    None => node.append(&data[done..]).map_err(error)?,
                };

                start.get_or_insert(wrote_at);
                done += n;
                at = Some(wrote_at + n as u64);
                if n == 0 {
                    break;
                }
            }

            Ok((done as u32, start.unwrap_or(offset.unwrap_or(0))))
        })
        .await?;

        self.fs.resized(&self.open, None);
        self.fs.changed(&self.open, WatchKind::Modified);
        Ok(written)
    }

    pub(crate) async fn write_next(
        &mut self,
        data: Vec<u8>,
    ) -> Result<NodeWriteNextResponse, Error> {
        let offset = if self.append { None } else { Some(self.cursor) };
        let (written, at) = self.write(offset, data).await?;
        self.cursor = at + u64::from(written);
        Ok(NodeWriteNextResponse { written })
    }

    /// Fails with `BUSY` while the file is run from an object that is in
    /// use.
    pub(crate) fn not_run(&self) -> Result<(), Error> {
        match self.fs.busy_for_change(&self.open) {
            true => Err(Error::Busy),
            false => Ok(()),
        }
    }

    pub(crate) fn truncate(&self, size: u64) -> Result<(), Error> {
        self.require_write()?;
        self.allowed(&self.open, Rights::WRITE)?;
        self.file()?;
        self.not_run()?;
        // A memory object of the file loses the pages cut off first.
        self.fs.resized(&self.open, Some(size));
        self.open.node.truncate(size).map_err(error)?;
        self.fs.resized(&self.open, None);
        self.fs.changed(&self.open, WatchKind::Modified);
        Ok(())
    }

    /// Makes the range of the file from `offset` share the data of the
    /// range of the file that the connection `source` is open to, which
    /// needs `READ`, without copying it, as btrfs reflinks do. A source
    /// that is no connection of this server is on another file system.
    pub(crate) fn clone_range(&self, q: NodeCloneRangeRequest) -> Result<(), Error> {
        self.require_write()?;
        self.allowed(&self.open, Rights::WRITE)?;
        self.file()?;
        self.not_run()?;
        let (_, server_end) = koids(q.source.handle()).ok_or(Error::Invalid)?;
        let connection = self.fs.connections.borrow().get(&server_end).cloned();
        let (source, rights) = connection.ok_or(Error::CrossDevice)?;

        if !rights.contains(Rights::READ) {
            return Err(Error::AccessDenied);
        }
        // The source's list is met by this connection's subject.
        self.allowed(&source, Rights::READ)?;

        self.open
            .node
            .clone_range(q.offset, &source.node, q.source_offset, q.length)
            .map_err(error)?;
        self.fs.resized(&self.open, None);
        self.fs.changed(&self.open, WatchKind::Modified);
        Ok(())
    }

    /// A memory object with the file's contents (MIKSPEC-0049.R7,
    /// MIKSPEC-0049.R19, MIKSPEC-0053.R6): without `PRIVATE`, the file's
    /// paged object, whose pages are those of the page cache, writable
    /// with `WRITE`; with `PRIVATE`, a copy-on-write clone of it, or,
    /// without `WRITE`, the paged object itself, read-only, for a file
    /// that can never change. It needs `READ`, `EXECUTE` the right
    /// `EXECUTE`, and `WRITE` without `PRIVATE` a connection that may
    /// change the file system.
    pub(crate) fn memory(&self, flags: MemoryFlags) -> Result<NodeGetMemoryObjectResponse, Error> {
        let read = self.allowed(&self.open, Rights::READ).is_ok();

        let may_execute = self.allowed(&self.open, Rights::EXECUTE).is_ok();
        if !read && !may_execute {
            return Err(Error::AccessDenied);
        }

        self.file()?;
        let private = flags.contains(MemoryFlags::PRIVATE);
        let write = flags.contains(MemoryFlags::WRITE);
        let execute = flags.contains(MemoryFlags::EXECUTE);
        if execute && !may_execute {
            return Err(Error::AccessDenied);
        }

        if write {
            self.allowed(&self.open, Rights::WRITE)?;
            if !private {
                self.require_write()?;
            }
        }

        let file = self.fs.shared(&self.open)?;
        // An object to write, or to run from, waits while the other is in
        // use; the check and the making of the object are one step, as
        // the calls of this server run one at a time.
        if !private && write && file.busy_for_change() {
            return Err(Error::Busy);
        }

        if !private
            && execute
            && (file.busy_for_execute() || self.fs.shares.is_writing(self.open.key))
        {
            return Err(Error::Busy);
        }

        let rights = crate::driver::share::rights(read, write, execute);
        let memory = match private {
            true if write || !self.open.node.unchangeable() => file.clone_private(rights)?,
            true => file.handle_pinned(rights)?,
            false => {
                let memory = file.handle(rights)?;
                file.gave(execute, write);
                memory
            }
        };
        Ok(NodeGetMemoryObjectResponse { memory })
    }

    /// Syncs the node, after marking the pages that clients wrote through
    /// mappings of a memory object of it dirty, on a thread of its own,
    /// as syncing waits for the disk. On a file system with `@system`,
    /// the whole file system is committed instead, so that the change does
    /// not wait in the log tree.
    pub(crate) async fn sync(&self) -> Result<(), Error> {
        if let Some(file) = self.fs.shares.get(self.open.key) {
            file.harvest();
        }

        if self.fs.system_layout {
            let mount = self.fs.mount;
            return blocking(&self.fs.reactor, move || mount.sync().map_err(error)).await;
        }
        let node = self.open.node.clone();
        blocking(&self.fs.reactor, move || node.sync().map_err(error)).await
    }

    pub(crate) fn seek(
        &mut self,
        offset: i64,
        origin: SeekOrigin,
    ) -> Result<NodeSeekResponse, Error> {
        self.file().map_err(|_| Error::Invalid)?;

        let base = match origin {
            SeekOrigin::Start => 0,
            SeekOrigin::Current => self.cursor,
            SeekOrigin::End => self.open.attributes()?.size,
            SeekOrigin::Unknown(_) => return Err(Error::Invalid),
        };
        let position = i128::from(base) + i128::from(offset);
        self.cursor = u64::try_from(position).map_err(|_| Error::Invalid)?;
        Ok(NodeSeekResponse {
            position: self.cursor,
        })
    }

    pub(crate) async fn read_link(&self) -> Result<NodeReadLinkResponse, Error> {
        self.allowed(&self.open, Rights::READ)?;
        Ok(NodeReadLinkResponse {
            target: link_target(&self.open, &self.fs.reactor).await?,
        })
    }
}
