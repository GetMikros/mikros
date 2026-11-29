//! A boot service of the test image of the USB volumes run, which checks
//! that the FAT, exFAT and btrfs volumes of USB disks with a GPT, an MBR
//! and no partition table appear in `/volumes`, can be read and written
//! there, and go away when the disks are unplugged.
//!
//! Started without `/volumes`, it grants its own app ID and user
//! `user.volumes.access` through the broker and starts a copy of itself, which
//! has `/volumes` in its namespace. For each of the volumes in `LABELS`,
//! the copy waits for it, reads `HELLO.TXT`, which the runner put there,
//! also through the volume's ID, which its file system gives, checks that
//! `/volumes` lists it once by its name, writes `WRITTEN.TXT` and reads it

//! back. It then kills the xHCI driver
//! and writes `AGAIN.TXT` on the first volume, which the USB mass storage
//! driver sends again once the restarted xHCI driver gives it a new
//! channel; every other driver must still run as the process it was, and
//! every volume is used again. It then kills the USB mass storage
//! drivers, which the device manager starts again once the xHCI driver
//! reset their devices, and writes `RESET.TXT` on the first volume
//! meanwhile; again every other driver must still run as the process it
//! was, and every volume is used again. It then logs `READY`. The runner then
//! unplugs the disks, and the copy logs `GONE` once every volume has left
//! `/volumes`. A failed check logs `FAILED` with what failed.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use mikros_rt::exec::{Executor, Reactor};
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle, endpoints};
use mikros_rt::interfaces::mikros::base::Status;

use mikros_rt::interfaces::mikros::driver::{Volumes, VolumesAsyncClient};
use mikros_rt::interfaces::mikros::fs::{Node, NodeAsyncClient, OpenFlags, Rights};
use mikros_rt::interfaces::mikros::permissions::{Broker, BrokerAsyncClient, Decision, Grant};
use mikros_rt::interfaces::mikros::process::{
    HandleRole, LauncherAsyncClient, SpawnRequest, StartupHandle, StatusKind, WaitOptions,
};
use mikros_rt::interfaces::mikros::service::DirectoryAsyncClient;
use mikros_rt::{PANIC_EXIT_CODE, managed, sys};

mikros_rt::raw_main!(main);

const BINARY: &str = "/system/services/system.volumes-probe/volumes-probe";
const BROKER: &str = "mikros.permissions.Broker";
const VOLUMES_PERMISSION: &str = "user.volumes.access";
const VOLUMES: &str = "/volumes";
/// The device manager's service of volumes, the volume that is ejected
/// and mounted, the volumes utility, and the program that checks the
/// paths that `realpath` gives.
const DEVICE_VOLUMES: &str = "device.volumes";
const EJECTED: &str = "WHOLEFAT";
const UTILITY: &str = "/system/bin/volumes";
const VOLUME_PATH: &str = "/system/bin/volume-path";

/// The volumes' labels, and the files on them.
/// The volumes of the GPT disk, those of the MBR disk, its btrfs on a
/// logical partition of the Linux type, and the FAT on a disk without a
/// partition table.
const LABELS: [&str; 6] = [
    "USBSTICK", "USBBTRFS", "GPTEXFAT", "MBRFAT", "MBRBTRFS", "WHOLEFAT",
];
const HELLO: &str = "HELLO.TXT";
const HELLO_TEXT: &[u8] = b"hello from the host\n";
const WRITTEN: &str = "WRITTEN.TXT";
const WRITTEN_TEXT: &[u8] = b"written on Mikros\n";
const AGAIN: &str = "AGAIN.TXT";

const AGAIN_TEXT: &[u8] = b"written across an xHCI restart\n";
const RESET: &str = "RESET.TXT";
const RESET_TEXT: &[u8] = b"written across a USB device reset\n";
const HOST_DRIVER: &str = "system.driver.xhci";
const STORAGE_DRIVER: &str = "system.driver.usbstorage";
const DRIVER_PREFIX: &str = "system.driver.";
const KILL: u32 = 9;
/// How long a killed driver may take to run again, and then how long
/// the device manager has to reconnect the devices below it.
const RESTART_LIMIT: i64 = 30_000 * MS;
const SETTLE: i64 = 3_000 * MS;

