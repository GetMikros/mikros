//! Serving `mikros.settings.Preferences` on one connection
//! (MIKSPEC-0108.R2, MIKSPEC-0108.R7, MIKSPEC-0108.R8, MIKSPEC-0108.R9).

use super::convert::{changes_in, entries_out, entry_out, error_out};
use super::memory;
use super::state::{Peer, Shared};
use mikros_prefs::engine::{Client, Notice};
use mikros_rt::exec::Reactor;
use mikros_rt::interfaces::__midl::ServerEnd;
use mikros_rt::interfaces::mikros::service::ClientIdentity;
use mikros_rt::interfaces::mikros::settings::{
    Preferences, PreferencesAsyncServer, PreferencesGetAllResponse, PreferencesGetResponse,
    PreferencesGetSchemaResponse, PreferencesRequest, PreferencesResetResponse,
    PreferencesSetResponse, PreferencesUnwatchResponse, PreferencesWatchResponse, SettingsError,
};
use std::rc::Rc;

/// The app IDs that many programs share, which have no preferences
/// (MIKSPEC-0108.R2).
fn shared_id(app: &str) -> bool {
    app.is_empty() || app == "system.cli"
}

/// Serves the connection on `end` for `identity` until it closes.
pub async fn serve(
    state: Shared,
    end: ServerEnd<Preferences>,
    reactor: Reactor,
    identity: ClientIdentity,
) {
    let server = Rc::new(PreferencesAsyncServer::new(end, reactor));
    let refused = shared_id(&identity.app_id);
    let client = Client {
        user: identity.user,
        app: identity.app_id,
    };
    let peer = Peer::Preferences(Rc::downgrade(&server));
    let id = state.borrow_mut().add(peer, client.clone());

    while let Ok(request) = server.next().await {
        let s = server.server();
        let _ = match request {
            PreferencesRequest::Get(r, reply) => {
                let result = if refused {
                    Err(SettingsError::NotAllowed)
                } else {
                    let entry = state.borrow_mut().engine.get(&client, &r.key);
                    entry
                        .map(|e| PreferencesGetResponse {
                            entry: entry_out(&e),
                        })
                        .map_err(error_out)
                };
                reply.reply(s, result)
            }

            PreferencesRequest::GetAll(r, reply) => {
                let result = if refused {
                    Err(SettingsError::NotAllowed)
                } else {
                    let all = state
                        .borrow_mut()
                        .engine
                        .get_all(&client, &r.prefix, &r.after);
                    all.map(|(entries, last)| PreferencesGetAllResponse {
                        entries: entries_out(&entries),
                        last,
                    })
                    .map_err(error_out)
                };
                reply.reply(s, result)
            }

            PreferencesRequest::Set(r, reply) => {
                let result = if refused {
                    Err(SettingsError::NotAllowed)
                } else {
                    set(&state, id, &client, &r.changes, r.transient)
                };
                reply.reply(s, result.map(|()| PreferencesSetResponse {}))
            }

            PreferencesRequest::Reset(r, reply) => {
                let result = if refused {
                    Err(SettingsError::NotAllowed)
                } else {
                    let mut state = state.borrow_mut();
                    let notices = state.engine.reset(&client, &r.keys).map_err(error_out);
                    notices.map(|n| state.deliver(&n, Some(id)))
                };
                reply.reply(s, result.map(|()| PreferencesResetResponse {}))
            }

            PreferencesRequest::Watch(r, reply) => {
                let opened = if refused {
                    Err(SettingsError::NotAllowed)
                } else {
                    let opened = state.borrow_mut().watches.open(id, &client, &r.prefix);
                    opened.map_err(error_out)
                };
                let watch = opened.as_ref().ok().copied();
                let sent = reply.reply(s, opened.map(|watch| PreferencesWatchResponse { watch }));

                // The first event follows the reply, with every entry.
                if let (Some(watch), Ok(())) = (watch, sent) {
                    state.borrow_mut().send_initial(id, watch);
                }
                sent
            }

            PreferencesRequest::Unwatch(r, reply) => {
                state.borrow_mut().watches.close(id, r.watch);
                reply.reply(s, PreferencesUnwatchResponse {})
            }

            PreferencesRequest::GetSchema(_, reply) => {
                let result = if refused {
                    Err(SettingsError::NotAllowed)
                } else {
                    schema(&state, &client)
                };
                reply.reply(s, result)
            }
        };
    }

    state.borrow_mut().close(id);
}

/// The text of the schema of `client`'s app in a memory object.
fn schema(state: &Shared, client: &Client) -> Result<PreferencesGetSchemaResponse, SettingsError> {
    let text = state
        .borrow()
        .engine
        .schema_text(client.user, &client.app)
        .map(<[u8]>::to_vec);
    let text = text.ok_or(SettingsError::UnknownKey)?;
    let size = text.len() as u64;
    let schema = memory::make(&text).ok_or(SettingsError::NoResources)?;
    Ok(PreferencesGetSchemaResponse { schema, size })
}

/// Changes the values of `client`, which is the durable change or the
/// transient one, and says so to the watchers.
fn set(
    state: &Shared,
    id: u64,
    client: &Client,
    changes: &[mikros_rt::interfaces::mikros::settings::Change],
    transient: bool,
) -> Result<(), SettingsError> {
    let changes = changes_in(changes)?;
    let mut state = state.borrow_mut();

    let notices: Vec<Notice> = if transient {
        let now = mikros_rt::objects::now();
        let allowed = state.connection(id).is_some_and(|c| c.rate.allow(now));
        if !allowed {
            return Err(SettingsError::NoResources);
        }
        state.engine.set_transient(client, id, now, &changes)
    } else {
        state.engine.set(client, &changes)
    }
    .map_err(error_out)?;

    state.deliver(&notices, Some(id));
    Ok(())
}
