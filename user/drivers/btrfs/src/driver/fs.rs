// SPDX-License-Identifier: GPL-2.0
//! The served file system: the nodes that connections are open to, which
//! connections to the same node share, the tokens of directories, the
//! byte-range locks and watches of connections, and the `Filesystem`
//! service (MIKSPEC-0049.R13). Its root is the top-level subvolume. When
//! that holds `@system`, the root has an entry `system` of its own as well,
//! the root of the system version that the partition's `system` property
//! names, or without one, that `@system/current` names when the file
//! system is mounted (MIKSPEC-0053.R4, MIKSPEC-0053.R13); any other file
//! system's root is the top-level subvolume as it is. On a file system
//! with `@system`, `Sync` commits a transaction, so that the bootloader,
//! which does not read the log tree, sees the change (MIKSPEC-0053.R15).

use crate::driver::acl::Lists;
use crate::driver::change::koids;
use crate::driver::disk::Disk;
use crate::driver::lock::Lock;
use crate::driver::node;
use crate::driver::share::Shares;
use crate::driver::watch::{Watches, event};

use crate::driver::work::{self, blocking};
use crate::linux::Mount;
use crate::linux::node::{
    Attributes as BtrfsAttributes, MODE_DIRECTORY, MODE_SYMLINK, MODE_TYPE, Node as BtrfsNode, Time,
};
use alloc::collections::BTreeMap;
use alloc::rc::{Rc, Weak};
use alloc::string::String;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::task::Waker;
use mikros_acl::Subject;
use mikros_rt::exec::{Reactor, Spawner};
use mikros_rt::interfaces::__midl::{OwnedHandle, ServerEnd};
use mikros_rt::interfaces::mikros::base::Status;

use mikros_rt::interfaces::mikros::fs::{
    Attributes, Error, Filesystem, FilesystemAsyncServer, FilesystemGetRootResponse,
    FilesystemInfo, FilesystemQueryFilesystemResponse, FilesystemRequest, Node, NodeType, Rights,
    WatchKind,
};
use mikros_rt::interfaces::mikros::permissions::{AppNumbersAsyncClient, BrokerAsyncClient};
use mikros_rt::interfaces::mikros::service::{Provider, ProviderAsyncServer, ProviderRequest};
use mikros_rt::sys;

/// The protocol of the published service.
const PROTOCOL: &str = "device.filesystem";

const NS: i64 = 1_000_000_000;
/// The entry of the root that the server adds, and where its target is.
pub const BOOTED: &str = "system";
const SYSTEM: &[u8] = b"@system";
const CURRENT: &[u8] = b"current";

/// What tells nodes apart: the device of their subvolume and their inode
/// number.
pub type Key = (u32, u64);

/// A node that connections are open to. Calls that may wait long take
/// the shim's node to a thread of their own, which the `Arc` lets them.
pub struct Open {
    pub node: Arc<BtrfsNode<'static>>,
    pub key: Key,

    /// The directories and names that the node was found under, which the
    /// watches of those directories hear of its changes by.
    names: RefCell<Vec<(Key, String)>>,
    pub(crate) locks: RefCell<Vec<Lock>>,
    pub(crate) waiting: RefCell<Vec<Waker>>,
    /// The node's access control lists, once read.
    pub(crate) lists: RefCell<Option<Lists>>,
}

impl Open {
    pub fn attributes(&self) -> Result<BtrfsAttributes, Error> {
        self.node.attributes().map_err(error)
    }

    pub fn is_directory(&self) -> Result<bool, Error> {
        Ok(self.attributes()?.mode & MODE_TYPE == MODE_DIRECTORY)
    }
}

pub struct Fs {
    pub mount: &'static Mount,
    pub root: Rc<Open>,
    /// The root of the booted system version, which the root's `system`
    /// names; none when there is none.
    pub booted: Option<Rc<Open>>,
    /// Whether the top-level subvolume holds `@system`.
    pub system_layout: bool,
    opens: RefCell<BTreeMap<Key, Weak<Open>>>,

