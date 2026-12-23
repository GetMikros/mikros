//! One connection to a node of the file system.

use crate::memfs::{Directory, Id, Kind, Resolved};
use crate::service::file::{Failed, File};
use crate::service::fs::{self, Fs, Socket};
use crate::service::watch::event;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;

use alloc::vec::Vec;
use core::cell::Cell;
use core::future::poll_fn;
use core::task::Poll;
use mikros_acl::{Checksum, Subject};
use mikros_rt::interfaces::__midl::{Error as MidlError, ServerEnd};
use mikros_rt::interfaces::mikros::fs::*;

/// The most bytes one read returns, the limit of its reply.
const READ_MAX: u32 = 32768;
/// The most entries one directory read returns, the limit of its reply.
const ENTRIES_MAX: usize = 64;
/// The bits of a mode that are stored.
const MODE_BITS: u32 = 0o7777;

struct Connection {
    fs: Rc<Fs>,
    node: Id,
    rights: Rights,
    /// Whom the connection is for, which the access lists of nodes
    /// apply to, and whom the nodes it makes belong to.
    subject: Option<Subject>,
    cursor: u64,

    append: bool,
    /// Whether the connection looks names up case-insensitively, as it was
    /// opened with `CASE_INSENSITIVE` (MIKSPEC-0071.R17).
    folded: bool,
    /// The owner of the connection's locks.
    owner: u64,
    /// Whether the connection ended, which ends a lock that waits.
    closed: Rc<Cell<bool>>,
}

/// Serves the connection on `end` to `node` until the client closes it or
/// sends an invalid message, and then lets go of `node`.
pub async fn serve(
    fs: Rc<Fs>,
    end: ServerEnd<Node>,
    node: Id,
    rights: Rights,
    subject: Option<Subject>,
    append: bool,
    folded: bool,
) {
    let server = Rc::new(NodeAsyncServer::new(end, fs.reactor.clone()));

    let owner = fs.owner();
    let closed = Rc::new(Cell::new(false));
    let mut connection = Connection {
        fs,
        node,
        rights,

        subject,
        cursor: 0,
        append,
        folded,
        owner,
        closed: closed.clone(),
    };

    while let Ok(request) = server.next().await {
        match request {
            // A lock that waits does not hold up the connection's other
            // calls, `Unlock` included, and ends with the connection
            // (MIKSPEC-0049.R38).
            NodeRequest::Lock(q, r) if q.wait => {
                let waiter = Connection {
                    fs: connection.fs.clone(),

                    node,
                    rights,
                    subject: connection.subject,
                    cursor: 0,
                    append: false,
                    folded,
                    owner,
                    closed: closed.clone(),
                };

                let server = server.clone();
                connection.fs.spawner.spawn(async move {
                    let locked = waiter.lock(q).await;
                    let _ = r.reply(server.server(), locked.map(|()| NodeLockResponse {}));
                });
            }

            NodeRequest::Lock(q, r) => {
                let locked = connection.lock(q).await;
                let _ = r.reply(server.server(), locked.map(|()| NodeLockResponse {}));
            }
            // So does asking the broker whether a list may be set.
            NodeRequest::SetAcl(q, r) => {
                let set = connection.set_acl(q).await;
                let _ = r.reply(server.server(), set.map(|()| NodeSetAclResponse {}));
            }
            request => connection.handle(request, server.server()),
        }
    }

    // Before the locks go, which wakes the waiting ones.
    closed.set(true);
    connection.fs.unlock(node, owner, (0, u64::MAX));
    connection.fs.watches.end(owner);
    connection.fs.close(node);
}

/// The rights of a memory object handed out: DUPLICATE, TRANSFER, READ,
/// MAP and INSPECT, with WRITE and EXECUTE only when asked for.
fn memory_rights(read: bool, write: bool, execute: bool) -> u32 {
    let base = 1 << 0 | 1 << 1 | 1 << 5 | 1 << 9;
    base | if read { 1 << 2 } else { 0 }
        | if write { 1 << 3 } else { 0 }
        | if execute { 1 << 4 } else { 0 }
}

/// The range of a lock from `start` with `length` bytes, 0 meaning to the
/// end of the file, `end` excluded.
fn range(start: u64, length: u64) -> Result<(u64, u64), Error> {
    match length {
        0 => Ok((start, u64::MAX)),
        n => Ok((start, start.checked_add(n).ok_or(Error::Invalid)?)),
    }
}

