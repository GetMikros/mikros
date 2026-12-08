//! What an administrator sees and changes (MIKSPEC-0108.R12): any key by its
//! full key, the keys of any owner, and the layers of the system.

use super::*;

/// What `Get` and `List` say of a key.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyInfo {
    pub def: Definition,
    /// The value and its layer, none when the owner keeps the value, or
    /// the schema protects reading it with a permission.
    pub value: Option<(Value, Source)>,
}

/// The owner of the full key `key`.
fn owner_of(key: &str) -> &str {
    key.split('/').next().unwrap_or("")
}

impl Engine {
    /// The setting `key` as it is for `user`.
    fn definition(&self, user: u32, key: &str) -> Option<Definition> {
        self.schema(user, owner_of(key))?.get(key).cloned()
    }

    /// What `key` is for `user`, if it is declared.
    pub fn entry_of(&mut self, user: u32, key: &str) -> Option<(Value, Source)> {
        let declared = self.schema(user, owner_of(key)).cloned();
        self.current(user, &declared, key)
    }

    fn info(&mut self, user: u32, def: Definition) -> KeyInfo {
        let hidden = def.owner_backed || def.read_permission.is_some();
        let value = if hidden {
            None
        } else {
            Some(self.resolve(user, &def))
        };
        KeyInfo { def, value }
    }

    /// `Get` (MIKSPEC-0108.R12): the key `key` with its value for `user`.
    pub fn admin_get(&mut self, user: u32, key: &str) -> Result<KeyInfo, Error> {
        let def = self.definition(user, key).ok_or(Error::UnknownKey)?;
        Ok(self.info(user, def))
    }

    /// `GetMany`: one entry for each key, in the order asked.
    pub fn admin_get_many(&mut self, user: u32, keys: &[String]) -> Result<Vec<KeyInfo>, Error> {
        if keys.len() > MAX_CHANGES {
            return Err(Error::NoResources);
        }
        keys.iter().map(|key| self.admin_get(user, key)).collect()
    }

    /// `List`: the keys of `owner` that sort after `after`, with the hidden
    /// ones, at most 32, and whether none follows.
    pub fn admin_list(
        &mut self,
        user: u32,
        owner: &str,
        after: &str,
    ) -> Result<(Vec<KeyInfo>, bool), Error> {
        let declared = self.schema(user, owner).ok_or(Error::UnknownKey)?;
        let mut defs: Vec<Definition> = declared
            .values()
            .filter(|d| after.is_empty() || d.key.as_str() > after)
            .take(PAGE + 1)
            .cloned()
            .collect();

        let last = defs.len() <= PAGE;
        defs.truncate(PAGE);
        Ok((defs.into_iter().map(|d| self.info(user, d)).collect(), last))
    }

    /// Every key that starts with `prefix`, for `user`, in the order of the
    /// keys, with its value unless it must not be shown, for the first
    /// event of a watch (MIKSPEC-0108.R10).
    pub fn admin_entries(
        &mut self,
        user: u32,
        prefix: &str,
    ) -> Vec<(String, Option<(Value, Source)>)> {
        let owners: Vec<String> = self.schemas.keys().cloned().collect();
        let mut defs: Vec<Definition> = Vec::new();
        for owner in owners {
            if let Some(declared) = self.schema(user, &owner) {
                defs.extend(
                    declared
                        .values()
                        .filter(|d| d.key.starts_with(prefix))
                        .cloned(),
                );
            }
        }
        defs.sort_by(|a, b| a.key.cmp(&b.key));

        defs.into_iter()
            .map(|def| (def.key.clone(), self.info(user, def).value))
            .collect()
    }

    /// The entries of `admin_entries` that are keys of `owner`, for a watch
    /// whose prefix a key of the owner starts with (MIKSPEC-0108.R30).
    pub fn admin_owner_entries(
        &mut self,
        user: u32,
        owner: &str,
        prefix: &str,
    ) -> Vec<(String, Option<(Value, Source)>)> {
        let own = format!("{owner}/");
        let mut entries = self.admin_entries(user, prefix);
        entries.retain(|(key, _)| key.starts_with(&own));
        entries
    }