    /// The directories that tokens name, by the token's object ID.
    pub(crate) tokens: RefCell<BTreeMap<u64, Rc<Open>>>,
    /// The nodes and rights of the connections being served, by the
    /// object ID of their server end, which `CloneRange` finds its
    /// source's by.
    pub(crate) connections: RefCell<BTreeMap<u64, (Rc<Open>, Rights)>>,
    pub watches: Watches,
    /// The files that clients have memory objects of.
    pub shares: Shares,
    next_owner: Cell<u64>,

    pub read_only: bool,
    /// The partition, and whether its `cache` property is
    /// `quick-disconnect` (MIKSPEC-0025.R33), which has every change
    /// durable when its call returns rather than when it is written back
    /// (MIKSPEC-0049.R20).
    disk: &'static Disk,
    quick_disconnect: bool,
    /// The label of the primary superblock, which `QueryFilesystem`
    /// reports.
    label: String,

    /// The `partition_guid` of the partition, which `QueryFilesystem`
    /// reports as the file system's ID.
    pub id: String,
    /// The broker's `Broker` and `AppNumbers`, which subjects'
    /// `admin.acls.manage` is asked for through.
    pub broker: Option<(BrokerAsyncClient, AppNumbersAsyncClient)>,
    pub reactor: Reactor,
    pub spawner: Spawner,
}

/// The protocol's error for a negative errno of the shim.
pub fn error(errno: i32) -> Error {
    match -errno {
        2 => Error::NotFound,
        17 => Error::Exists,
        20 => Error::NotDirectory,
        21 => Error::IsDirectory,
        39 => Error::NotEmpty,
        28 | 122 => Error::NoSpace,
        30 => Error::ReadOnly,
        1 | 13 => Error::AccessDenied,

        22 => Error::Invalid,
        36 => Error::NameTooLong,
        18 => Error::CrossDevice,
        40 => Error::Loop,
        95 | 25 | 38 => Error::NotSupported,
        16 | 26 => Error::Busy,
        27 => Error::TooBig,
        11 => Error::WouldBlock,
        _ => Error::Io,
    }
}

/// A time of the shim's attributes in nanoseconds since 1970.
pub fn utc(time: Time) -> i64 {
    time.seconds
        .saturating_mul(NS)
        .saturating_add(i64::from(time.nanoseconds))
}

/// The shim's time for nanoseconds since 1970.
pub fn time(utc: i64) -> Time {
    Time::new(utc.div_euclid(NS), utc.rem_euclid(NS) as u32)
}

/// The protocol's type of a node of `mode`.
pub fn node_type(mode: u32) -> NodeType {
    match mode & MODE_TYPE {
        MODE_DIRECTORY => NodeType::Directory,
        MODE_SYMLINK => NodeType::Symlink,
        0o140000 => NodeType::Socket,
        _ => NodeType::File,
    }
}

/// The protocol's attributes for the shim's.
pub fn attributes(a: &BtrfsAttributes) -> Attributes {
    Attributes {
        r#type: node_type(a.mode),
        mode: a.mode & 0o7777,
        owner: a.owner,
        size: a.size,
        allocated: a.allocated,

        links: a.links,
        inode: a.inode,
        created: utc(a.created),
        modified: utc(a.modified),
        accessed: utc(a.accessed),
        changed: utc(a.changed),
    }
}

impl Fs {
    /// The file system of `mount`, whose root's `system` is the version that
    /// `system` names, or else the one that `@system/current` names.
    /// Fails with `NOT_FOUND` when `system` names no version in `@system`.
    pub fn new(
        mount: &'static Mount,
        read_only: bool,
        disk: &'static Disk,
        quick_disconnect: bool,
        system: Option<&str>,
        reactor: Reactor,
        spawner: Spawner,
    ) -> Result<Fs, Error> {
        let node = mount.root().map_err(error)?;

        let key = key(&node)?;
        let root = Rc::new(Open::new(Arc::new(node), key));
        let mut opens = BTreeMap::from([(key, Rc::downgrade(&root))]);
        let system_layout = root.node.lookup(SYSTEM).is_ok();
        let version = match system {
            Some(name) => Some(named_version(&root.node, name).ok_or(Error::NotFound)?),
            None => current_version(&root.node),
        };

        let booted = version.map(|node| {
            let booted = Rc::new(Open::new(Arc::new(node.0), node.1));
            booted.names.borrow_mut().push((key, String::from(BOOTED)));
            opens.insert(booted.key, Rc::downgrade(&booted));
            booted
        });

        Ok(Fs {
            mount,
            root,
            booted,
            system_layout,
            opens: RefCell::new(opens),
            tokens: RefCell::new(BTreeMap::new()),
            connections: RefCell::new(BTreeMap::new()),
            watches: Watches::default(),
            shares: Shares::default(),

            next_owner: Cell::new(1),
            read_only,
            disk,
            quick_disconnect,
            label: superblock_label(disk),
            id: String::new(),
            broker: None,
            reactor,
            spawner,
        })
    }