fn failed(e: Failed) -> Error {
    match e {
        Failed::NoSpace => Error::NoSpace,
        Failed::Io => Error::Io,
        Failed::Busy => Error::Busy,
    }
}

impl Connection {
    fn handle(&mut self, request: NodeRequest, s: &NodeServer) {
        use NodeRequest as R;

        // A reply that cannot be sent means that the client went away,
        // which the next read finds.
        let _ = match request {
            R::GetAttributes(_, r) => {
                let attributes = self.attributes(self.node);
                r.reply(
                    s,
                    attributes.map(|attributes| NodeGetAttributesResponse { attributes }),
                )
            }

            R::SetAttributes(q, r) => r.reply(s, self.set_attributes(q)),
            R::Clone(q, r) => r.reply(s, self.clone(q)),
            // Nothing is ever more durable than memory.
            R::Sync(_, r) => r.reply(s, Ok(NodeSyncResponse {})),
            R::QueryFilesystem(_, r) => r.reply(
                s,
                Ok(NodeQueryFilesystemResponse {
                    info: self.fs.info(),
                }),
            ),

            R::Read(q, r) => r.reply(
                s,
                self.read(q.offset, q.count)
                    .map(|data| NodeReadResponse { data }),
            ),
            R::ReadNext(q, r) => r.reply(s, self.read_next(q.count)),
            R::Write(q, r) => {
                let written = self
                    .write(Some(q.offset), &q.data)
                    .map(|_| q.data.len() as u32);
                r.reply(s, written.map(|written| NodeWriteResponse { written }))
            }

            R::Append(q, r) => r.reply(
                s,
                self.write(None, &q.data)
                    .map(|offset| NodeAppendResponse { offset }),
            ),
            R::WriteNext(q, r) => r.reply(s, self.write_next(&q.data)),
            R::Truncate(q, r) => {
                r.reply(s, self.truncate(q.size).map(|()| NodeTruncateResponse {}))
            }
            R::Seek(q, r) => r.reply(s, self.seek(q.offset, q.origin)),
            R::Open(q, r) => r.reply(s, self.open(q)),

            R::ReadDirectory(q, r) => r.reply(s, self.read_directory(q.cookie, q.attributes)),
            R::Unlink(q, r) => r.reply(
                s,
                self.unlink(&q.name, q.directory)
                    .map(|()| NodeUnlinkResponse {}),
            ),
            R::GetToken(_, r) => r.reply(s, self.token()),
            R::Rename(q, r) => r.reply(s, self.rename(q).map(|()| NodeRenameResponse {})),
            R::Link(q, r) => r.reply(s, self.link(q).map(|()| NodeLinkResponse {})),

            R::CreateSymlink(q, r) => {
                let created = self.create_symlink(&q.name, q.target);
                r.reply(s, created.map(|()| NodeCreateSymlinkResponse {}))
            }
            R::ReadLink(_, r) => r.reply(s, self.read_link()),
            // Memory cannot share data between files.
            R::CloneRange(_, r) => r.reply(s, Err(Error::NotSupported)),
            R::GetMemoryObject(q, r) => r.reply(s, self.memory(q.flags)),
            // Not there yet.
            R::GetRevocableMemoryObject(_, r) => r.reply(s, Err(Error::NotSupported)),
            R::SetOwner(q, r) => r.reply(s, self.set_owner(q.owner)),
            R::GetAcl(q, r) => r.reply(s, self.get_acl(q.default)),

            R::Access(_, r) => r.reply(s, self.access()),
            R::SetAcl(_, r) => r.reply(s, Err(Error::Invalid)),
            R::Restrict(q, r) => r.reply(s, self.restrict(q)),
            R::Exchange(q, r) => r.reply(s, self.exchange(q).map(|()| NodeExchangeResponse {})),
            R::Lock(_, r) => r.reply(s, Err(Error::Invalid)),
            R::Unlock(q, r) => r.reply(
                s,
                self.unlock(q.start, q.length)
                    .map(|()| NodeUnlockResponse {}),
            ),

            R::Watch(q, r) => r.reply(s, self.watch(q).map(|()| NodeWatchResponse {})),
            R::Unwatch(q, r) => r.reply(s, self.unwatch(q.cookie).map(|()| NodeUnwatchResponse {})),
            R::BindSocket(q, r) => {
                r.reply(s, self.bind_socket(q).map(|()| NodeBindSocketResponse {}))
            }
            R::ConnectSocket(q, r) => {
                let connected = self.connect_socket(q);
                r.reply(s, connected.map(|()| NodeConnectSocketResponse {}))
            }
        };
    }

