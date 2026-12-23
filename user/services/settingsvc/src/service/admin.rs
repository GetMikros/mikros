//! Serving `mikros.settings.Admin` on one connection
//! (MIKSPEC-0108.R12, MIKSPEC-0108.R13, MIKSPEC-0108.R17): the service
//! manager lets only clients that hold `system.settings.manage` connect.

use super::broker::{Answer, Asker, WRITE};
use super::convert::{changes_in, error_out, key_info_out};
use super::memory;
use super::state::{Peer, Shared};
use crate::reason;
use mikros_prefs::engine::Client;
use mikros_rt::exec::Reactor;
use mikros_rt::interfaces::__midl::ServerEnd;
use mikros_rt::interfaces::mikros::service::ClientIdentity;
use mikros_rt::interfaces::mikros::settings::{
    Admin, AdminAsyncServer, AdminGetCatalogResponse, AdminGetL10nResponse, AdminGetManyResponse,
    AdminGetResponse, AdminGetSchemaResponse, AdminListResponse, AdminOwnersResponse, AdminRequest,
    AdminResetDefaultResponse, AdminResetResponse, AdminSetDefaultResponse, AdminSetResponse,
    AdminUnwatchResponse, AdminWatchResponse, SettingsError,
};
use mikros_schema::Value;
use std::rc::Rc;

/// What a connection needs besides the settings.
struct Session {
    state: Shared,
    asker: Rc<Asker>,
    identity: ClientIdentity,
    client: Client,
    id: u64,
}

/// A protected change that the broker's answer decides, with what to
/// log about it.
struct Change<'a> {
    verb: &'a str,
    keys: Vec<String>,
    defaults: bool,
    /// The new value of the first key that needs the permission.
    values: Vec<Option<Value>>,
}

impl Session {
    /// Asks the broker for `admin.settings.write` when a change needs it,
    /// once for the call and before anything is written, with a reason that
    /// names the first key that needs it, and logs the outcome of every
    /// change of a protected key (MIKSPEC-0108.R13, MIKSPEC-0108.R17).
    async fn protect(&self, change: &Change<'_>) -> Result<(), SettingsError> {
        let user = self.client.user;
        let first = {
            let state = self.state.borrow();
            state
                .engine
                .protected_key(user, &change.keys, change.defaults)
                .map(|key| {
                    let hide = state.engine.read_protected(user, &key);
                    (key, hide)
                })
        };
        let Some((key, hide)) = first else {
            return Ok(());
        };

        let at = change.keys.iter().position(|k| *k == key).unwrap_or(0);
        let value = change.values.get(at).and_then(Option::as_ref);
        let why = reason::text(change.verb, &key, value, hide);

        let answer = self.asker.request(&self.identity, WRITE, why).await;
        let applied = match answer {
            Answer::Allowed => "allowed",
            Answer::Denied => "denied",
            Answer::Unreachable => "not asked: the broker cannot be reached",
        };
        // The values of keys are not logged.
        mikros_rt::log!(
            Info,
            "settingsvc: {} of user {}: {} {}: {applied}",
            self.client.app,
            user,
            change.verb,
            change.keys.join(", ")
        );

        match answer {
            Answer::Allowed => Ok(()),
            Answer::Denied => Err(SettingsError::Denied),
            Answer::Unreachable => Err(SettingsError::Unavailable),
        }
    }

    async fn set(
        &self,
        changes: Vec<(String, Value)>,
        defaults: bool,
    ) -> Result<(), SettingsError> {
        let pairs = changes;
        let named: Vec<(String, Option<Value>)> = pairs
            .iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect();
        self.state
            .borrow()
            .engine
            .admin_validate(self.client.user, &named, defaults)
            .map_err(error_out)?;

        let change = Change {
            verb: if defaults {
                "Set the default of"
            } else {
                "Set"
            },
            keys: pairs.iter().map(|(k, _)| k.clone()).collect(),
            defaults,
            values: pairs.iter().map(|(_, v)| Some(v.clone())).collect(),
        };
        self.protect(&change).await?;

        let mut state = self.state.borrow_mut();
        if defaults {
            let keys = state.engine.set_default(&pairs).map_err(error_out)?;
            state.deliver_keys(&keys, Some(self.id));
        } else {
            let notices = state
                .engine
                .admin_set(self.client.user, &pairs)
                .map_err(error_out)?;
            state.deliver(&notices, Some(self.id));
        }
        Ok(())
    }

    async fn reset(&self, keys: Vec<String>, defaults: bool) -> Result<(), SettingsError> {
        let named: Vec<(String, Option<Value>)> = keys.iter().map(|k| (k.clone(), None)).collect();
        self.state
            .borrow()
            .engine
            .admin_validate(self.client.user, &named, defaults)
            .map_err(error_out)?;

        let change = Change {
            verb: if defaults {
                "Reset the default of"
            } else {
                "Reset"
            },
            values: keys.iter().map(|_| None).collect(),
            keys,
            defaults,
        };
        self.protect(&change).await?;

        let mut state = self.state.borrow_mut();
        let keys = change.keys;
        if defaults {
            let changed = state.engine.reset_default(&keys).map_err(error_out)?;
            state.deliver_keys(&changed, Some(self.id));
        } else {
            let notices = state
                .engine
                .admin_reset(self.client.user, &keys)
                .map_err(error_out)?;
            state.deliver(&notices, Some(self.id));
        }
        Ok(())
    }

    fn schema(&self, owner: &str) -> Result<AdminGetSchemaResponse, SettingsError> {
        let text = {
            let state = self.state.borrow();
            state
                .engine
                .schema_text(self.client.user, owner)
                .map(<[u8]>::to_vec)
        };
        let text = text.ok_or(SettingsError::UnknownKey)?;
        let size = text.len() as u64;
        let schema = memory::make(&text).ok_or(SettingsError::NoResources)?;
        Ok(AdminGetSchemaResponse { schema, size })
    }