    /// Whether `name` in `dir` is the root's `system` of the system layout,
    /// which the server keeps from being created, removed or renamed. A
    /// file system without `@system/current` has no such entry, and a
    /// `system` of its own is like any other.
    pub fn is_booted(&self, dir: &Open, name: &str) -> bool {
        self.booted.is_some() && dir.key == self.root.key && name == BOOTED
    }

    /// The open node for `node`, found as `name` in `dir`: the one that
    /// connections to the same node share, if there is one.
    /// Forgets the nodes and shared files of the deleted subvolume with
    /// the device `device`: connections keep the nodes they have open,
    /// but a node with the same key is a node of its own from now on.
    pub fn forget_device(&self, device: u32) {
        self.opens.borrow_mut().retain(|key, _| key.0 != device);
        self.shares.forget(device);
    }

    pub fn open(&self, node: BtrfsNode<'static>, dir: Key, name: &str) -> Result<Rc<Open>, Error> {
        let key = key(&node)?;
        Ok(self.open_shared(Arc::new(node), key, dir, name))
    }

    /// The open node for `node`, whose key is `key`, found as `name` in
    /// `dir`, as `open` gives it.
    pub fn open_shared(
        &self,
        node: Arc<BtrfsNode<'static>>,
        key: Key,
        dir: Key,
        name: &str,
    ) -> Rc<Open> {
        let mut opens = self.opens.borrow_mut();

        let open = match opens.get(&key).and_then(Weak::upgrade) {
            Some(open) => open,
            None => {
                let open = Rc::new(Open::new(node, key));
                opens.insert(key, Rc::downgrade(&open));
                open
            }
        };

        drop(opens);
        let mut names = open.names.borrow_mut();
        if !names.iter().any(|(d, n)| *d == dir && n == name) {
            names.push((dir, String::from(name)));
        }
        drop(names);
        open
    }

    /// Notes that the node with `key`, when connections have it open, is
    /// also named `name` in `dir`.
    pub fn note_name(&self, key: Key, dir: Key, name: &str) {
        let Some(open) = self.opens.borrow().get(&key).and_then(Weak::upgrade) else {
            return;
        };
        let mut names = open.names.borrow_mut();
        if !names.iter().any(|(d, n)| *d == dir && n == name) {
            names.push((dir, String::from(name)));
        }
    }

    /// Forgets that a node is named `name` in `dir`, which it no longer
    /// is, and gives it `to` instead if it was moved there.
    pub fn renamed(&self, dir: Key, name: &str, to: Option<(Key, &str)>) {
        for open in self.opens.borrow().values().filter_map(Weak::upgrade) {
            let mut names = open.names.borrow_mut();

            if let Some(at) = names.iter().position(|(d, n)| *d == dir && n == name) {
                match to {
                    Some((d, n)) => names[at] = (d, String::from(n)),
                    None => {
                        names.swap_remove(at);
                    }
                }
            }
        }
    }

    /// Tells the watches of `open` and of the directories that name it
    /// that its contents or attributes changed, as `kind` says.
    pub fn changed(&self, open: &Open, kind: WatchKind) {
        self.watches.notify(open.key, &[event(kind, 0, "")]);
        let names = open.names.borrow().clone();
        for (dir, name) in names {
            self.watches.notify(dir, &[event(kind, 0, &name)]);
        }
    }