    fn require(&self, rights: Rights) -> Result<(), Error> {
        match self.rights.contains(rights) {
            true => Ok(()),
            false => Err(Error::AccessDenied),
        }
    }

    /// Fails with `ACCESS_DENIED` unless the connection has `rights` and
    /// the access list of `id` allows them to its subject
    /// (MIKSPEC-0049.R25).
    fn allowed(&self, id: Id, rights: Rights) -> Result<(), Error> {
        self.require(rights)?;
        let tree = self.fs.tree.borrow();

        let node = tree.get(id).ok_or(Error::NotFound)?;
        let subject = self.subject.as_ref();
        match mikros_acl::permits(subject, node.acl.as_deref(), node.owner, rights.0) {
            true => Ok(()),
            false => Err(Error::AccessDenied),
        }
    }

    /// The owner of the nodes the connection makes.
    fn new_owner(&self) -> u32 {
        mikros_acl::new_owner(self.subject.as_ref())
    }

    /// The rights with which the connection's operations would be
    /// allowed: its own, as far as the node's access list grants them
    /// to its subject (MIKSPEC-0049.R36).
    fn access(&self) -> Result<NodeAccessResponse, Error> {
        let tree = self.fs.tree.borrow();
        let node = tree.get(self.node).ok_or(Error::NotFound)?;
        let subject = self.subject.as_ref();
        let rights = mikros_acl::access(subject, node.acl.as_deref(), node.owner, self.rights.0);
        Ok(NodeAccessResponse {
            rights: Rights(rights),
        })
    }

    /// The node's access list, or with `default` a directory's default
    /// list (MIKSPEC-0049.R26, MIKSPEC-0049.R31).
    fn get_acl(&self, default: bool) -> Result<NodeGetAclResponse, Error> {
        let tree = self.fs.tree.borrow();
        let node = tree.get(self.node).ok_or(Error::NotFound)?;
        let entries = match (default, &node.acl, &node.default_acl) {
            (false, Some(list), _) | (true, _, Some(list)) => mikros_acl::midl::to_midl(list),
            _ => mikros_acl::midl::of_mode(node.mode, node.is_directory(), default)?,
        };
        Ok(NodeGetAclResponse { entries })
    }

    /// Replaces the node's access list, setting its mode from it, or a
    /// directory's default list, which an empty list removes. A subject
    /// other than user 0 and the node's owner needs `admin.acls.manage`.
    async fn set_acl(&self, q: NodeSetAclRequest) -> Result<(), Error> {
        self.require(Rights::WRITE)?;
        let (owner, directory) = {
            let tree = self.fs.tree.borrow();
            let node = tree.get(self.node).ok_or(Error::NotFound)?;
            (node.owner, node.is_directory())
        };

        if q.default && !directory {
            return Err(Error::NotDirectory);
        }
        let list = match q.default && q.entries.is_empty() {
            true => None,
            false => Some(mikros_acl::midl::from_midl(&q.entries)?),
        };

        if let Some(subject) = &self.subject
            && mikros_acl::needs_manage(Some(subject), owner)
            && !self.fs.may_manage(subject).await
        {
            return Err(Error::AccessDenied);
        }
        let mut tree = self.fs.tree.borrow_mut();
        let node = tree.get_mut(self.node).ok_or(Error::NotFound)?;

        match (q.default, list) {
            (true, list) => node.default_acl = list,
            (false, Some(list)) => {
                node.mode = mikros_acl::mode_of(&list, node.mode);
                node.acl = mikros_acl::is_extended(&list).then_some(list);
            }
            (false, None) => {}
        }

        node.times.changed = fs::now();
        drop(tree);
        self.fs.changed(self.node, WatchKind::Attributes);
        Ok(())
    }

    /// Serves `q.node` as a connection to the same node with the same
    /// rights for the subject of `q`: `BAD_STATE` when this connection
    /// has a subject already (MIKSPEC-0049.R35).
    fn restrict(&self, q: NodeRestrictRequest) -> Result<NodeRestrictResponse, Error> {
        if self.subject.is_some() {
            return Err(Error::BadState);
        }

        let subject = Subject {
            user: q.user,
            app: q.app,
            pid: q.pid,
            koid: q.koid,
            admin: q.admin,
            portable_checksum: Checksum::new(&q.portable_checksum).ok_or(Error::Invalid)?,
        };

        self.fs.serve(
            q.node,
            self.node,
            self.rights,
            Some(subject),
            self.append,
            self.folded,
        );
        Ok(NodeRestrictResponse {})
    }

