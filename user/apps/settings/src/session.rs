//! The app's connection to the compositor: it asks for the registry, binds
//! `mikros_settings_v1` as soon as the registry lists it, and gives the events
//! of the object to `Settings`. It reads and writes no channel itself: it
//! takes the messages that came and returns the bytes to send.

use crate::model::{Request, Settings};
use crate::protocol::{self, Event, INTERFACE};
use mikros_wlwire::{Args, DISPLAY, Message, Out, bind, display, get_registry, registry};

/// The objects that the app makes: the registry and the settings object.
const REGISTRY: u32 = 2;
const SETTINGS: u32 = 3;
/// The callback of the `sync` that comes after the registry's globals.
const CALLBACK: u32 = 4;

/// Why the connection is not usable.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The registry listed no `mikros_settings_v1`, which only the app of
    /// the Settings app's identity is offered.
    NoGlobal,
    /// The compositor ended the connection with an error.
    Protocol { code: u32, message: String },
    /// A message that cannot be read.
    Garbled,
}

pub struct Session {
    pub settings: Settings,
    /// Whether the settings object is bound, so that requests may be sent.
    bound: bool,
    /// Why the connection cannot be used, once it cannot.
    pub failure: Option<Failure>,
}

impl Session {
    /// A session, and the bytes that start it.
    pub fn new() -> (Session, Out) {
        let mut out = Out::default();
        get_registry(&mut out, REGISTRY);
        // The callback's `done` comes after the registry has listed every
        // global.
        out.message(DISPLAY, display::SYNC, |w| {
            w.uint(CALLBACK);
        });
        let session = Session {
            settings: Settings::default(),
            bound: false,
            failure: None,
        };
        (session, out)
    }

    /// Whether the settings object is bound.
    pub fn bound(&self) -> bool {
        self.bound
    }

    /// Handles the messages of one read from the channel, and returns the
    /// requests to send.
    pub fn on_messages(&mut self, messages: &[Message<'_>]) -> Out {
        let mut out = Out::default();
        for m in messages {
            self.on_message(m, &mut out);
        }
        out
    }

    fn on_message(&mut self, m: &Message<'_>, out: &mut Out) {
        if m.object == DISPLAY && m.opcode == display::ERROR {
            let mut a = Args::new(m.args);
            let read =
                (|| Ok::<_, mikros_wlwire::Error>((a.uint()?, a.uint()?, a.string()?.to_owned())))(
                );
            self.failure = Some(match read {
                Ok((_, code, message)) => Failure::Protocol { code, message },
                Err(_) => Failure::Garbled,
            });
        } else if m.object == REGISTRY && m.opcode == registry::GLOBAL {
            let mut a = Args::new(m.args);
            let Ok((name, interface, version)) =
                (|| Ok::<_, mikros_wlwire::Error>((a.uint()?, a.string()?.to_owned(), a.uint()?)))(
                )
            else {
                self.failure = Some(Failure::Garbled);
                return;
            };

            if interface == INTERFACE && !self.bound {
                bind(out, REGISTRY, name, INTERFACE, version.min(1), SETTINGS);
                self.bound = true;
            }
        } else if m.object == CALLBACK && m.opcode == 0 {
            self.registry_done();
        } else if m.object == SETTINGS {
            match protocol::event(m.opcode, m.args) {
                Ok(Some(event)) => self.on_event(event),
                Ok(None) => {}
                Err(_) => self.failure = Some(Failure::Garbled),
            }
        }
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Value { key, value, source } => self.settings.on_value(&key, &value, source),
            Event::AccentColour { name, light, dark } => {
                self.settings.on_accent(&name, &light, &dark)
            }
            Event::Error { key, code } => self.settings.on_error(&key, code),
            Event::Done => self.settings.on_done(),
        }
    }

    /// The bytes that send `request`, once the object is bound.
    pub fn send(&mut self, request: &Request) -> Out {
        let mut out = Out::default();
        if self.bound {
            protocol::send(&mut out, SETTINGS, request);
        }
        out
    }