    /// Serves `end` as a connection to `open` with `rights` for the user
    /// `user`, writing at the end when `append`, and looking names up
    /// case-insensitively when `folded` (MIKSPEC-0071.R17).
    pub fn serve(
        self: &Rc<Self>,
        end: ServerEnd<Node>,
        open: Rc<Open>,
        rights: Rights,
        subject: Option<Subject>,
        append: bool,
        folded: bool,
    ) {
        // Known from now on, before the task runs, so that a request
        // that follows the one that made the connection finds it.
        let id = koids(end.handle()).map(|(id, _)| id);

        if let Some(id) = id {
            let connection = (open.clone(), rights);
            self.connections.borrow_mut().insert(id, connection);
        }
        let fs = self.clone();
        let task = node::serve(self.clone(), end, open, rights, subject, append, folded);

        self.spawner.spawn(async move {
            task.await;
            if let Some(id) = id {
                fs.connections.borrow_mut().remove(&id);
            }
        });
    }

    /// `result`, that of a call that may have changed the file system,
    /// once a change is durable, with `quick-disconnect`: the call's
    /// success commits the file system, which writes what changed with
    /// the metadata it needs and flushes the partition. A commit that
    /// fails fails the call.
    pub async fn durable<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if result.is_err() || !self.quick_disconnect {
            return result;
        }

        let mount = self.mount;
        blocking(&self.reactor, move || mount.sync())
            .await
            .map_err(error)?;
        result
    }

    /// Writes out every change that the server holds and flushes the
    /// partition, for its driver's `Stop` (MIKSPEC-0049.R20): once the
    /// calls on other threads have returned, the pages that clients
    /// wrote through mappings are marked dirty, and the file system is
    /// committed. The connections still hold the mount, which stays
    /// mounted.
    pub fn write_out(&self) {
        // Requests that wait for a new channel to the partition fail now.
        self.disk.fail();

        work::wait_idle();
        self.shares.harvest();
        let _ = self.mount.sync();
        self.disk.flush();
    }

    /// Continues on `bus`, the channel to the partition that `Reconnect`
    /// gave, with its buffer mapped into `process`.
    pub fn reconnect(&self, bus: OwnedHandle, process: sys::Handle) -> Result<(), Status> {
        self.disk.reconnect(bus, process)
    }

    /// A new owner of locks and watches, for a connection.
    /// Whether the broker allows `subject` `admin.acls.manage`; not
    /// without a connection to it.
    pub async fn may_manage(&self, subject: &Subject) -> bool {
        match &self.broker {
            Some((broker, numbers)) => mikros_acl::midl::may_manage(broker, numbers, subject).await,
            None => false,
        }
    }

    pub fn owner(&self) -> u64 {
        let owner = self.next_owner.get();
        self.next_owner.set(owner + 1);
        owner
    }

    /// What `QueryFilesystem` reports.
    pub fn info(&self) -> Result<FilesystemInfo, Error> {
        let statfs = self.mount.statfs().map_err(error)?;

        Ok(FilesystemInfo {
            r#type: "btrfs".into(),
            block_size: statfs.block_size as u32,
            total_bytes: statfs.blocks * statfs.block_size,
            free_bytes: statfs.blocks_available * statfs.block_size,
            read_only: self.read_only,
            label: self.label.clone(),
            id: self.id.clone(),
        })
    }
}

impl Open {
    fn new(node: Arc<BtrfsNode<'static>>, key: Key) -> Open {
        Open {
            node,
            key,
            names: RefCell::new(Vec::new()),
            locks: RefCell::new(Vec::new()),
            waiting: RefCell::new(Vec::new()),
            lists: RefCell::new(None),
        }
    }
}

/// The root of the system version that `@system/current` in `root`
/// names, and its key, when there is one.
fn current_version(root: &BtrfsNode<'static>) -> Option<(BtrfsNode<'static>, Key)> {
    let system = root.lookup(SYSTEM).ok()?;
    let current = system.lookup(CURRENT).ok()?;
    let mut target = [0u8; 256];
    let len = current.read_link(&mut target).ok()?;

    let name = &target[..len];
    if name.is_empty() || name.contains(&b'/') {
        return None;
    }
    let version = system.lookup(name).ok()?;
    let key = key(&version).ok()?;
    Some((version, key))
}

