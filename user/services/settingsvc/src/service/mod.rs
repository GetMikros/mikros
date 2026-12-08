//! settingsvc on Mikros: it serves `mikros.settings.Preferences` on each
//! connection that the service manager forwards, on one executor, with
//! the settings kept as generations in its state folder.

mod admin;
mod broker;
mod catalog;
mod convert;
mod memory;
mod preferences;
mod registry;
mod state;
mod stop;

use crate::disk::Disk;
use mikros_prefs::engine::{ALL_USERS, Engine, Persist, WriteError};
use mikros_prefs::store::Store;
use mikros_rt::exec::{Executor, Reactor};
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle, ServerEnd};
use mikros_rt::interfaces::mikros::service::{
    DirectoryAsyncClient, Provider, ProviderAsyncServer, ProviderRequest,
};
use mikros_rt::sys;
use state::{Shared, State};
use std::cell::RefCell;
use std::os::mikros::startup;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

/// The role of the provider among the startup handles.
const PROVIDER: u32 = 4;
const PREFERENCES: &str = "mikros.settings.Preferences";
const REGISTRY: &str = "mikros.settings.Registry";
const ADMIN: &str = "mikros.settings.Admin";
/// Where the system image declares settings (MIKSPEC-0107.R1).
const SHARE_FOLDER: &str = "/system/share/settings";
/// The folders of the base copies of the system apps.
const APPS_FOLDER: &str = "/system/apps";
const STATE_FOLDER: &str = "/system/state/settingsvc";
const SAME_RIGHTS: u32 = 1 << 31;
/// How often the transient values are looked at, and the lost events
/// are sent again, at the most, in nanoseconds.
const TICK: i64 = 1_000_000_000;

/// A store that cannot be written, for when the folder cannot be opened:
/// the service answers reads and fails changes (MIKSPEC-0108.R16).
struct Unavailable;

impl Persist for Unavailable {
    fn write(&mut self, _: &Store) -> Result<(), WriteError> {
        Err(WriteError::Unavailable)
    }

    fn write_version(&mut self, _: u64) -> Result<(), WriteError> {
        Err(WriteError::Unavailable)
    }
}

fn duplicate(handle: sys::Handle) -> Option<OwnedHandle> {
    let mut raw = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { sys::handle_duplicate(handle, SAME_RIGHTS, &mut raw) };
    // SAFETY: the kernel just made the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(raw) })
}

/// The engine, on the generations of the state folder.
fn engine() -> Engine {
    match Disk::open(Path::new(STATE_FOLDER)) {
        Ok(recovered) => {
            for line in &recovered.log {
                mikros_rt::log!(Warning, "settingsvc: {line}");
            }
            let version = recovered.version;
            let mut engine = Engine::new(recovered.store, Box::new(recovered.disk));
            load_schemas(&mut engine, version);
            // A registration whose catalog would not fit its message fails
            // (MIKSPEC-0108.R24).
            engine.set_catalog_limit(Box::new(|c| catalog::encode(c).is_some()));
            engine
        }
        Err(e) => {
            mikros_rt::log!(Error, "settingsvc: the state folder cannot be opened: {e}");
            Engine::new(Store::default(), Box::new(Unavailable))
        }
    }
}

/// Takes the root pages and the translation files of the system image
/// (MIKSPEC-0107.R9, MIKSPEC-0107.R11): `pages.yaml` and the files
/// `l10n/<tag>.yaml` of the folder of the schemas.
fn load_system_translations(engine: &mut Engine) {
    let pages = Path::new(SHARE_FOLDER).join("pages.yaml");
    if let Ok(bytes) = std::fs::read(pages) {
        let found = mikros_schema::check_pages(&bytes);
        for p in &found.problems {
            let level = if p.warning { "warning" } else { "error" };
            let key = p
                .key
                .as_deref()
                .map_or(String::new(), |k| format!(" key {k}"));
            let (code, line) = (p.code.name(), p.line);
            mikros_rt::log!(
                Warning,
                "settingsvc: pages.yaml: {level} {code} at line {line}{key}"
            );
        }

        // A file with an error is ignored as a whole, and no root page is
        // served (MIKSPEC-0107.R20).
        if !found.failed() {
            engine.set_pages(Some(found.pages));
        }
    } else {
        mikros_rt::log!(
            Warning,
            "settingsvc: pages.yaml: error file_missing at line 0"
        );
    }

    for (tag, bytes) in crate::translations::read(Path::new(SHARE_FOLDER)) {
        engine.load_system_l10n(&tag, &bytes);
    }
}

/// Takes the schemas of the system image and the ones that were
/// registered, and makes the version of the catalog greater than the one
/// that its file held, which `previous` is (MIKSPEC-0107.R1,
/// MIKSPEC-0108.R28).
fn load_schemas(engine: &mut Engine, previous: Option<u64>) {
    // The pages come first: the `place` of a first-party file names them.
    load_system_translations(engine);
    if let Ok(entries) = std::fs::read_dir(SHARE_FOLDER) {
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        files.sort();

        for path in files {
            let owner = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".yaml"));
            let (Some(owner), Ok(bytes)) = (owner, std::fs::read(&path)) else {
                continue;
            };
            if owner != "pages" {
                engine.load_system(owner, &bytes);
            }
        }
    }

    engine.load_registered();
    load_base_copies(engine);
    // The clock only stands in when the file was missing or not valid.
    let clock = if previous.is_none() { clock_ms() } else { 0 };
    if let Err(e) = engine.start_catalog(previous, clock) {
        mikros_rt::log!(
            Warning,
            "settingsvc: the version of the catalog was not written: {e:?}"
        );
    }
}