    /// The registry has listed all its globals, and if none was the settings
    /// object, the app cannot change settings.
    fn registry_done(&mut self) {
        if !self.bound && self.failure.is_none() {
            self.failure = Some(Failure::NoGlobal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mikros_wlwire::parse;

    fn global(out: &mut Out, name: u32, interface: &str) {
        out.message(REGISTRY, registry::GLOBAL, |w| {
            w.uint(name).string(interface).uint(1);
        });
    }

    fn feed(session: &mut Session, out: &Out) -> Out {
        session.on_messages(&parse(&out.bytes).unwrap())
    }

    #[test]
    fn asks_for_the_registry_and_binds_the_settings_global_when_it_is_listed() {
        let (mut session, start) = Session::new();
        let first = parse(&start.bytes).unwrap();
        assert_eq!((first[0].object, first[0].opcode), (1, 1));
        // A sync follows, whose callback tells that the globals are listed.
        assert_eq!((first[1].object, first[1].opcode), (1, 0));

        let mut listed = Out::default();
        global(&mut listed, 1, "wl_compositor");
        global(&mut listed, 9, INTERFACE);
        let reply = feed(&mut session, &listed);
        assert!(session.bound());

        let messages = parse(&reply.bytes).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!((messages[0].object, messages[0].opcode), (REGISTRY, 0));
        let mut a = Args::new(messages[0].args);
        assert_eq!(a.uint(), Ok(9));
        assert_eq!(a.string(), Ok(INTERFACE));
        assert_eq!(a.uint(), Ok(1));
        assert_eq!(a.uint(), Ok(SETTINGS));
        // A second listing of it is not bound again.
        assert!(feed(&mut session, &listed).bytes.is_empty());
    }

    #[test]
    fn gives_the_events_to_the_settings_and_sends_requests_once_bound() {
        let (mut session, _) = Session::new();
        let request = Request::Set {
            key: "scheme".into(),
            value: "dark".into(),
        };
        assert!(session.send(&request).bytes.is_empty());

        let mut listed = Out::default();
        global(&mut listed, 9, INTERFACE);
        feed(&mut session, &listed);

        let mut events = Out::default();
        events.message(SETTINGS, protocol::settings::VALUE, |w| {
            w.string("scheme").string("light").uint(2);
        });
        events.message(SETTINGS, protocol::settings::DONE, |_| {});
        feed(&mut session, &events);
        assert_eq!(session.settings.value("scheme"), Some("light"));
        assert_eq!(session.settings.source("scheme"), 2);

        let sent = session.send(&request);
        let messages = parse(&sent.bytes).unwrap();
        assert_eq!((messages[0].object, messages[0].opcode), (SETTINGS, 0));
    }

    #[test]
    fn says_so_when_the_registry_has_no_settings_global() {
        let (mut session, _) = Session::new();
        let mut listed = Out::default();
        global(&mut listed, 1, "wl_compositor");
        listed.message(CALLBACK, 0, |w| {
            w.uint(0);
        });
        feed(&mut session, &listed);
        assert_eq!(session.failure, Some(Failure::NoGlobal));
    }

    #[test]
    fn keeps_the_error_that_the_compositor_ends_the_connection_with() {
        let (mut session, _) = Session::new();
        let mut error = Out::default();
        error.message(DISPLAY, display::ERROR, |w| {
            w.uint(3).uint(1).string("invalid method");
        });
        feed(&mut session, &error);
        assert_eq!(
            session.failure,
            Some(Failure::Protocol {
                code: 1,
                message: "invalid method".into()
            })
        );
    }

    #[test]
    fn a_cut_short_event_is_a_failure() {
        let (mut session, _) = Session::new();
        let mut listed = Out::default();
        global(&mut listed, 9, INTERFACE);
        feed(&mut session, &listed);
        let mut events = Out::default();
        events.message(SETTINGS, protocol::settings::VALUE, |w| {
            w.uint(1);
        });
        feed(&mut session, &events);
        assert_eq!(session.failure, Some(Failure::Garbled));
    }
}