    /// `Owners`: the owners that have a schema that applies to `user`, the
    /// one registered for the user or the one for every user, that sort
    /// after `after`, at most 32, and whether none follows
    /// (MIKSPEC-0108.R27).
    pub fn owners(&self, user: u32, after: &str) -> (Vec<String>, bool) {
        let applies = |r: &Registered| r.user == user || r.user == ALL_USERS;
        let mut owners: Vec<String> = self
            .schemas
            .iter()
            .filter(|(owner, list)| {
                list.iter().any(applies) && (after.is_empty() || owner.as_str() > after)
            })
            .map(|(owner, _)| owner.clone())
            .take(PAGE + 1)
            .collect();

        let last = owners.len() <= PAGE;
        owners.truncate(PAGE);
        (owners, last)
    }

    /// The declared keys of `changes`, each checked: known, not kept by its
    /// owner, and with a value that is valid (MIKSPEC-0108.R12).
    fn admin_defs(
        &self,
        user: u32,
        changes: &[(String, Option<&Value>)],
    ) -> Result<Vec<Definition>, Error> {
        if changes.len() > MAX_CHANGES {
            return Err(Error::NoResources);
        }

        let mut defs = Vec::new();
        for (key, value) in changes {
            let def = self.definition(user, key).ok_or(Error::UnknownKey)?;
            if def.owner_backed {
                return Err(Error::NotAllowed);
            }
            if value.is_some_and(|v| def.check(v).is_err()) {
                return Err(Error::InvalidValue);
            }
            defs.push(def);
        }
        Ok(defs)
    }

    /// Whether the changes (a value, or none for a reset) of an
    /// administrator are valid, which is checked before anyone is asked,
    /// for a change of the system defaults or of the user's own values.
    pub fn admin_validate(
        &self,
        user: u32,
        changes: &[(String, Option<Value>)],
        defaults: bool,
    ) -> Result<(), Error> {
        let named: Vec<(String, Option<&Value>)> = changes
            .iter()
            .map(|(k, v)| (k.clone(), v.as_ref()))
            .collect();
        match defaults {
            true => self.default_change(&named),
            false => self.admin_defs(user, &named).map(|_| ()),
        }
    }

    /// The first key of `keys` whose change takes `admin.settings.write`:
    /// one of protection admin or of scope system, and every key when the
    /// change is of the system defaults (MIKSPEC-0108.R13).
    pub fn protected_key(&self, user: u32, keys: &[String], defaults: bool) -> Option<String> {
        keys.iter()
            .find(|key| defaults || self.definition(user, key).is_some_and(|d| d.is_admin()))
            .cloned()
    }

    /// Whether reading `key` is protected with a permission, so that its
    /// value must not be shown or logged (MIKSPEC-0107.R5).
    pub fn read_protected(&self, user: u32, key: &str) -> bool {
        self.definition(user, key)
            .is_some_and(|d| d.read_permission.is_some())
    }

    /// What `keys` are for `user` now.
    fn admin_values(
        &mut self,
        user: u32,
        keys: &[String],
    ) -> Vec<(String, Option<(Value, Source)>)> {
        keys.iter()
            .map(|k| (k.clone(), self.entry_of(user, k)))
            .collect()
    }

    /// The notices of the keys whose value or layer is not what it was.
    fn admin_notices(
        &mut self,
        user: u32,
        before: Vec<(String, Option<(Value, Source)>)>,
        defs: &[Definition],
    ) -> Vec<Notice> {
        let mut notices = Vec::new();
        for ((key, was), def) in before.into_iter().zip(defs) {
            let now = self.entry_of(user, &key);
            let Some((value, source)) = now.clone().filter(|_| now != was) else {
                continue;
            };
            // A value of the system is the same for every user.
            let user = (def.scope == Scope::User).then_some(user);
            notices.push(Notice {
                user,
                key,
                value,
                source,
            });
        }
        notices
    }