/// The lines the runner waits for.
const READY: &str = "volumes-probe: read and wrote the USB volumes";
const GONE: &str = "volumes-probe: the USB volumes are gone";
/// The ID of the log handle among the user handles.
const LOG_ID: u32 = 2;
/// The user of the caller, for `Spawn`.
const CALLER_USER: u32 = u32::MAX;
const SAME_RIGHTS: u32 = 1 << 31;
const MS: i64 = 1_000_000;
/// How long the volume may take to come, and to go.
const LIMIT: i64 = 60_000 * MS;
const RW: Rights = Rights(Rights::READ.0 | Rights::WRITE.0);

fn now() -> i64 {
    let mut now = 0;
    // SAFETY: the out pointer is valid for the call.
    unsafe { sys::clock_get_monotonic(&mut now) };
    now
}

fn main(bootstrap: sys::Handle, _arg2: u64) -> i64 {
    let Ok(mut executor) = Executor::new() else {
        return PANIC_EXIT_CODE;
    };
    let reactor = executor.reactor().clone();
    let received = executor.block_on(managed::receive_async(bootstrap, reactor.clone(), |_| {}));
    let Ok(mut managed) = received else {
        return PANIC_EXIT_CODE;
    };

    let log = managed
        .handles
        .iter()
        .position(|h| h.role == HandleRole::User && h.id == LOG_ID)
        .map(|at| managed.handles.remove(at).handle);
    if let Some(log) = &log {
        mikros_rt::log::set_handle(log.raw());
    }

    let volumes = managed
        .namespace
        .into_iter()
        .find(|e| e.path == VOLUMES)
        .map(|e| NodeAsyncClient::new(e.directory, reactor.clone()));
    let header = managed.header;

    let checked = match volumes {
        Some(volumes) => {
            let launcher = LauncherAsyncClient::new(header.launcher, reactor.clone());
            let directory = DirectoryAsyncClient::new(header.directory, reactor.clone());
            executor.block_on(use_volumes(&volumes, &directory, &launcher, &reactor))
        }

        None => {
            let directory = DirectoryAsyncClient::new(header.directory, reactor.clone());
            let launcher = LauncherAsyncClient::new(header.launcher, reactor.clone());

            let started = start_copy(
                &directory,
                &launcher,
                &reactor,
                (header.user, &header.app_id),
                log,
            );
            executor.block_on(started)
        }
    };

    match checked {
        Ok(()) => 0,
        Err(what) => {
            mikros_rt::log!(Error, "volumes-probe: FAILED: {}", what);
            1
        }
    }
}

/// Grants `app_id` and `user` `user.volumes.access`, and starts a copy of the
/// probe, which gets `/volumes` and the log handle `log`.
async fn start_copy(
    directory: &DirectoryAsyncClient,
    launcher: &LauncherAsyncClient,
    reactor: &Reactor,
    (user, app_id): (u32, &str),
    log: Option<OwnedHandle>,
) -> Result<(), &'static str> {
    let (client, server) = endpoints::<Broker>().map_err(|_| "making a channel")?;

    let connected = directory
        .connect(BROKER.into(), None, server.into_handle())
        .await;

    if !matches!(connected, Ok(Ok(_))) {
        return Err("connecting to the broker");
    }
    let broker = BrokerAsyncClient::new(ClientEnd::new(client.into_handle()), reactor.clone());

    let grant = Grant {
        user,
        app_id: app_id.into(),
        permission: VOLUMES_PERMISSION.into(),
        decision: Decision::Allowed,
    };
    if !matches!(broker.set_grant(grant).await, Ok(Ok(_))) {
        return Err("granting user.volumes.access");
    }

    let mut handles = Vec::new();
    if let Some(log) = log {
        let copy = duplicate(&log).ok_or("copying the log handle")?;
        handles.push(StartupHandle {
            role: HandleRole::User,
            id: LOG_ID,
            handle: copy,
        });
    }

    let request = SpawnRequest {
        path: BINARY.into(),
        arguments: arguments(&[BINARY]).ok_or("making the arguments")?,
        handles,
        app_id: None,
        user: CALLER_USER,
        login_session: false,
        new_session: false,
        working_directory: None,
        umask: u32::MAX,
    };

    match launcher.spawn(request).await {
        Ok(Ok(_)) => Ok(()),
        _ => Err("starting the copy"),
    }
}

