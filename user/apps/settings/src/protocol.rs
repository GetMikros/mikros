//! The messages of `mikros_settings_v1` (MIKSPEC-0076.R37), by object and
//! opcode, and what the app makes of the events. The opcodes are checked
//! against the protocol file by a test.

use crate::model::Request;
use mikros_wlwire::{Args, Error, Out};

pub mod settings {
    pub const SET: u16 = 0;
    pub const RESET: u16 = 1;
    pub const DISCARD: u16 = 2;
    pub const DESTROY: u16 = 3;

    pub const VALUE: u16 = 0;
    pub const ACCENT_COLOUR: u16 = 1;
    pub const ERROR: u16 = 2;
    pub const DONE: u16 = 3;
}

/// The name of the interface.
pub const INTERFACE: &str = "mikros_settings_v1";

/// The request `request` to the settings object `object`.
pub fn send(out: &mut Out, object: u32, request: &Request) {
    match request {
        Request::Set { key, value } => out.message(object, settings::SET, |w| {
            w.string(key).string(value);
        }),
        Request::Reset { key } => out.message(object, settings::RESET, |w| {
            w.string(key);
        }),
        Request::Discard { key } => out.message(object, settings::DISCARD, |w| {
            w.string(key);
        }),
    }
}

/// `destroy` of the settings object.
pub fn destroy(out: &mut Out, object: u32) {
    out.message(object, settings::DESTROY, |_| {});
}

/// An event of the settings object.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Value {
        key: String,
        value: String,
        source: u32,
    },
    AccentColour {
        name: String,
        light: String,
        dark: String,
    },
    Error {
        key: String,
        code: u32,
    },
    Done,
}

/// The event `opcode` of the settings object, or none for an opcode that the
/// app does not know.
pub fn event(opcode: u16, data: &[u8]) -> Result<Option<Event>, Error> {
    let mut a = Args::new(data);
    let text = |a: &mut Args<'_>| a.string().map(str::to_owned);
    Ok(Some(match opcode {
        settings::VALUE => Event::Value {
            key: text(&mut a)?,
            value: text(&mut a)?,
            source: a.uint()?,
        },
        settings::ACCENT_COLOUR => Event::AccentColour {
            name: text(&mut a)?,
            light: text(&mut a)?,
            dark: text(&mut a)?,
        },
        settings::ERROR => Event::Error {
            key: text(&mut a)?,
            code: a.uint()?,
        },
        settings::DONE => Event::Done,
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mikros_wlwire::parse;

    /// The number of the request or the event `name` of `interface` in the
    /// protocol file `xml`.
    fn opcode(xml: &str, kind: &str, name: &str) -> usize {
        let start = xml
            .find(&format!("<interface name=\"{INTERFACE}\""))
            .unwrap();
        let end = start + xml[start..].find("</interface>").unwrap();
        xml[start..end]
            .split(&format!("<{kind} name=\""))
            .skip(1)
            .position(|part| part.starts_with(&format!("{name}\"")))
            .unwrap_or_else(|| panic!("no {kind} {name}"))
    }

    #[test]
    fn the_opcodes_are_those_of_the_protocol_file() {
        let xml = include_str!("../../../bin/compositor/protocols/mikros-settings-v1.xml");
        for (kind, name, number) in [
            ("request", "set", settings::SET),
            ("request", "reset", settings::RESET),
            ("request", "discard", settings::DISCARD),
            ("request", "destroy", settings::DESTROY),
            ("event", "value", settings::VALUE),
            ("event", "accent_colour", settings::ACCENT_COLOUR),
            ("event", "error", settings::ERROR),
            ("event", "done", settings::DONE),
        ] {
            assert_eq!(opcode(xml, kind, name), usize::from(number), "{name}");
        }
    }

    #[test]
    fn makes_each_request_with_its_strings() {
        let mut out = Out::default();
        send(
            &mut out,
            3,
            &Request::Set {
                key: "scheme".into(),
                value: "dark".into(),
            },
        );

        send(
            &mut out,
            3,
            &Request::Reset {
                key: "noise".into(),
            },
        );
        send(
            &mut out,
            3,
            &Request::Discard {
                key: "scheme".into(),
            },
        );
        destroy(&mut out, 3);

        let messages = parse(&out.bytes).unwrap();
        let opcodes: Vec<_> = messages.iter().map(|m| (m.object, m.opcode)).collect();
        assert_eq!(opcodes, [(3, 0), (3, 1), (3, 2), (3, 3)]);

        let mut a = Args::new(messages[0].args);
        assert_eq!(
            (a.string().unwrap(), a.string().unwrap()),
            ("scheme", "dark")
        );
        assert_eq!(Args::new(messages[1].args).string(), Ok("noise"));
    }

    #[test]
    fn reads_the_events() {
        let mut out = Out::default();
        out.message(3, settings::VALUE, |w| {
            w.string("accent").string("purple").uint(3);
        });
        out.message(3, settings::ACCENT_COLOUR, |w| {
            w.string("blue").string("#0066ff").string("#2279fb");
        });
        out.message(3, settings::ERROR, |w| {
            w.string("scheme").uint(4);
        });
        out.message(3, settings::DONE, |_| {});
        out.message(3, 40, |_| {});

        let read: Vec<_> = parse(&out.bytes)
            .unwrap()
            .iter()
            .map(|m| event(m.opcode, m.args).unwrap())
            .collect();
        assert_eq!(
            read[0],
            Some(Event::Value {
                key: "accent".into(),
                value: "purple".into(),
                source: 3
            })
        );

        assert_eq!(
            read[1],
            Some(Event::AccentColour {
                name: "blue".into(),
                light: "#0066ff".into(),
                dark: "#2279fb".into()
            })
        );
        assert_eq!(
            read[2],
            Some(Event::Error {
                key: "scheme".into(),
                code: 4
            })
        );
        assert_eq!(read[3], Some(Event::Done));
        assert_eq!(read[4], None);
        // An event that is cut short is an error, not a guess.
        assert!(event(settings::VALUE, &[0; 3]).is_err());
    }
}
