//! `mikros_settings_v1` (MIKSPEC-0076.R34): the settings of the desktop
//! for the Settings app. The compositor tells the app each key's value and
//! where it comes from, and writes the user's files for the app's requests.

use super::{ClientId, Imports, ProtocolError, Request, Resource, Server};
use crate::settings::{self, Error, File, Layers, User};
use crate::wayland::protocols::mikros_settings_v1;
use crate::wayland::wire::{DecodeError, ObjectId};

/// The app ID of the only client that gets the global.
pub const APP: &str = "system.mikros.settings";

/// A value as the app gets it: the key, the value and the source.
type Row = (&'static str, String, u32);

/// What the compositor knows of the settings.
#[derive(Default)]
pub struct State {
    layers: Layers,
    /// The eight accents with their colours as `#rrggbb` in the light and
    /// the dark scheme.
    accents: Vec<[String; 3]>,
    /// The values that the app has been told.
    sent: Vec<Row>,
    /// Whether a request changed a file, so that the compositor reads the
    /// files again at once.
    written: bool,
}

/// How a key's colour is written.
fn hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

impl Server {
    /// Gives the server what the files say. The app is told the values that
    /// differ from those it has.
    pub fn set_settings(&mut self, layers: Layers, accents: &[(String, [u8; 3], [u8; 3])]) {
        self.settings.layers = layers;
        self.settings.accents = accents
            .iter()
            .map(|(name, light, dark)| [name.clone(), hex(*light), hex(*dark)])
            .collect();
        self.publish(None);
    }

    /// Whether the user asked for less motion: `reduce_motion` of
    /// `accessibility.yaml` (MIKSPEC-0102.R6), which makes what is animated
    /// take its end at once.
    pub fn reduce_motion(&self) -> bool {
        settings::find("reduce_motion")
            .is_some_and(|key| self.settings.layers.value(key).0 == "true")
    }

    /// Whether a request of the Settings app wrote a file since the last
    /// call.
    pub fn take_settings_written(&mut self) -> bool {
        std::mem::take(&mut self.settings.written)
    }

    fn settings_objects(&self) -> Vec<(ClientId, ObjectId)> {
        self.clients
            .iter()
            .flat_map(|(&client, c)| {
                c.objects
                    .iter()
                    .filter(|(_, o)| o.resource == Resource::Settings)
                    .map(move |(&id, _)| (client, id))
            })
            .collect()
    }

    /// The rows that differ from the last that the app was told, which
    /// then count as told.
    fn changed_rows(&mut self) -> Vec<Row> {
        let now = self.settings.layers.values();
        let changed = now
            .iter()
            .filter(|row| !self.settings.sent.contains(row))
            .cloned()
            .collect();
        self.settings.sent = now;
        changed
    }

    /// Tells every settings object the values that changed, ending with
    /// `done`, but `origin` an object that answers a request, which gets
    /// `forced` as well and always its `done`.
    fn publish(&mut self, origin: Option<(ClientId, ObjectId, Option<&'static str>)>) {
        let changed = self.changed_rows();
        for (client, object) in self.settings_objects() {
            let forced = origin.filter(|o| (o.0, o.1) == (client, object));
            if changed.is_empty() && forced.is_none() {
                continue;
            }
            let Some(c) = self.clients.get_mut(&client) else {
                continue;
            };
            let forced = forced.and_then(|o| o.2);
            let rows = self.settings.layers.values();
            for (key, value, source) in &rows {
                if forced == Some(key) || changed.iter().any(|row| row.0 == *key) {
                    mikros_settings_v1::send_value(&mut c.out, object, key, value, *source);
                }
            }
            mikros_settings_v1::send_done(&mut c.out, object);
        }
    }

    /// Sends a client that bound the global the colours of the accents and
    /// every value.
    pub(super) fn send_settings(&mut self, client: ClientId, object: ObjectId) {
        let rows = self.settings.layers.values();
        self.settings.sent = rows.clone();
        let Some(c) = self.clients.get_mut(&client) else {
            return;
        };
        for [name, light, dark] in &self.settings.accents {
            mikros_settings_v1::send_accent_colour(&mut c.out, object, name, light, dark);
        }
        for (key, value, source) in &rows {
            mikros_settings_v1::send_value(&mut c.out, object, key, value, *source);
        }
        mikros_settings_v1::send_done(&mut c.out, object);
    }

    pub(super) fn settings_request(
        &mut self,
        imports: &mut dyn Imports,
        request: Request,
        args: Vec<crate::wayland::wire::Arg>,
    ) -> Result<(), ProtocolError> {
        let invalid =
            |e: DecodeError| ProtocolError::invalid_method(request.object, format!("{e:?}"));
        let decoded = mikros_settings_v1::Request::decode(request.opcode, args).map_err(invalid)?;

        let outcome = match decoded {
            mikros_settings_v1::Request::Destroy => {
                self.client_mut(request).destroy(request.object);
                return Ok(());
            }
            mikros_settings_v1::Request::Set { key, value } => self
                .set_key(imports, &key, Some(&value))
                .map_err(|e| (key, e)),
            mikros_settings_v1::Request::Reset { key } => {
                self.set_key(imports, &key, None).map_err(|e| (key, e))
            }
            mikros_settings_v1::Request::Discard { key } => {
                self.discard(imports, &key).map_err(|e| (key, e))
            }
        };

        match outcome {
            Ok(forced) => self.publish(Some((request.client, request.object, forced))),
            Err((key, error)) => {
                let c = self.client_mut(request);
                mikros_settings_v1::send_error(&mut c.out, request.object, &key, error as u32);
                mikros_settings_v1::send_done(&mut c.out, request.object);
            }
        }
        Ok(())
    }

    /// Writes `value` of `key`, or removes the key, in the user's file,
    /// and returns the key that changed.
    fn set_key(
        &mut self,
        imports: &mut dyn Imports,
        key: &str,
        value: Option<&str>,
    ) -> Result<Option<&'static str>, Error> {
        let key = settings::find(key).ok_or(Error::UnknownKey)?;
        let value = value.map(|v| key.normalise(v)).transpose()?;
        if self.settings.layers.invalid(key.file) {
            return Err(Error::InvalidFile);
        }

        let old = imports.read_settings(key.file);
        let text = settings::edit(old.as_deref(), key, value.as_deref());
        if !imports.write_settings(key.file, &text) {
            return Err(Error::WriteFailed);
        }

        let user = settings::parse(key.file, text.as_bytes()).map_or(User::Invalid, User::Present);
        self.settings.layers.set_user(key.file, user);
        self.settings.written = true;
        Ok(Some(key.name))
    }

    /// Removes the user's file of `key` when it is invalid.
    fn discard(
        &mut self,
        imports: &mut dyn Imports,
        key: &str,
    ) -> Result<Option<&'static str>, Error> {
        let file: File = settings::find(key).ok_or(Error::UnknownKey)?.file;
        if self.settings.layers.invalid(file) {
            if !imports.remove_settings(file) {
                return Err(Error::WriteFailed);
            }
            self.settings.layers.set_user(file, User::Absent);
            self.settings.written = true;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestClient;
    use super::*;
    use crate::wayland::protocols::wl_registry;
    use crate::wayland::wire::{Arg, NewId};

    type Event = (u32, u16, Vec<Arg>);

    fn events(server: &mut Server, client: &TestClient) -> Vec<Event> {
        client.events(server, &|id| match id {
            3 => &mikros_settings_v1::EVENTS,
            _ => &wl_registry::EVENTS,
        })
    }

    /// A server with the table of accents, and the Settings app's client
    /// with the settings object 3.
    fn app() -> (Server, TestClient) {
        let mut server = Server::new();
        let accents: Vec<_> = settings::ACCENTS
            .iter()
            .map(|name| (name.to_string(), [0, 102, 255], [10, 132, 255]))
            .collect();
        server.set_settings(Layers::default(), &accents);

        let id = server.connect_client(APP.into());
        let client = TestClient {
            id,
            imports: Default::default(),
        };
        client.send(&mut server, 1, 1, vec![Arg::NewId(NewId(2))]);
        client.bind(&mut server, 2, &mikros_settings_v1::INTERFACE, 3);
        (server, client)
    }

    fn strings(args: &[&str]) -> Vec<Arg> {
        args.iter()
            .map(|a| Arg::String(Some(a.to_string())))
            .collect()
    }

    /// The `value` events as their key, value and source.
    fn values(sent: &[Event]) -> Vec<(String, String, u32)> {
        let text = |a: &Arg| match a {
            Arg::String(Some(s)) => s.clone(),
            other => panic!("{other:?}"),
        };
        sent.iter()
            .filter(|e| e.0 == 3 && e.1 == 0)
            .map(|e| match &e.2[2] {
                Arg::Uint(source) => (text(&e.2[0]), text(&e.2[1]), *source),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// The opcodes of the events of object 3.
    fn opcodes(sent: &[Event]) -> Vec<u16> {
        sent.iter().filter(|e| e.0 == 3).map(|e| e.1).collect()
    }

    fn request(server: &mut Server, client: &TestClient, opcode: u16, args: &[&str]) -> Vec<Event> {
        client.send(server, 3, opcode, strings(args));
        events(server, client)
    }

    fn set(server: &mut Server, client: &TestClient, key: &str, value: &str) -> Vec<Event> {
        request(server, client, 0, &[key, value])
    }

    fn file(client: &TestClient, name: &str) -> Option<String> {
        client.imports.borrow().files.get(name).cloned()
    }

    #[test]
    fn offers_the_global_to_the_settings_app_only() {
        let mut server = Server::new();
        for (app, offered) in [
            (Some(APP), true),
            (Some("org.example.app"), false),
            (None, false),
        ] {
            let id = match app {
                Some(app) => server.connect_client(app.into()),
                None => server.connect(),
            };
            let client = TestClient {
                id,
                imports: Default::default(),
            };
            client.send(&mut server, 1, 1, vec![Arg::NewId(NewId(2))]);
            let listed = events(&mut server, &client).iter().any(
                |e| matches!(&e.2[1], Arg::String(Some(name)) if name == "mikros_settings_v1"),
            );
            assert_eq!(listed, offered, "{app:?}");

            client.bind(&mut server, 2, &mikros_settings_v1::INTERFACE, 3);
            assert_eq!(client.error(&mut server).is_none(), offered, "{app:?}");
        }
    }

    #[test]
    fn sends_the_accents_and_every_value_when_the_app_binds() {
        let (mut server, client) = app();
        let sent = events(&mut server, &client);
        let sent: Vec<_> = sent.iter().filter(|e| e.0 == 3).collect();
        assert_eq!(sent.len(), 8 + 19 + 1);
        assert!(sent[..8].iter().all(|e| e.1 == 1));
        assert_eq!(sent[1].2, strings(&["purple", "#0066ff", "#0a84ff"]));
        assert!(sent[8..27].iter().all(|e| e.1 == 0));
        assert_eq!(sent[27].1, 3);
    }

    #[test]
    fn writes_a_value_and_tells_it_with_the_user_as_source() {
        let (mut server, client) = app();
        client.drain(&mut server);
        client
            .imports
            .borrow_mut()
            .files
            .insert("theme.yaml", "# mine\nfont: serif\n".into());

        let sent = set(&mut server, &client, "scheme", "dark");
        assert_eq!(values(&sent), [("scheme".into(), "dark".into(), 3)]);
        assert_eq!(opcodes(&sent), [0, 3]);
        assert_eq!(
            file(&client, "theme.yaml").unwrap(),
            "# mine\nfont: serif\nscheme: dark\n"
        );
        assert!(server.take_settings_written());
        assert!(!server.take_settings_written());

        // A colour is quoted, and what was set is told even when it is the
        // value that the key had.
        let sent = set(&mut server, &client, "accent", "#FF8800");
        assert_eq!(values(&sent), [("accent".into(), "#ff8800".into(), 3)]);
        assert!(
            file(&client, "theme.yaml")
                .unwrap()
                .ends_with("accent: \"#ff8800\"\n")
        );
        let sent = set(&mut server, &client, "scheme", "dark");
        assert_eq!(values(&sent), [("scheme".into(), "dark".into(), 3)]);
        // Keys of another file go to that file.
        set(&mut server, &client, "taskbar_form", "filled");
        assert_eq!(
            file(&client, "shell.yaml").unwrap(),
            "taskbar_form: filled\n"
        );
        // An integer outside its range counts as the nearest one.
        let sent = set(&mut server, &client, "vibrancy", "150");
        assert_eq!(values(&sent), [("vibrancy".into(), "100".into(), 3)]);
    }

    #[test]
    fn answers_a_request_that_does_not_fit_with_an_error_and_writes_nothing() {
        let (mut server, client) = app();
        client.drain(&mut server);
        for (key, value, code) in [
            ("font", "serif", 1),
            ("tools", "x", 1),
            ("", "x", 1),
            ("scheme", "blue", 2),
            ("scheme", "", 2),
            ("text_scale", "99", 2),
            ("accent_folders", "yes", 2),
            ("accent", "ff8800", 2),
        ] {
            let sent = set(&mut server, &client, key, value);
            assert_eq!(opcodes(&sent), [2, 3], "{key}={value}");
            assert_eq!(sent[0].2, [Arg::String(Some(key.into())), Arg::Uint(code)]);
        }

        assert!(client.imports.borrow().files.is_empty());
        assert!(!server.take_settings_written());
        // Reset and discard of an unknown key are errors as well.
        assert_eq!(
            opcodes(&request(&mut server, &client, 1, &["nope"])),
            [2, 3]
        );
        assert_eq!(
            opcodes(&request(&mut server, &client, 2, &["nope"])),
            [2, 3]
        );
    }

    #[test]
    fn resets_a_key_by_removing_it_from_the_file() {
        let (mut server, client) = app();
        set(&mut server, &client, "scheme", "dark");
        set(&mut server, &client, "noise", "4");
        client.drain(&mut server);

        let sent = request(&mut server, &client, 1, &["scheme"]);
        assert_eq!(values(&sent), [("scheme".into(), "light".into(), 1)]);
        assert_eq!(opcodes(&sent), [0, 3]);
        assert_eq!(file(&client, "theme.yaml").unwrap(), "noise: 4\n");
        // Without the key in the file the value is told still.
        let sent = request(&mut server, &client, 1, &["scheme"]);
        assert_eq!(values(&sent), [("scheme".into(), "light".into(), 1)]);
    }

    #[test]
    fn reports_a_write_that_fails() {
        let (mut server, client) = app();
        client.drain(&mut server);
        client.imports.borrow_mut().failing.push("theme.yaml");

        let sent = set(&mut server, &client, "scheme", "dark");
        assert_eq!(
            sent[0].2,
            [Arg::String(Some("scheme".into())), Arg::Uint(3)]
        );
        assert_eq!(opcodes(&sent), [2, 3]);
        assert!(!server.take_settings_written());
        // Nothing changed: the keys' values are as they were.
        let sent = set(&mut server, &client, "scheme", "light");
        assert_eq!(opcodes(&sent), [2, 3]);
    }

    #[test]
    fn refuses_to_write_an_invalid_file_until_discard_removes_it() {
        let (mut server, client) = app();
        client.drain(&mut server);
        let mut layers = Layers::default();
        layers.set_user(File::Theme, User::Invalid);
        client
            .imports
            .borrow_mut()
            .files
            .insert("theme.yaml", "scheme: [dark\n".into());
        server.set_settings(layers, &[]);
        assert!(events(&mut server, &client).is_empty());

        let sent = set(&mut server, &client, "scheme", "dark");
        assert_eq!(
            sent[0].2,
            [Arg::String(Some("scheme".into())), Arg::Uint(4)]
        );
        let sent = request(&mut server, &client, 1, &["scheme"]);
        assert_eq!(
            sent[0].2,
            [Arg::String(Some("scheme".into())), Arg::Uint(4)]
        );
        assert!(file(&client, "theme.yaml").unwrap().contains("[dark"));
        // A file of another key is not in the way.
        assert_eq!(
            values(&set(&mut server, &client, "taskbar_form", "filled")).len(),
            1
        );

        // A discard of a file that is not invalid leaves it.
        let sent = request(&mut server, &client, 2, &["taskbar_form"]);
        assert_eq!(opcodes(&sent), [3]);
        assert!(file(&client, "shell.yaml").is_some());

        let sent = request(&mut server, &client, 2, &["noise"]);
        assert_eq!(opcodes(&sent), [3]);
        assert!(file(&client, "theme.yaml").is_none());
        assert!(server.take_settings_written());
        let sent = set(&mut server, &client, "scheme", "dark");
        assert_eq!(values(&sent), [("scheme".into(), "dark".into(), 3)]);
    }

    #[test]
    fn tells_the_values_that_the_files_change_and_only_those() {
        let (mut server, client) = app();
        client.drain(&mut server);

        let mut layers = Layers::default();
        layers.set_user(
            File::Accessibility,
            User::Present([("text_scale", "150".to_string())].into()),
        );
        server.set_settings(layers.clone(), &[]);
        let sent = events(&mut server, &client);
        assert_eq!(values(&sent), [("text_scale".into(), "150".into(), 3)]);
        assert_eq!(opcodes(&sent), [0, 3]);

        server.set_settings(layers.clone(), &[]);
        assert!(events(&mut server, &client).is_empty());
        // The source alone is a change, and so is a file that goes away.
        layers.base[File::Accessibility as usize].insert("text_scale", "150".into());
        layers.set_user(File::Accessibility, User::Absent);
        server.set_settings(layers, &[]);
        assert_eq!(
            values(&events(&mut server, &client)),
            [("text_scale".into(), "150".into(), 2)]
        );
    }

    #[test]
    fn answers_destroy_by_removing_the_object() {
        let (mut server, client) = app();
        client.drain(&mut server);
        client.send(&mut server, 3, 3, vec![]);
        assert!(client.error(&mut server).is_none());
        server.set_settings(Layers::default(), &[]);
        client.send(&mut server, 3, 0, strings(&["scheme", "dark"]));
        assert!(client.error(&mut server).is_some());
    }
}
