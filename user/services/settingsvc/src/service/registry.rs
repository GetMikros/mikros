//! Serving `mikros.settings.Registry` on one connection
//! (MIKSPEC-0108.R26, MIKSPEC-0108.R18).

use super::convert::error_out;
use super::memory;
use super::state::Shared;
use mikros_prefs::engine::ALL_USERS;
use mikros_prefs::store::SchemaFile;
use mikros_rt::exec::Reactor;
use mikros_rt::interfaces::__midl::ServerEnd;
use mikros_rt::interfaces::mikros::service::ClientIdentity;
use mikros_rt::interfaces::mikros::settings::{
    File, Registry, RegistryAsyncServer, RegistryRegisterSchemaResponse, RegistryRequest,
    RegistryUnregisterSchemaResponse, RegistryUserRemovedResponse, SettingsError,
};

/// The only callers (MIKSPEC-0108.R26).
const PACKAGES: &str = "system.pkgsvc";
const ACCOUNTS: &str = "system.accountsvc";

/// The files of a registration as the engine takes them.
fn files_in(files: &[File]) -> Result<Vec<SchemaFile>, SettingsError> {
    files
        .iter()
        .map(|f| {
            let data = memory::read(&f.data, f.size).ok_or(SettingsError::InvalidValue)?;
            Ok(SchemaFile {
                name: f.name.clone(),
                data,
            })
        })
        .collect()
}

/// Serves the connection on `end` for `identity` until it closes. A client
/// that is not the package service or the accounts service has its
/// connection closed.
pub async fn serve(
    state: Shared,
    end: ServerEnd<Registry>,
    reactor: Reactor,
    identity: ClientIdentity,
) {
    let caller = identity.app_id;
    if caller != PACKAGES && caller != ACCOUNTS {
        return;
    }
    let server = RegistryAsyncServer::new(end, reactor);

    while let Ok(request) = server.next().await {
        let s = server.server();
        let _ = match request {
            RegistryRequest::RegisterSchema(r, reply) => {
                let result = if caller == PACKAGES {
                    files_in(&r.files).and_then(|files| {
                        let done = state
                            .borrow_mut()
                            .engine
                            .register(&r.owner, r.user, files, &r.name, &r.icon);
                        done.map_err(error_out)
                    })
                } else {
                    Err(SettingsError::NotAllowed)
                };
                if result.is_ok() {
                    state.borrow_mut().schema_changed(&r.owner, r.user);
                }
                state.borrow_mut().announce_catalog();
                reply.reply(s, result.map(|()| RegistryRegisterSchemaResponse {}))
            }

            RegistryRequest::UnregisterSchema(r, reply) => {
                let result = if caller == PACKAGES {
                    let mut state = state.borrow_mut();
                    let done = state.engine.unregister(&r.owner, r.user, r.keep_values);
                    // The base copy of a system app applies again at once
                    // (MIKSPEC-0108.R21).
                    if done.is_ok() && r.user == ALL_USERS {
                        super::load_base_copy(&mut state.engine, &r.owner);
                    }
                    done.map_err(error_out)
                } else {
                    Err(SettingsError::NotAllowed)
                };
                if result.is_ok() {
                    state.borrow_mut().schema_changed(&r.owner, r.user);
                }
                state.borrow_mut().announce_catalog();
                reply.reply(s, result.map(|()| RegistryUnregisterSchemaResponse {}))
            }

            RegistryRequest::UserRemoved(r, reply) => {
                let result = if caller == ACCOUNTS {
                    let done = state.borrow_mut().engine.user_removed(r.user);
                    done.map_err(error_out)
                } else {
                    Err(SettingsError::NotAllowed)
                };
                state.borrow_mut().announce_catalog();
                reply.reply(s, result.map(|()| RegistryUserRemovedResponse {}))
            }
        };
    }
}