/// Uses each volume in `volumes`, restarts the xHCI driver through
/// `launcher` as `restart_host_controller` does, uses each volume again,
/// logs `READY`, and logs `GONE` once they have left.
async fn use_volumes(
    volumes: &NodeAsyncClient,
    directory: &DirectoryAsyncClient,
    launcher: &LauncherAsyncClient,
    reactor: &Reactor,
) -> Result<(), &'static str> {
    for label in LABELS {
        use_volume(volumes, reactor, label).await?;
    }

    for (driver, file, text) in [
        (HOST_DRIVER, AGAIN, AGAIN_TEXT),
        (STORAGE_DRIVER, RESET, RESET_TEXT),
    ] {
        restart(volumes, launcher, reactor, driver, file, text).await?;
        for label in LABELS {
            use_volume(volumes, reactor, label).await?;
        }
    }
    eject_and_mount(volumes, directory, launcher, reactor).await?;

    mikros_rt::log!(Info, "{}", READY);
    let limit = now() + LIMIT;
    while listed(volumes).await? {
        if now() >= limit {
            return Err("waiting for the volumes to go");
        }
        let _ = reactor.sleep_until(now() + 100 * MS).await;
    }
    mikros_rt::log!(Info, "{}", GONE);
    Ok(())
}

/// Waits for the volume `label` in `volumes`, reads `HELLO.TXT` on it,
/// and writes `WRITTEN.TXT` and reads it back.
async fn use_volume(
    volumes: &NodeAsyncClient,
    reactor: &Reactor,
    label: &str,
) -> Result<(), &'static str> {
    let hello = format!("{label}/{HELLO}");
    let written_path = format!("{label}/{WRITTEN}");
    let limit = now() + LIMIT;

    let file = loop {
        if let Ok(file) = open(volumes, reactor, &hello, OpenFlags(0), Rights::READ).await {
            break file;
        }
        if now() >= limit {
            return Err("waiting for a volume");
        }
        let _ = reactor.sleep_until(now() + 100 * MS).await;
    };
    let read = file.read(0, 4096).await;

    if !matches!(&read, Ok(Ok(r)) if r.data == HELLO_TEXT) {
        return Err("reading HELLO.TXT");
    }
    by_id(volumes, reactor, label).await?;
    let flags = OpenFlags(OpenFlags::CREATE.0 | OpenFlags::TRUNCATE.0);
    let written = open(volumes, reactor, &written_path, flags, RW).await?;
    let wrote = written.write(0, WRITTEN_TEXT.to_vec()).await;
    if !matches!(wrote, Ok(Ok(w)) if w.written as usize == WRITTEN_TEXT.len()) {
        return Err("writing WRITTEN.TXT");
    }

    if !matches!(written.sync().await, Ok(Ok(_))) {
        return Err("syncing WRITTEN.TXT");
    }
    let again = open(volumes, reactor, &written_path, OpenFlags(0), Rights::READ).await?;
    let read = again.read(0, 4096).await;
    if !matches!(&read, Ok(Ok(r)) if r.data == WRITTEN_TEXT) {
        return Err("reading WRITTEN.TXT back");
    }
    mikros_rt::log!(Info, "volumes-probe: read and wrote /volumes/{}", label);
    Ok(())
}

