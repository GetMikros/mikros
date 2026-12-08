//! Handing the schema of a package to the settings service
//! (MIKSPEC-0101.R91): a package with a file `settings.yaml` in its root is
//! registered when it is installed or updated and unregistered when it is
//! removed. A failure is logged and never fails the install or the removal,
//! so the calls wait at most `WAIT` for a service that does not answer.

use super::Shared;
use crate::records::Owner;
use crate::settings::{self, FILE_MAX, SETTINGS};
use mikros_mika::format::{self, Kind as EntryKind, Package};
use mikros_mika::manifest::Manifest;
use mikros_rt::interfaces::__midl::{OwnedHandle, endpoints};
use mikros_rt::interfaces::mikros::settings::{File, Registry, RegistryClient};
use mikros_rt::{objects, sys};

const REGISTRY: &str = "mikros.settings.Registry";
/// How long a call to the settings service may take, in nanoseconds.
const WAIT: i64 = 10_000_000_000;
/// The rights of a file that is given away: it can be moved to the settings
/// service, read and mapped, and inspected, but not written.
const TRANSFER: u32 = 1 << 1;
const READ: u32 = 1 << 2;
const MAP: u32 = 1 << 5;
const INSPECT: u32 = 1 << 9;

/// What a call to the settings service ends in.
type Outcome = Result<(), String>;

/// Whether the folder `at` of an installed package has a schema, before it
/// is replaced or deleted.
pub fn had_schema(root: &super::files::Root, at: &str) -> bool {
    root.read(&format!("{at}/{SETTINGS}")).is_ok()
}

/// Registers the schema of the package that `manifest` describes, if it has
/// one, and when it has none and the version that it replaces had one,
/// unregisters that, keeping the values (MIKSPEC-0101.R91).
pub fn installed<S: format::Source + ?Sized>(
    shared: &Shared,
    source: &S,
    package: &Package,
    manifest: &Manifest,
    owner: Owner,
    had_before: bool,
) {
    let id = &manifest.id;
    let user = settings::user_of(owner);
    let found = settings::chosen(files_of(package));

    if found.paths.is_empty() {
        if had_before {
            report("unregistering", id, unregister(shared, id, user, true));
        }
        return;
    }
    for path in &found.left_out {
        eprintln!("pkgsvc: {id}: the file {path} is not handed to the settings service");
    }

    // The files in the order of their names. A translation that cannot be
    // read does not count, and the ones after the 63rd that count are left
    // out. Without its schema nothing is registered, and what was stays.
    let mut files = Vec::new();
    for path in &found.paths {
        let is_schema = path == SETTINGS;
        if !is_schema && !settings::has_room(files.len()) {
            eprintln!("pkgsvc: {id}: the file {path} is not handed to the settings service");
            continue;
        }
        match read(source, package, path, id) {
            Some(file) => files.push(file),
            None if is_schema => return,
            None => {}
        }
    }

    let name = settings::name_of(manifest.name.as_deref());
    let icon = settings::icon_of(manifest.icon.as_deref());
    let done = register(shared, id, user, files, &name, &icon);
    report("registering", id, done);
}

/// Unregisters the schema of the package `id` that is removed, when it had
/// one, keeping the values when `keep_data` (MIKSPEC-0101.R91).
pub fn removed(shared: &Shared, id: &str, owner: Owner, keep_data: bool) {
    let done = unregister(shared, id, settings::user_of(owner), keep_data);
    report("unregistering", id, done);
}

fn report(what: &str, id: &str, done: Outcome) {
    if let Err(why) = done {
        eprintln!("pkgsvc: {what} the settings of {id} failed: {why}");
    }
}

/// The paths of the files of `package`.
fn files_of(package: &Package) -> impl Iterator<Item = &str> {
    let files = package.entries.iter().filter(|e| e.kind == EntryKind::File);
    files.map(|e| e.path.as_str())
}

/// The contents of the file `path` of the package, none when it is too big
/// or cannot be read.
fn read<S: format::Source + ?Sized>(
    source: &S,
    package: &Package,
    path: &str,
    id: &str,
) -> Option<(String, Vec<u8>)> {
    let entry = package.find(path)?;
    if entry.size > FILE_MAX {
        eprintln!("pkgsvc: {id}: the file {path} is too big for the settings service");
        return None;
    }
    match package.read(source, entry) {
        Ok(bytes) => Some((path.to_owned(), bytes)),
        Err(_) => {
            eprintln!("pkgsvc: {id}: the file {path} cannot be read");
            None
        }
    }
}

fn deadline() -> i64 {
    objects::now() + WAIT
}

fn connect(shared: &Shared) -> Result<RegistryClient, String> {
    let (client, server) = endpoints::<Registry>().map_err(|_| "no channel".to_owned())?;
    let directory = shared
        .directory
        .lock()
        .map_err(|_| "the directory is not available".to_owned())?;

    match directory.connect(REGISTRY.into(), None, server.into_handle(), deadline()) {
        Ok(Ok(_)) => Ok(RegistryClient::new(client)),
        Ok(Err(status)) => Err(format!("connecting: {status:?}")),
        Err(e) => Err(format!("connecting: {e:?}")),
    }
}

fn register(
    shared: &Shared,
    id: &str,
    user: u32,
    files: Vec<(String, Vec<u8>)>,
    name: &str,
    icon: &str,
) -> Outcome {
    let mut given = Vec::new();
    for (name, bytes) in files {
        let size = bytes.len() as u64;
        let data = memory_of(&bytes).ok_or_else(|| format!("no memory for {name}"))?;
        given.push(File { name, data, size });
    }

    let registry = connect(shared)?;
    let called =
        registry.register_schema(id.into(), user, given, name.into(), icon.into(), deadline());
    match called {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(format!("refused: {e:?}")),
        Err(e) => Err(format!("calling: {e:?}")),
    }
}

fn unregister(shared: &Shared, id: &str, user: u32, keep_values: bool) -> Outcome {
    let registry = connect(shared)?;
    match registry.unregister_schema(id.into(), user, keep_values, deadline()) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(format!("refused: {e:?}")),
        Err(e) => Err(format!("calling: {e:?}")),
    }
}

/// A memory object that holds `bytes`, which its holder can read and map.
fn memory_of(bytes: &[u8]) -> Option<OwnedHandle> {
    let size = (bytes.len() as u64).next_multiple_of(4096).max(4096);
    let memory = objects::memory(size, 0).ok()?;
    objects::write_memory(memory.raw(), 0, bytes).ok()?;

    let mut given = 0;
    // SAFETY: the out pointer is valid for the call.
    let status =
        unsafe { sys::handle_duplicate(memory.raw(), TRANSFER | READ | MAP | INSPECT, &mut given) };
    // SAFETY: the kernel just created the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(given) })
}