    fn attributes(&self, id: Id) -> Result<Attributes, Error> {
        let tree = self.fs.tree.borrow();
        let node = tree.get(id).ok_or(Error::NotFound)?;
        let (r#type, size, allocated) = match &node.kind {
            Kind::Directory(_) => (NodeType::Directory, 0, 0),
            Kind::File(f) => (NodeType::File, f.size, f.allocated()),
            Kind::Symlink(t) => (NodeType::Symlink, t.len() as u64, 0),
            Kind::Socket(_) => (NodeType::Socket, 0, 0),
        };

        Ok(Attributes {
            r#type,
            mode: node.mode,
            owner: node.owner,
            size,
            allocated,
            links: tree.links(id),

            inode: id,
            created: node.times.created,
            modified: node.times.modified,
            accessed: node.times.accessed,
            changed: node.times.changed,
        })
    }

    /// Makes `owner` the node's owner (MIKSPEC-0049.R27).
    fn set_owner(&self, owner: u32) -> Result<NodeSetOwnerResponse, Error> {
        self.require(Rights::WRITE)?;
        if self.subject.is_some_and(|s| s.user != 0) {
            return Err(Error::AccessDenied);
        }
        let mut tree = self.fs.tree.borrow_mut();

        let node = tree.get_mut(self.node).ok_or(Error::NotFound)?;
        node.owner = owner;
        node.times.changed = fs::now();
        drop(tree);
        self.fs.changed(self.node, WatchKind::Attributes);
        Ok(NodeSetOwnerResponse {})
    }

    fn set_attributes(
        &self,
        q: NodeSetAttributesRequest,
    ) -> Result<NodeSetAttributesResponse, Error> {
        self.allowed(self.node, Rights::WRITE)?;
        let mut tree = self.fs.tree.borrow_mut();
        let node = tree.get_mut(self.node).ok_or(Error::NotFound)?;
        if q.mask.contains(AttributeMask::MODE) {
            node.mode = q.mode & MODE_BITS;
        }

        if q.mask.contains(AttributeMask::ACCESSED) {
            node.times.accessed = q.accessed;
        }
        if q.mask.contains(AttributeMask::MODIFIED) {
            node.times.modified = q.modified;
        }
        node.times.changed = fs::now();
        drop(tree);
        self.fs.changed(self.node, WatchKind::Attributes);
        Ok(NodeSetAttributesResponse {})
    }

    fn clone(&self, q: NodeCloneRequest) -> Result<NodeCloneResponse, Error> {
        self.require(q.rights)?;
        self.fs.serve(
            q.node,
            self.node,
            q.rights,
            self.subject,
            self.append,
            self.folded,
        );
        Ok(NodeCloneResponse {})
    }

    /// Runs `f` on the file of this connection. A file without memory yet
    /// learns the budget to charge it to.
    fn with_file<R>(&self, f: impl FnOnce(&mut File) -> Result<R, Error>) -> Result<R, Error> {
        let new = matches!(
            self.fs.tree.borrow().get(self.node).map(|n| &n.kind),
            Some(Kind::File(file)) if file.mem.is_none()
        );
        let budget = new.then(|| self.fs.budget_of(self.node)).flatten();
        let mut tree = self.fs.tree.borrow_mut();

        match &mut tree.get_mut(self.node).ok_or(Error::NotFound)?.kind {
            Kind::File(file) => {
                if file.mem.is_none() {
                    file.charge = budget;
                }
                f(file)
            }
            Kind::Directory(_) => Err(Error::IsDirectory),
            _ => Err(Error::Invalid),
        }
    }

    /// Marks this connection's node modified now.
    fn modified(&self) {
        if let Some(node) = self.fs.tree.borrow_mut().get_mut(self.node) {
            let now = fs::now();
            node.times.modified = now;
            node.times.changed = now;
        }
    }

    fn read(&self, offset: u64, count: u32) -> Result<Vec<u8>, Error> {
        self.allowed(self.node, Rights::READ)?;
        let count = count.min(READ_MAX) as usize;
        self.with_file(|file| file.read(offset, count).map_err(failed))
    }