/// The drivers that run, as their app IDs and process IDs.
async fn drivers(launcher: &LauncherAsyncClient) -> Result<Vec<(String, u32)>, &'static str> {
    let listed = launcher.list().await.map_err(|_| "listing the processes")?;
    let mut drivers = Vec::new();

    for pid in listed.pids {
        if let Ok(Ok(info)) = launcher.get_info(pid).await
            && info.info.app_id.starts_with(DRIVER_PREFIX)
        {
            drivers.push((info.info.app_id, pid));
        }
    }
    Ok(drivers)
}

/// Kills every process of the driver `driver`, and writes and syncs
/// `text` to `file` on the first volume, which reaches the disk only once
/// the drivers run again: the xHCI driver, which gives the USB mass
/// storage driver a new channel, or the USB mass storage drivers, whose
/// devices the xHCI driver resets before the device manager starts them
/// again. Once as many processes of `driver` run again, every other
/// driver must still run as the process it was.
async fn restart(
    volumes: &NodeAsyncClient,
    launcher: &LauncherAsyncClient,
    reactor: &Reactor,
    driver: &str,
    file: &str,
    text: &[u8],
) -> Result<(), &'static str> {
    let before = drivers(launcher).await?;

    let killed: Vec<u32> = before
        .iter()
        .filter(|(app, _)| app == driver)
        .map(|&(_, pid)| pid)
        .collect();
    if killed.is_empty() {
        return Err("finding the driver to kill");
    }

    for &pid in &killed {
        if !matches!(launcher.kill(pid, KILL).await, Ok(Ok(_))) {
            return Err("killing a driver");
        }
        mikros_rt::log!(Info, "volumes-probe: killed {}, pid {}", driver, pid);
    }
    let path = format!("{}/{file}", LABELS[0]);
    let flags = OpenFlags(OpenFlags::CREATE.0 | OpenFlags::TRUNCATE.0);

    let written = open(volumes, reactor, &path, flags, RW).await?;
    let wrote = written.write(0, text.to_vec()).await;
    if !matches!(wrote, Ok(Ok(w)) if w.written as usize == text.len()) {
        return Err("writing across the restart");
    }
    if !matches!(written.sync().await, Ok(Ok(_))) {
        return Err("syncing across the restart");
    }
    let limit = now() + RESTART_LIMIT;

    loop {
        let running = drivers(launcher).await?;
        let again = running
            .iter()
            .filter(|(app, pid)| app == driver && !killed.contains(pid))
            .count();

        if again >= killed.len() {
            break;
        }
        if now() >= limit {
            return Err("waiting for the driver to run again");
        }
        let _ = reactor.sleep_until(now() + 100 * MS).await;
    }

    let _ = reactor.sleep_until(now() + SETTLE).await;
    let after = drivers(launcher).await?;
    for (app, pid) in before.iter().filter(|(app, _)| app != driver) {
        if !after.iter().any(|(a, p)| a == app && p == pid) {
            mikros_rt::log!(Error, "volumes-probe: {}, pid {}, no longer runs", app, pid);
            return Err("keeping the other drivers across the restart");
        }
    }
    Ok(())
}

/// Checks that the volume `label` names its ID: that the ID opens to the
/// same volume, that `/volumes` lists the volume once by its name and not
/// by its ID, and that a FAT on a whole disk has the CRC-32 of the disk's
/// serial after its own identifier.
async fn by_id(
    volumes: &NodeAsyncClient,
    reactor: &Reactor,
    label: &str,
) -> Result<(), &'static str> {
    let root = open(volumes, reactor, label, OpenFlags(0), Rights::READ).await?;

    let id = match root.query_filesystem().await {
        Ok(Ok(queried)) => queried.info.id,
        _ => return Err("querying a volume's file system"),
    };
    if id.is_empty() || id.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err("finding a volume's ID");
    }

    if label == "WHOLEFAT" && id.split('-').count() != 3 {
        return Err("finding the disk's serial in a whole disk's ID");
    }
    let hello = format!("{id}/{HELLO}");
    let file = open(volumes, reactor, &hello, OpenFlags(0), Rights::READ).await?;
    if !matches!(file.read(0, 4096).await, Ok(Ok(r)) if r.data == HELLO_TEXT) {
        return Err("reading HELLO.TXT through the volume's ID");
    }

    let names = names(volumes).await?;
    let once = names.iter().filter(|n| n.as_str() == label).count() == 1;
    if !once || names.contains(&id) {
        return Err("listing a volume once, by its name");
    }
    Ok(())
}