/// The inode number of the root directory of every subvolume.
const SUBVOLUME_ROOT: u64 = 256;

/// The root of the version subvolume `name` in `@system` of `root`, and
/// its key: a subvolume of its own directly in `@system`.
fn named_version(root: &BtrfsNode<'static>, name: &str) -> Option<(BtrfsNode<'static>, Key)> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let system = root.lookup(SYSTEM).ok()?;

    let version = system.lookup(name.as_bytes()).ok()?;
    let a = version.attributes().ok()?;
    let own = a.mode & MODE_TYPE == MODE_DIRECTORY
        && a.inode == SUBVOLUME_ROOT
        && a.device != key(&system).ok()?.0;
    own.then_some((version, (a.device, a.inode)))
}

pub(crate) fn key(node: &BtrfsNode<'_>) -> Result<Key, Error> {
    let a = node.attributes().map_err(error)?;
    Ok((a.device, a.inode))
}

/// Serves the provider `end` of the published `filesystem` service until
/// it closes: each connection to `device.filesystem` gets `Filesystem`.
pub async fn serve_provider(fs: Rc<Fs>, end: ServerEnd<Provider>) {
    let server = ProviderAsyncServer::new(end, fs.reactor.clone());
    while let Ok(ProviderRequest::Connect(request)) = server.next().await {
        if request.protocol == PROTOCOL {
            let end = ServerEnd::<Filesystem>::new(request.server);
            fs.spawner.spawn(serve_filesystem(fs.clone(), end));
        }
    }
}

/// Serves `Filesystem` on `end`: `GetRoot` gives connections without a
/// subject, and asking for `WRITE` on a read-only file system fails with
/// `READ_ONLY`.
async fn serve_filesystem(fs: Rc<Fs>, end: ServerEnd<Filesystem>) {
    let server = FilesystemAsyncServer::new(end, fs.reactor.clone());

    while let Ok(request) = server.next().await {
        let s = server.server();
        let _ = match request {
            FilesystemRequest::GetRoot(q, r) => {
                if q.rights.contains(Rights::WRITE) && fs.read_only {
                    r.reply(s, Err(Error::ReadOnly))
                } else {
                    fs.serve(q.node, fs.root.clone(), q.rights, None, false, false);
                    r.reply(s, Ok(FilesystemGetRootResponse {}))
                }
            }

            FilesystemRequest::QueryFilesystem(_, r) => r.reply(
                s,
                fs.info()
                    .map(|info| FilesystemQueryFilesystemResponse { info }),
            ),
        };
    }
}

/// Where the primary superblock lies, how long it is, and where it holds
/// its magic and its label, which ends at a 0 or fills its 256 bytes.
const SUPERBLOCK: u64 = 0x10000;
const SUPERBLOCK_SIZE: usize = 4096;
const MAGIC_AT: usize = 0x40;
const MAGIC: &[u8; 8] = b"_BHRfS_M";
const LABEL_AT: usize = 0x12B;
const LABEL_SIZE: usize = 256;
/// The most bytes of a label that `FilesystemInfo` holds.
const LABEL_MAX: usize = 64;

/// The label of the primary superblock on `disk`, cut to `LABEL_MAX`
/// bytes at a character's end: empty without one, or when the superblock
/// cannot be read.
fn superblock_label(disk: &Disk) -> String {
    let mut superblock = alloc::vec![0u8; SUPERBLOCK_SIZE];
    if !disk.read(SUPERBLOCK, &mut superblock) || &superblock[MAGIC_AT..MAGIC_AT + 8] != MAGIC {
        return String::new();
    }

    let raw = &superblock[LABEL_AT..LABEL_AT + LABEL_SIZE];
    let len = raw.iter().position(|&b| b == 0).unwrap_or(LABEL_SIZE);
    let label = String::from_utf8_lossy(&raw[..len]);
    let mut end = label.len().min(LABEL_MAX);
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    String::from(&label[..end])
}