/// The time in milliseconds since 1 January 1970 UTC, which is the version
/// of the catalog when the file of the version is not there to go on from
/// (MIKSPEC-0108.R28). The service starts before the time service is
/// sure to answer, and the standard library panics when the clock cannot be
/// read, so that is caught and the version is 1, which only a system that
/// has sent no version has to go on from.
fn clock_ms() -> u64 {
    use std::panic::catch_unwind;
    use std::time::{SystemTime, UNIX_EPOCH};

    let now = catch_unwind(SystemTime::now)
        .ok()
        .and_then(|now| now.duration_since(UNIX_EPOCH).ok());
    match now {
        Some(since) => u64::try_from(since.as_millis()).unwrap_or(u64::MAX),
        None => {
            mikros_rt::log!(Warning, "settingsvc: the clock cannot be read: version 1");
            1
        }
    }
}

/// Takes the schema of the base copy of each system app that has a
/// `settings.yaml` (MIKSPEC-0108.R21).
fn load_base_copies(engine: &mut Engine) {
    let Ok(entries) = std::fs::read_dir(APPS_FOLDER) else {
        return;
    };
    let mut apps: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    apps.sort();
    for app in apps {
        load_base_copy(engine, &app);
    }
}

/// Takes the schema file of the base copy of `app`, if it has one and no
/// schema for every user is installed. Whether it was taken.
pub fn load_base_copy(engine: &mut Engine, app: &str) -> bool {
    let plain = !app.is_empty() && !app.contains('/') && app != "." && app != "..";
    if !plain {
        return false;
    }

    // An app that the system image declares a schema for, which is
    // first-party, keeps it, also when that file is not valid
    // (MIKSPEC-0108.R21).
    if Path::new(SHARE_FOLDER).join(format!("{app}.yaml")).exists() {
        return false;
    }
    let folder = Path::new(APPS_FOLDER).join(app);
    match std::fs::read(folder.join("settings.yaml")) {
        Ok(bytes) => {
            let taken = engine.load_base(app, &bytes, &crate::translations::read(&folder));
            if taken {
                // The name and the icon of its page (MIKSPEC-0107.R21).
                let (name, icon) = crate::manifest::read(&folder);
                engine.set_manifest(app, ALL_USERS, &name, &icon);
            }
            taken
        }
        Err(_) => false,
    }
}

/// Gives back the transient values that nobody renews, and sends the
/// events that were lost again.
async fn maintain(state: Shared, reactor: Reactor) {
    loop {
        let now = mikros_rt::objects::now();
        let next = state.borrow().engine.next_expiry().unwrap_or(i64::MAX);
        let wake = next.min(now + TICK).max(now + TICK / 20);
        if reactor.sleep_until(wake).await.is_err() {
            return;
        }

        let mut state = state.borrow_mut();
        let notices = state.engine.expire(mikros_rt::objects::now());
        state.deliver(&notices, None);
        state.resend_lost();
        state.announce_catalog();
        for line in state.engine.take_log() {
            mikros_rt::log!(Warning, "settingsvc: {line}");
        }
    }
}

pub fn main() -> ExitCode {
    // The first thing that the service does, before any other thread could
    // exist: `TERM` stays pending for the stop task instead of ending the
    // process wherever it is (MIKSPEC-0108.R19).
    stop::hold_term();

    let Some(provider) = startup::take_handle(PROVIDER, 0) else {
        return ExitCode::FAILURE;
    };
    // SAFETY: the handle is ours, and is handed over once.
    let provider = unsafe { OwnedHandle::from_raw(provider.into_raw_handle()) };
    let Some(directory) = duplicate(std::os::mikros::directory().as_raw_handle()) else {
        return ExitCode::FAILURE;
    };
    // The messages go to the log service.
    mikros_rt::log::connect(&ClientEnd::new(directory));
    // The permission broker is asked through a directory of its own.
    let Some(broker_directory) = duplicate(std::os::mikros::directory().as_raw_handle()) else {
        return ExitCode::FAILURE;
    };
    std::panic::set_hook(Box::new(|info| {
        mikros_rt::log!(Error, "settingsvc: {info}");
    }));

    let Ok(mut executor) = Executor::new() else {
        return ExitCode::FAILURE;
    };
    let reactor = executor.reactor().clone();
    let spawner = executor.spawner().clone();
    let state: Shared = Rc::new(RefCell::new(State::new(engine())));
    let directory = DirectoryAsyncClient::new(ClientEnd::new(broker_directory), reactor.clone());
    let asker = Rc::new(broker::Asker::new(directory, reactor.clone()));

    spawner.spawn(maintain(state.clone(), reactor.clone()));
    spawner.spawn(stop::wait(reactor.clone()));
    let provider = ProviderAsyncServer::new(ServerEnd::<Provider>::new(provider), reactor.clone());
    executor.block_on(async {
        while let Ok(ProviderRequest::Connect(c)) = provider.next().await {
            // Other protocols and named instances are not ours; dropping the
            // server end closes the connection.
            if c.instance.is_some() {
                continue;
            }

            if c.protocol == PREFERENCES {
                let end = ServerEnd::new(c.server);
                let task = preferences::serve(state.clone(), end, reactor.clone(), c.client);
                spawner.spawn(task);
            } else if c.protocol == REGISTRY {
                let end = ServerEnd::new(c.server);
                let task = registry::serve(state.clone(), end, reactor.clone(), c.client);
                spawner.spawn(task);
            } else if c.protocol == ADMIN {
                let end = ServerEnd::new(c.server);
                let (state, asker) = (state.clone(), asker.clone());
                let task = admin::serve(state, asker, end, reactor.clone(), c.client);
                spawner.spawn(task);
            }
        }
    });
    ExitCode::SUCCESS
}