/// The names that `/volumes` lists.
async fn names(volumes: &NodeAsyncClient) -> Result<Vec<String>, &'static str> {
    let mut names = Vec::new();
    let mut cookie = 0;

    loop {
        let listed = match volumes.read_directory(cookie, false).await {
            Ok(Ok(listed)) => listed,
            _ => return Err("listing /volumes"),
        };
        if listed.entries.is_empty() {
            return Ok(names);
        }
        names.extend(listed.entries.into_iter().map(|e| e.name));
        cookie = listed.next;
    }
}

/// Ejects and mounts the whole-disk volume `EJECTED`: checks that
/// `realpath` names it by its ID, lists it as a mounted removable volume,
/// ejects it with the volumes utility by its name, and sees it leave
/// `/volumes` and be listed as ejected; checks that ejecting it again,
/// and ejecting and mounting an unknown ID, fail; mounts it with the
/// utility by its ID, and sees it come back and be used again.
async fn eject_and_mount(
    volumes: &NodeAsyncClient,
    directory: &DirectoryAsyncClient,
    launcher: &LauncherAsyncClient,
    reactor: &Reactor,
) -> Result<(), &'static str> {
    let device = connect_volumes(directory, reactor).await?;

    let root = open(volumes, reactor, EJECTED, OpenFlags(0), Rights::READ).await?;

    let id = match root.query_filesystem().await {
        Ok(Ok(queried)) => queried.info.id,
        _ => return Err("querying the ejected volume's file system"),
    };
    drop(root);
    let by_name = format!("{VOLUMES}/{EJECTED}/{HELLO}");
    let by_id = format!("{VOLUMES}/{id}/{HELLO}");

    if run(launcher, &[VOLUME_PATH, &by_name, &by_id]).await != Some(0) {
        return Err("naming the volume by its ID in realpath");
    }
    let listed = listed_volume(&device, &id).await?;
    if !matches!(listed, Some((true, false, true))) {
        return Err("listing the volume as mounted and removable");
    }
    if run(launcher, &[UTILITY, "eject", EJECTED]).await != Some(0) {
        return Err("ejecting the volume with the utility");
    }

    let names = names(volumes).await?;
    if names.iter().any(|n| n == EJECTED) {
        return Err("removing the ejected volume from /volumes");
    }
    if listed_volume(&device, &id).await? != Some((false, false, true)) {
        return Err("listing the volume as ejected");
    }

    if !matches!(device.eject(id.clone()).await, Ok(Err(Status::BadState))) {
        return Err("refusing to eject the volume again");
    }
    let unknown = String::from("0000-unknown");
    let ejected = device.eject(unknown.clone()).await;
    let mounted = device.mount(unknown).await;

    if !matches!(ejected, Ok(Err(Status::NotFound)))
        || !matches!(mounted, Ok(Err(Status::NotFound)))
    {
        return Err("refusing an unknown volume");
    }
    if run(launcher, &[UTILITY, "mount", &id]).await != Some(0) {
        return Err("mounting the volume with the utility");
    }
    use_volume(volumes, reactor, EJECTED).await?;

    if !matches!(device.mount(id.clone()).await, Ok(Err(Status::BadState))) {
        return Err("refusing to mount the volume again");
    }
    if run(launcher, &[UTILITY]).await != Some(0) {
        return Err("listing the volumes with the utility");
    }
    mikros_rt::log!(Info, "volumes-probe: ejected and mounted {}", EJECTED);
    Ok(())
}

/// The device manager's `device.volumes`.
async fn connect_volumes(
    directory: &DirectoryAsyncClient,
    reactor: &Reactor,
) -> Result<VolumesAsyncClient, &'static str> {
    let (client, server) = endpoints::<Volumes>().map_err(|_| "making a channel")?;

    let connected = directory
        .connect(DEVICE_VOLUMES.into(), None, server.into_handle())
        .await;
    if !matches!(connected, Ok(Ok(_))) {
        return Err("connecting to device.volumes");
    }
    Ok(VolumesAsyncClient::new(client, reactor.clone()))
}