    /// A memory object with the file's contents: with `PRIVATE` a
    /// copy-on-write clone of its own, and otherwise the file's own
    /// object, writable when asked for. `WRITE` without `PRIVATE` needs
    /// the right, as `EXECUTE` does.
    fn memory(&self, flags: MemoryFlags) -> Result<NodeGetMemoryObjectResponse, Error> {
        let read = self.allowed(self.node, Rights::READ).is_ok();
        let may_execute = self.allowed(self.node, Rights::EXECUTE).is_ok();

        if !read && !may_execute {
            return Err(Error::AccessDenied);
        }
        let execute = flags.contains(MemoryFlags::EXECUTE);
        if execute && !may_execute {
            return Err(Error::AccessDenied);
        }
        let write = flags.contains(MemoryFlags::WRITE);

        let private = flags.contains(MemoryFlags::PRIVATE);
        if write {
            self.allowed(self.node, Rights::WRITE)?;
        }
        let rights = memory_rights(read, write, execute);

        let memory = self.with_file(|file| {
            let made = if private {
                file.private(rights)
            } else {
                file.shared(rights, &self.fs)
            };
            made.map_err(failed)
        })?;
        Ok(NodeGetMemoryObjectResponse { memory })
    }

    /// Takes a byte-range lock of the file, waiting for it when asked to
    /// and otherwise failing with `WOULD_BLOCK` when it conflicts. A
    /// shared lock needs `READ`, and an exclusive one `WRITE`, as `fcntl`
    /// does.
    async fn lock(&self, q: NodeLockRequest) -> Result<(), Error> {
        self.with_file(|_| Ok(()))?;

        let exclusive = match q.kind {
            LockKind::Shared => false,
            LockKind::Exclusive => true,
            LockKind::Unknown(_) => return Err(Error::Invalid),
        };
        self.require(if exclusive {
            Rights::WRITE
        } else {
            Rights::READ
        })?;

        let range = range(q.start, q.length)?;
        poll_fn(|cx| {
            if self.closed.get() {
                return Poll::Ready(Err(Error::Io));
            }
            let waker = q.wait.then_some(cx.waker());

            match self
                .fs
                .try_lock(self.node, self.owner, exclusive, range, waker)
            {
                true => Poll::Ready(Ok(())),
                false if q.wait => Poll::Pending,
                false => Poll::Ready(Err(Error::WouldBlock)),
            }
        })
        .await
    }

    fn unlock(&self, start: u64, length: u64) -> Result<(), Error> {
        self.with_file(|_| Ok(()))?;
        self.fs.unlock(self.node, self.owner, range(start, length)?);
        Ok(())
    }

    /// Adds a socket node `q.name` with the mode `q.mode` to this
    /// directory, referring to `q.listener`.
    fn bind_socket(&self, q: NodeBindSocketRequest) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        self.free_folded(self.node, &q.name)?;
        let socket = Socket {
            listener: SocketListenerClient::new(q.listener),
        };
        let mode = q.mode & MODE_BITS;
        let mut tree = self.fs.tree.borrow_mut();

        let created = tree.create(
            self.node,
            &q.name,
            Kind::Socket(socket),
            mode,
            self.new_owner(),
            fs::now(),
        );