    /// The version of the catalog, and the catalog unless `known` is that
    /// version, which is not an exception while the file of the version does
    /// not hold the version in use (MIKSPEC-0108.R29).
    fn catalog(&self, known: u64) -> Result<AdminGetCatalogResponse, SettingsError> {
        let mut state = self.state.borrow_mut();
        let (version, bytes) = state.catalog().ok_or(SettingsError::Unavailable)?;
        let in_file = state.engine.catalog_file_current();
        drop(state);

        if version == known && in_file {
            return Ok(AdminGetCatalogResponse {
                version,
                catalog: None,
                size: 0,
            });
        }

        let catalog = memory::make(&bytes).ok_or(SettingsError::NoResources)?;
        Ok(AdminGetCatalogResponse {
            version,
            catalog: Some(catalog),
            size: bytes.len() as u64,
        })
    }

    /// The translation file of the language `tag` with the strings of the
    /// ids of `owner` (MIKSPEC-0108.R12).
    fn l10n(&self, owner: &str, tag: &str) -> Result<AdminGetL10nResponse, SettingsError> {
        let text = self
            .state
            .borrow()
            .engine
            .l10n(self.client.user, owner, tag);
        let text = text.ok_or(SettingsError::UnknownKey)?;
        let size = text.len() as u64;
        let text = memory::make(&text).ok_or(SettingsError::NoResources)?;
        Ok(AdminGetL10nResponse { text, size })
    }
}

/// Serves the connection on `end` for `identity` until it closes.
pub async fn serve(
    state: Shared,
    asker: Rc<Asker>,
    end: ServerEnd<Admin>,
    reactor: Reactor,
    identity: ClientIdentity,
) {
    let server = Rc::new(AdminAsyncServer::new(end, reactor));
    let client = Client {
        user: identity.user,
        app: identity.app_id.clone(),
    };
    let id = state
        .borrow_mut()
        .add(Peer::Admin(Rc::downgrade(&server)), client.clone());
    let me = Session {
        state: state.clone(),
        asker,
        identity,
        client,
        id,
    };

    while let Ok(request) = server.next().await {
        let s = server.server();
        let _ = match request {
            AdminRequest::Get(r, reply) => {
                let info = me
                    .state
                    .borrow_mut()
                    .engine
                    .admin_get(me.client.user, &r.key);
                let result = info.map(|i| AdminGetResponse {
                    info: key_info_out(&i),
                });
                reply.reply(s, result.map_err(error_out))
            }

            AdminRequest::GetMany(r, reply) => {
                let infos = me
                    .state
                    .borrow_mut()
                    .engine
                    .admin_get_many(me.client.user, &r.keys);
                let result = infos.map(|infos| AdminGetManyResponse {
                    keys: infos.iter().map(key_info_out).collect(),
                });
                reply.reply(s, result.map_err(error_out))
            }

            AdminRequest::List(r, reply) => {
                let listed =
                    me.state
                        .borrow_mut()
                        .engine
                        .admin_list(me.client.user, &r.owner, &r.after);
                let result = listed.map(|(keys, last)| AdminListResponse {
                    keys: keys.iter().map(key_info_out).collect(),
                    last,
                });
                reply.reply(s, result.map_err(error_out))
            }

            AdminRequest::Owners(r, reply) => {
                let (owners, last) = me.state.borrow().engine.owners(me.client.user, &r.after);
                reply.reply(s, Ok(AdminOwnersResponse { owners, last }))
            }

            AdminRequest::Set(r, reply) => {
                let result = match changes_in(&r.changes) {
                    Ok(changes) => me.set(changes, false).await,
                    Err(e) => Err(e),
                };
                reply.reply(s, result.map(|()| AdminSetResponse {}))
            }

            AdminRequest::SetDefault(r, reply) => {
                let result = match changes_in(&r.changes) {
                    Ok(changes) => me.set(changes, true).await,
                    Err(e) => Err(e),
                };
                reply.reply(s, result.map(|()| AdminSetDefaultResponse {}))
            }

            AdminRequest::Reset(r, reply) => {
                let result = me.reset(r.keys, false).await;
                reply.reply(s, result.map(|()| AdminResetResponse {}))
            }

            AdminRequest::ResetDefault(r, reply) => {
                let result = me.reset(r.keys, true).await;
                reply.reply(s, result.map(|()| AdminResetDefaultResponse {}))
            }

            AdminRequest::Watch(r, reply) => {
                let opened = state
                    .borrow_mut()
                    .watches
                    .open_admin(id, me.client.user, &r.prefix);
                let watch = opened.as_ref().ok().copied();
                let sent = reply.reply(
                    s,
                    opened
                        .map(|watch| AdminWatchResponse { watch })
                        .map_err(error_out),
                );
                if let (Some(watch), Ok(())) = (watch, sent) {
                    state.borrow_mut().send_initial_admin(id, watch);
                }
                sent
            }

            AdminRequest::Unwatch(r, reply) => {
                state.borrow_mut().watches.close(id, r.watch);
                reply.reply(s, AdminUnwatchResponse {})
            }

            AdminRequest::GetSchema(r, reply) => reply.reply(s, me.schema(&r.owner)),

            AdminRequest::GetL10n(r, reply) => reply.reply(s, me.l10n(&r.owner, &r.tag)),

            AdminRequest::GetCatalog(r, reply) => reply.reply(s, me.catalog(r.version)),
        };
    }

    state.borrow_mut().close(id);
}