    /// `Set` of an administrator: the value of the user for a key of scope
    /// user, the system value for one of scope system, all or nothing.
    pub fn admin_set(
        &mut self,
        user: u32,
        changes: &[(String, Value)],
    ) -> Result<Vec<Notice>, Error> {
        let named: Vec<(String, Option<&Value>)> =
            changes.iter().map(|(k, v)| (k.clone(), Some(v))).collect();
        let defs = self.admin_defs(user, &named)?;
        let keys: Vec<String> = changes.iter().map(|(k, _)| k.clone()).collect();
        let before = self.admin_values(user, &keys);

        let mut next = self.store.clone();
        for ((key, value), def) in changes.iter().zip(&defs) {
            match def.scope {
                Scope::User => next
                    .users
                    .entry(user)
                    .or_default()
                    .insert(key.clone(), value.clone()),
                Scope::System => next.system.insert(key.clone(), value.clone()),
            };
        }
        if let Some(values) = next.users.get(&user)
            && defs
                .iter()
                .any(|d| Engine::over_limits(values, owner_of(&d.key)))
        {
            return Err(Error::NoResources);
        }

        self.commit(next)?;
        for key in &keys {
            self.transient.remove(&(user, key.clone()));
        }
        Ok(self.admin_notices(user, before, &defs))
    }

    /// `Reset` of an administrator: removes the value of the user, or the
    /// system value, so that the key falls back, all or nothing.
    pub fn admin_reset(&mut self, user: u32, keys: &[String]) -> Result<Vec<Notice>, Error> {
        let named: Vec<(String, Option<&Value>)> = keys.iter().map(|k| (k.clone(), None)).collect();
        let defs = self.admin_defs(user, &named)?;
        let before = self.admin_values(user, keys);

        let mut next = self.store.clone();
        for (key, def) in keys.iter().zip(&defs) {
            match def.scope {
                Scope::User => next.users.entry(user).or_default().remove(key),
                Scope::System => next.system.remove(key),
            };
        }

        self.commit(next)?;
        for key in keys {
            self.transient.remove(&(user, key.clone()));
        }
        Ok(self.admin_notices(user, before, &defs))
    }

    /// `SetDefault`: the system default of keys of scope user, for every
    /// user, which fails with `INVALID_VALUE` for a key of scope system.
    /// Says which keys changed, for every user that watches them.
    pub fn set_default(&mut self, changes: &[(String, Value)]) -> Result<Vec<String>, Error> {
        let named: Vec<(String, Option<&Value>)> =
            changes.iter().map(|(k, v)| (k.clone(), Some(v))).collect();
        self.default_change(&named)?;

        let mut next = self.store.clone();
        for (key, value) in changes {
            next.defaults.insert(key.clone(), value.clone());
        }
        self.commit(next)?;
        Ok(changes.iter().map(|(k, _)| k.clone()).collect())
    }

    /// `ResetDefault`: removes the system default of keys of scope user.
    pub fn reset_default(&mut self, keys: &[String]) -> Result<Vec<String>, Error> {
        let named: Vec<(String, Option<&Value>)> = keys.iter().map(|k| (k.clone(), None)).collect();
        self.default_change(&named)?;

        let mut next = self.store.clone();
        for key in keys {
            next.defaults.remove(key);
        }
        self.commit(next)?;
        Ok(keys.to_vec())
    }

    /// Checks a change of the system defaults, which is for keys of scope
    /// user. The schema of the owner for every user counts, as the
    /// defaults are for every user.
    fn default_change(&self, changes: &[(String, Option<&Value>)]) -> Result<(), Error> {
        let defs = self.admin_defs(ALL_USERS, changes)?;
        match defs.iter().any(|d| d.scope == Scope::System) {
            true => Err(Error::InvalidValue),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