        drop(tree);
        created.map_err(fs::error)?;
        self.fs
            .watches
            .notify(self.node, &[event(WatchKind::Created, 0, &q.name)]);
        Ok(())
    }

    /// Sends `Accept` with `q.connection` and `q.type` to the listener of
    /// the socket node `q.name` of this directory: `INVALID` for a node
    /// that is not a socket, `REFUSED` once the listener has closed, and
    /// `WOULD_BLOCK` when it cannot take the message.
    fn connect_socket(&self, q: NodeConnectSocketRequest) -> Result<(), Error> {
        self.require(Rights::WRITE)?;
        let (_, id) = self.find(self.node, &q.name)?.ok_or(Error::NotFound)?;
        let tree = self.fs.tree.borrow();

        let Some(Kind::Socket(socket)) = tree.get(id).map(|n| &n.kind) else {
            return Err(Error::Invalid);
        };
        match socket.listener.accept(q.connection, q.r#type) {
            Ok(()) => Ok(()),
            Err(MidlError::Closed) => Err(Error::Refused),
            Err(_) => Err(Error::WouldBlock),
        }
    }

    /// Watches this node for the changes `q.mask` selects, sending events
    /// with `q.cookie` to `q.watcher`.
    fn watch(&self, q: NodeWatchRequest) -> Result<(), Error> {
        self.require(Rights::READ)?;
        self.fs
            .watches
            .add(self.owner, self.node, q.mask, q.cookie, q.watcher);
        Ok(())
    }

    /// Ends this connection's watches with `cookie`: `NOT_FOUND` without
    /// one.
    fn unwatch(&self, cookie: u64) -> Result<(), Error> {
        match self.fs.watches.remove(self.owner, cookie) {
            true => Ok(()),
            false => Err(Error::NotFound),
        }
    }

    fn read_next(&mut self, count: u32) -> Result<NodeReadNextResponse, Error> {
        let data = self.read(self.cursor, count)?;
        self.cursor += data.len() as u64;
        Ok(NodeReadNextResponse { data })
    }

    /// Writes `data` at `offset`, or at the end without one, and returns
    /// where it went.
    fn write(&self, offset: Option<u64>, data: &[u8]) -> Result<u64, Error> {
        self.allowed(self.node, Rights::WRITE)?;

        let at = self.with_file(|file| {
            let at = offset.unwrap_or(file.size);
            if at
                .checked_add(data.len() as u64)
                .is_none_or(|end| end > i64::MAX as u64)
            {
                return Err(Error::TooBig);
            }
            file.write(at, data).map(|()| at).map_err(failed)
        })?;

        self.modified();
        self.fs.changed(self.node, WatchKind::Modified);
        Ok(at)
    }

    fn write_next(&mut self, data: &[u8]) -> Result<NodeWriteNextResponse, Error> {
        let offset = if self.append { None } else { Some(self.cursor) };
        let at = self.write(offset, data)?;
        self.cursor = at + data.len() as u64;
        Ok(NodeWriteNextResponse {
            written: data.len() as u32,
        })
    }

    fn truncate(&self, size: u64) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        if size > i64::MAX as u64 {
            return Err(Error::TooBig);
        }
        self.with_file(|file| file.truncate(size).map_err(failed))?;
        self.modified();
        self.fs.changed(self.node, WatchKind::Modified);
        Ok(())
    }

    fn seek(&mut self, offset: i64, origin: SeekOrigin) -> Result<NodeSeekResponse, Error> {
        let size = self
            .with_file(|file| Ok(file.size))
            .map_err(|_| Error::Invalid)?;
        let base = match origin {
            SeekOrigin::Start => 0,
            SeekOrigin::Current => self.cursor,
            SeekOrigin::End => size,
            SeekOrigin::Unknown(_) => return Err(Error::Invalid),
        };

        let position = i128::from(base) + i128::from(offset);
        self.cursor = u64::try_from(position).map_err(|_| Error::Invalid)?;
        Ok(NodeSeekResponse {
            position: self.cursor,
        })
    }

    fn is_directory(&self, id: Id) -> bool {
        self.fs
            .tree
            .borrow()
            .get(id)
            .is_some_and(|n| n.is_directory())
    }

    fn open(&self, q: NodeOpenRequest) -> Result<NodeOpenResponse, Error> {
        self.require(q.rights)?;
        if !self.is_directory(self.node) {
            return Err(Error::NotDirectory);
        }
        let no_follow = q.flags.contains(OpenFlags::NO_FOLLOW);
        let folded = q.flags.contains(OpenFlags::CASE_INSENSITIVE);

        let create = q.flags.contains(OpenFlags::CREATE);
        let want_dir = q.flags.contains(OpenFlags::DIRECTORY) || q.path.ends_with('/');
        let resolved = self
            .fs
            .tree
            .borrow()
            .resolve_with(self.node, &q.path, no_follow, folded, create)
            .map_err(fs::error)?;

        let id = match resolved {
            Resolved::Redirect(target) => {
                return Ok(NodeOpenResponse {
                    r#type: NodeType::Symlink,
                    redirect: Some(target),
                });
            }

            Resolved::Missing { parent, name } if q.flags.contains(OpenFlags::CREATE) => {
                self.allowed(parent, Rights::WRITE)?;
                let kind = match q.flags.contains(OpenFlags::DIRECTORY) {
                    true => Kind::Directory(Directory::default()),
                    false => Kind::File(File::default()),
                };
                let mode = q.mode & MODE_BITS;
                let mut tree = self.fs.tree.borrow_mut();

                let id = tree
                    .create(parent, &name, kind, mode, self.new_owner(), fs::now())
                    .map_err(fs::error)?;
                drop(tree);
                let created = event(WatchKind::Created, 0, &name);
                self.fs.watches.notify(parent, &[created]);
                id
            }

            Resolved::Missing { .. } => return Err(Error::NotFound),
            Resolved::Node(_) if q.flags.contains(OpenFlags::CREATE | OpenFlags::EXCLUSIVE) => {
                return Err(Error::Exists);
            }
            Resolved::Node(id) => id,
        };

        let r#type = self.attributes(id)?.r#type;
        if want_dir && r#type != NodeType::Directory {
            return Err(Error::NotDirectory);
        }
        if r#type == NodeType::Socket {
            return Err(Error::Invalid);
        }

        if q.flags.contains(OpenFlags::TRUNCATE) && r#type == NodeType::File {
            self.allowed(id, Rights::WRITE)?;
            let mut tree = self.fs.tree.borrow_mut();
            if let Some(Kind::File(file)) = tree.get_mut(id).map(|n| &mut n.kind) {
                file.truncate(0).map_err(failed)?;
            }
            drop(tree);
            self.fs.changed(id, WatchKind::Modified);
        }

        let append = q.flags.contains(OpenFlags::APPEND);
        self.fs
            .serve(q.node, id, q.rights, self.subject, append, folded);
        Ok(NodeOpenResponse {
            r#type,
            redirect: None,
        })
    }

    fn read_directory(
        &self,
        cookie: u64,
        attributes: bool,
    ) -> Result<NodeReadDirectoryResponse, Error> {
        self.allowed(self.node, Rights::READ)?;
        let (found, next) = self
            .fs
            .tree
            .borrow()
            .list(self.node, cookie, ENTRIES_MAX)
            .map_err(fs::error)?;

        let mut entries = Vec::with_capacity(found.len());
        for (name, id) in found {
            let attrs = self.attributes(id)?;
            entries.push(DirEntry {
                name,
                r#type: attrs.r#type,
                inode: id,
                attributes: attributes.then(|| Box::new(attrs)),
            });
        }
        Ok(NodeReadDirectoryResponse { entries, next })
    }

    fn unlink(&self, name: &str, directory: bool) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        let name = match self.find(self.node, name)? {
            Some((own, _)) => own,
            None => String::from(name),
        };
        let name = name.as_str();
        let removed = self
            .fs
            .tree
            .borrow_mut()
            .unlink(self.node, name, directory, fs::now());

        let removed = removed.map_err(fs::error)?;
        self.fs
            .watches
            .notify(self.node, &[event(WatchKind::Removed, 0, name)]);
        if removed.last {
            self.fs
                .watches
                .notify(removed.id, &[event(WatchKind::SelfRemoved, 0, "")]);
            self.fs.unnamed(removed.id);
        }
        Ok(())
    }

    fn token(&self) -> Result<NodeGetTokenResponse, Error> {
        self.require(Rights::WRITE)?;
        if !self.is_directory(self.node) {
            return Err(Error::NotDirectory);
        }
        Ok(NodeGetTokenResponse {
            token: self.fs.token(self.node)?,
        })
    }

    fn rename(&self, q: NodeRenameRequest) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        let to = self.fs.token_dir(&q.target).ok_or(Error::CrossDevice)?;
        self.allowed(to, Rights::WRITE)?;
        let (name, moved) = self.find(self.node, &q.name)?.ok_or(Error::NotFound)?;

        // An entry equal to the new name under case folding is replaced as
        // one of exactly that name: the moved entry takes that entry's own
        // name, which replaces it, and then the new name as given. The
        // moved entry itself only changes its case.
        let replacing = match self.find(to, &q.new_name)? {
            Some((own, id)) if own != q.new_name && !(id == moved && to == self.node) => Some(own),
            _ => None,
        };

        let q = NodeRenameRequest { name, ..q };
        let target = replacing.as_deref().unwrap_or(&q.new_name);
        let mut tree = self.fs.tree.borrow_mut();
        let replaced = tree
            .rename(self.node, &q.name, to, target, fs::now())
            .map_err(fs::error)?;
        if let Some(own) = &replacing {
            // Nothing is named `new_name` exactly, so this replaces none.
            tree.rename(to, own, to, &q.new_name, fs::now())
                .map_err(fs::error)?;
        }

        drop(tree);
        let cookie = self.fs.watches.move_cookie();
        let from = event(WatchKind::MovedFrom, cookie, &q.name);
        let into = event(WatchKind::MovedTo, cookie, &q.new_name);
        if to == self.node {
            self.fs.watches.notify(to, &[from, into]);
        } else {
            self.fs.watches.notify(self.node, &[from]);
            self.fs.watches.notify(to, &[into]);
        }

        self.fs
            .watches
            .notify(moved, &[event(WatchKind::SelfMoved, 0, "")]);

        if let Some(replaced) = replaced
            && replaced.last
        {
            self.fs
                .watches
                .notify(replaced.id, &[event(WatchKind::SelfRemoved, 0, "")]);
            self.fs.unnamed(replaced.id);
        }
        Ok(())
    }

    /// Swaps the entry `q.name` of this directory with the entry
    /// `q.other_name` of the directory of `q.target` (MIKSPEC-0049.R33).
    fn exchange(&self, q: NodeExchangeRequest) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        let to = self.fs.token_dir(&q.target).ok_or(Error::CrossDevice)?;
        self.allowed(to, Rights::WRITE)?;

        let (name, a) = self.find(self.node, &q.name)?.ok_or(Error::NotFound)?;
        let (other, b) = self.find(to, &q.other_name)?.ok_or(Error::NotFound)?;
        self.fs
            .tree
            .borrow_mut()
            .exchange(self.node, &name, to, &other, fs::now())
            .map_err(fs::error)?;

        // Each node moved from its name to the other's.
        for (node, (from, old), (into, new)) in [
            (a, (self.node, &name), (to, &other)),
            (b, (to, &other), (self.node, &name)),
        ] {
            let cookie = self.fs.watches.move_cookie();
            self.fs
                .watches
                .notify(from, &[event(WatchKind::MovedFrom, cookie, old)]);

            self.fs
                .watches
                .notify(into, &[event(WatchKind::MovedTo, cookie, new)]);
            self.fs
                .watches
                .notify(node, &[event(WatchKind::SelfMoved, 0, "")]);
        }
        Ok(())
    }

    fn link(&self, q: NodeLinkRequest) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        let to = self.fs.token_dir(&q.target).ok_or(Error::CrossDevice)?;
        self.allowed(to, Rights::WRITE)?;
        let (name, _) = self.find(self.node, &q.name)?.ok_or(Error::NotFound)?;
        self.free_folded(to, &q.new_name)?;
        let q = NodeLinkRequest { name, ..q };

        let linked = self
            .fs
            .tree
            .borrow_mut()
            .link(self.node, &q.name, to, &q.new_name, fs::now());
        let id = linked.map_err(fs::error)?;
        self.fs
            .watches
            .notify(to, &[event(WatchKind::Created, 0, &q.new_name)]);
        self.fs.changed(id, WatchKind::Attributes);
        Ok(())
    }

    fn create_symlink(&self, name: &str, target: String) -> Result<(), Error> {
        self.allowed(self.node, Rights::WRITE)?;
        if target.is_empty() {
            return Err(Error::Invalid);
        }
        self.free_folded(self.node, name)?;
        let mut tree = self.fs.tree.borrow_mut();

        let created = tree.create(
            self.node,
            name,
            Kind::Symlink(target),
            0o777,
            self.new_owner(),
            fs::now(),
        );

        drop(tree);
        created.map_err(fs::error)?;
        self.fs
            .watches
            .notify(self.node, &[event(WatchKind::Created, 0, name)]);
        Ok(())
    }

    /// The entry `name` of the directory `dir` and its own name: on a
    /// case-insensitive connection, as `Open` with `CASE_INSENSITIVE`
    /// finds it, and otherwise exactly.
    fn find(&self, dir: Id, name: &str) -> Result<Option<(String, Id)>, Error> {
        let tree = self.fs.tree.borrow();
        tree.find(dir, name, self.folded).map_err(fs::error)
    }

    /// Fails with `EXISTS` on a case-insensitive connection when the
    /// directory `dir` holds an entry equal to the new name `name` under
    /// case folding.
    fn free_folded(&self, dir: Id, name: &str) -> Result<(), Error> {
        let tree = self.fs.tree.borrow();
        match self.folded && tree.find(dir, name, true).map_err(fs::error)?.is_some() {
            true => Err(Error::Exists),
            false => Ok(()),
        }
    }

    fn read_link(&self) -> Result<NodeReadLinkResponse, Error> {
        self.allowed(self.node, Rights::READ)?;

        match &self
            .fs
            .tree
            .borrow()
            .get(self.node)
            .ok_or(Error::NotFound)?
            .kind
        {
            Kind::Symlink(target) => Ok(NodeReadLinkResponse {
                target: target.clone(),
            }),

            _ => Err(Error::Invalid),
        }
    }
}