/// Whether `List` gives the volume `id` as mounted, hidden and removable.
async fn listed_volume(
    device: &VolumesAsyncClient,
    id: &str,
) -> Result<Option<(bool, bool, bool)>, &'static str> {
    let mut after = String::new();

    loop {
        let volumes = match device.list(after).await {
            Ok(Ok(listed)) => listed.volumes,
            _ => return Err("listing the volumes"),
        };
        let Some(last) = volumes.last().map(|v| v.id.clone()) else {
            return Ok(None);
        };

        if let Some(v) = volumes.iter().find(|v| v.id == id) {
            return Ok(Some((v.mounted, v.hidden, v.removable)));
        }
        after = last;
    }
}

/// Runs the program `all[0]` with the arguments `all`, as this probe, and
/// gives its exit code.
async fn run(launcher: &LauncherAsyncClient, all: &[&str]) -> Option<i64> {
    let request = SpawnRequest {
        path: all[0].into(),
        arguments: arguments(all)?,
        handles: Vec::new(),

        app_id: None,
        user: CALLER_USER,
        login_session: false,
        new_session: false,
        working_directory: None,
        umask: u32::MAX,
    };

    let pid = launcher.spawn(request).await.ok()?.ok()?.pid;
    let waited = launcher.wait(pid as i32, WaitOptions(0), i64::MAX).await;
    let status = waited.ok()?.ok()?.status;
    (status.kind == StatusKind::Exited).then_some(status.exit_code)
}

/// Whether `/volumes` still lists either volume.
async fn listed(volumes: &NodeAsyncClient) -> Result<bool, &'static str> {
    let mut cookie = 0;

    loop {
        let listed = match volumes.read_directory(cookie, false).await {
            Ok(Ok(listed)) => listed,
            _ => return Err("listing /volumes"),
        };
        if listed.entries.is_empty() {
            return Ok(false);
        }

        if listed
            .entries
            .iter()
            .any(|e| LABELS.contains(&e.name.as_str()))
        {
            return Ok(true);
        }
        cookie = listed.next;
    }
}

/// Opens `path` below `dir` with `flags` and `rights`.
async fn open(
    dir: &NodeAsyncClient,
    reactor: &Reactor,
    path: &str,
    flags: OpenFlags,
    rights: Rights,
) -> Result<NodeAsyncClient, &'static str> {
    let (node, server) = endpoints::<Node>().map_err(|_| "making a channel")?;

    match dir.open(path.into(), flags, 0o644, rights, server).await {
        Ok(Ok(_)) => Ok(NodeAsyncClient::new(node, reactor.clone())),
        _ => Err("opening a file on the volume"),
    }
}

fn duplicate(handle: &OwnedHandle) -> Option<OwnedHandle> {
    let mut out = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::handle_duplicate(handle.raw(), SAME_RIGHTS, &mut out) };
    // SAFETY: the kernel just created the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(out) })
}

/// The arguments of a program at `path`: only its path.
fn arguments(all: &[&str]) -> Option<OwnedHandle> {
    let mut bytes = vec![];
    bytes.extend_from_slice(&(all.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for argument in all {
        bytes.extend_from_slice(argument.as_bytes());
        bytes.push(0);
    }
    let mut mem = 0;

    // SAFETY: the out pointer is valid for the call.
    if unsafe { sys::mem_create(4096, 0, &mut mem) } != mikros_rt::OK {
        return None;
    }
    // SAFETY: the kernel just created the handle for us.
    let mem = unsafe { OwnedHandle::from_raw(mem) };
    // SAFETY: the pointer describes `bytes`.
    let written = unsafe { sys::mem_write(mem.raw(), 0, bytes.as_ptr(), bytes.len() as u64) };
    (written == mikros_rt::OK).then_some(mem)
}
