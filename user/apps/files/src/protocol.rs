//! The messages of the protocols that the `desktop` part speaks to the
//! compositor, by object and opcode: the core of Wayland (`wl_display`,
//! `wl_registry`, `wl_output`) and the extensions that MIKSPEC-0076 defines
//! (`mikros_buffer_v1`, `mikros_shell_v1`, `mikros_theme_v1`). The opcodes of
//! the extensions are checked against their protocol files by a test.

use mikros_wlwire::{Args, Error, Out};

/// The object that every connection has.
pub const DISPLAY: u32 = 1;

pub mod display {
    pub const GET_REGISTRY: u16 = 1;
    pub const ERROR: u16 = 0;
}

pub mod registry {
    pub const BIND: u16 = 0;
    pub const GLOBAL: u16 = 0;
}

pub mod output {
    pub const MODE: u16 = 1;
    pub const DONE: u16 = 2;
    pub const SCALE: u16 = 3;
}

pub mod buffer_factory {
    pub const CREATE_FROM_MEMORY: u16 = 1;
}

pub mod buffer {
    pub const RELEASE: u16 = 0;
}

pub mod shell {
    pub const SET_WALLPAPER: u16 = 6;
    pub const WALLPAPER: u16 = 2;
}

pub mod theme {
    pub const SCHEME: u16 = 1;
}

/// The format XRGB8888 of the Wayland protocol.
pub const XRGB8888: u32 = 0x3432_5258;

/// `wl_display.get_registry`, which makes the registry `registry`.
pub fn get_registry(out: &mut Out, registry: u32) {
    out.message(DISPLAY, display::GET_REGISTRY, |w| {
        w.uint(registry);
    });
}

/// `wl_registry.bind` of the global `name`, of the interface `interface` at
/// `version`, as the new object `id`.
pub fn bind(out: &mut Out, registry: u32, name: u32, interface: &str, version: u32, id: u32) {
    out.message(registry, registry::BIND, |w| {
        w.uint(name).string(interface).uint(version).uint(id);
    });
}

/// `mikros_buffer_v1.create_from_memory`: the buffer `id` of the pixels in
/// the memory object `memory`, rows of `stride` bytes.
pub fn create_buffer(
    out: &mut Out,
    factory: u32,
    id: u32,
    memory: u32,
    size: (u32, u32),
    stride: u32,
) {
    out.message(factory, buffer_factory::CREATE_FROM_MEMORY, |w| {
        w.uint(id)
            .handle(memory)
            .uint(size.0)
            .uint(size.1)
            .uint(XRGB8888)
            .uint(stride)
            .uint(0);
    });
}

/// `mikros_shell_v1.set_wallpaper` of `output` with the buffer `buffer`.
pub fn set_wallpaper(out: &mut Out, shell: u32, output: u32, buffer: u32) {
    out.message(shell, shell::SET_WALLPAPER, |w| {
        w.uint(output).uint(buffer);
    });
}

/// An event that the part cares about, in the terms of the part.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// A global of the registry.
    Global {
        name: u32,
        interface: String,
        version: u32,
    },
    /// The size of an output's current mode, in pixels.
    Mode {
        output: u32,
        width: u32,
        height: u32,
    },

    /// The integer scale of an output.
    Scale { output: u32, factor: u32 },
    /// An output has told all that it has.
    Done { output: u32 },
    /// The scheme of the theme: 1 light, 2 dark.
    Scheme(u32),
    /// The file name of the wallpaper that the settings name.
    Wallpaper(String),
    /// The buffer has been copied by the compositor.
    Released(u32),
    /// The compositor ended the connection with an error.
    Error {
        object: u32,
        code: u32,
        message: String,
    },
}

/// The meaning of a message of `object`, which the part has bound as
/// `registry`, `theme` and `shell`, and as the outputs `outputs`, and the
/// buffers `buffers`, or none when the part does not look at it.
pub struct Objects<'a> {
    pub registry: u32,
    pub theme: Option<u32>,
    pub shell: Option<u32>,
    pub outputs: &'a [u32],
    pub buffers: &'a [u32],
}

/// The event that a message is, if it is one that the part looks at.
pub fn event(
    objects: &Objects<'_>,
    object: u32,
    opcode: u16,
    args: &[u8],
) -> Result<Option<Event>, Error> {
    let mut a = Args::new(args);

    Ok(Some(match (object, opcode) {
        (DISPLAY, display::ERROR) => {
            let (object, code) = (a.uint()?, a.uint()?);
            Event::Error {
                object,
                code,
                message: a.string()?.to_owned(),
            }
        }
        (o, registry::GLOBAL) if o == objects.registry => Event::Global {
            name: a.uint()?,
            interface: a.string()?.to_owned(),
            version: a.uint()?,
        },

        (o, output::MODE) if objects.outputs.contains(&o) => {
            let _flags = a.uint()?;
            Event::Mode {
                output: o,
                width: a.uint()?,
                height: a.uint()?,
            }
        }
        (o, output::DONE) if objects.outputs.contains(&o) => Event::Done { output: o },
        (o, output::SCALE) if objects.outputs.contains(&o) => Event::Scale {
            output: o,
            factor: a.uint()?,
        },
        (o, theme::SCHEME) if Some(o) == objects.theme => Event::Scheme(a.uint()?),
        (o, shell::WALLPAPER) if Some(o) == objects.shell => {
            Event::Wallpaper(a.string()?.to_owned())
        }
        (o, buffer::RELEASE) if objects.buffers.contains(&o) => Event::Released(o),
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mikros_wlwire::parse;

    /// The number of the request or the event `name` of `interface` in the
    /// protocol file `xml`.
    fn opcode(xml: &str, interface: &str, kind: &str, name: &str) -> usize {
        let start = xml
            .find(&format!("<interface name=\"{interface}\""))
            .unwrap();
        let end = start + xml[start..].find("</interface>").unwrap();
        xml[start..end]
            .split(&format!("<{kind} name=\""))
            .skip(1)
            .position(|part| part.starts_with(&format!("{name}\"")))
            .unwrap_or_else(|| panic!("{interface} has no {kind} {name}"))
    }

    #[test]
    fn the_opcodes_are_those_of_the_protocol_files() {
        let shell = include_str!("../../../bin/compositor/protocols/mikros-shell-v1.xml");
        let buffers = include_str!("../../../bin/compositor/protocols/mikros-buffer-v1.xml");
        let theme = include_str!("../../../bin/compositor/protocols/mikros-theme-v1.xml");

        let set = opcode(shell, "mikros_shell_v1", "request", "set_wallpaper");
        assert_eq!(set, usize::from(shell::SET_WALLPAPER));
        let wallpaper = opcode(shell, "mikros_shell_v1", "event", "wallpaper");
        assert_eq!(wallpaper, usize::from(shell::WALLPAPER));
        let create = opcode(buffers, "mikros_buffer_v1", "request", "create_from_memory");
        assert_eq!(create, usize::from(buffer_factory::CREATE_FROM_MEMORY));
        let scheme = opcode(theme, "mikros_theme_v1", "event", "scheme");
        assert_eq!(scheme, usize::from(theme::SCHEME));
    }

    #[test]
    fn makes_the_requests_of_a_connection() {
        let mut out = Out::default();
        get_registry(&mut out, 2);
        bind(&mut out, 2, 7, "mikros_shell_v1", 1, 5);
        create_buffer(&mut out, 4, 6, 99, (1280, 800), 5120);
        set_wallpaper(&mut out, 5, 3, 6);

        let messages = parse(&out.bytes).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!((messages[0].object, messages[0].opcode), (1, 1));
        let mut bind = Args::new(messages[1].args);
        assert_eq!(bind.uint(), Ok(7));
        assert_eq!(bind.string(), Ok("mikros_shell_v1"));
        assert_eq!((bind.uint(), bind.uint()), (Ok(1), Ok(5)));
        // The memory object travels as a handle, not in the bytes.
        assert_eq!(out.handles, [99]);
        let mut create = Args::new(messages[2].args);
        assert_eq!(create.uint(), Ok(6));
        assert_eq!(create.uint(), Ok(1280));
        assert_eq!((messages[3].object, messages[3].opcode), (5, 6));
    }

    #[test]
    fn reads_the_events_that_the_part_looks_at() {
        let mut out = Out::default();
        out.message(2, 0, |w| {
            w.uint(4).string("wl_output").uint(3);
        });
        out.message(8, 1, |w| {
            w.uint(1).uint(1280).uint(800).uint(60000);
        });
        out.message(8, 3, |w| {
            w.uint(2);
        });
        out.message(5, 2, |w| {
            w.string("default.png");
        });
        out.message(9, 1, |w| {
            w.uint(2);
        });
        out.message(8, 0, |w| {
            w.uint(0);
        });

        let objects = Objects {
            registry: 2,
            theme: Some(9),
            shell: Some(5),
            outputs: &[8],
            buffers: &[],
        };
        let seen: Vec<Event> = parse(&out.bytes)
            .unwrap()
            .iter()
            .filter_map(|m| event(&objects, m.object, m.opcode, m.args).unwrap())
            .collect();

        assert_eq!(
            seen,
            [
                Event::Global {
                    name: 4,
                    interface: "wl_output".into(),
                    version: 3
                },
                Event::Mode {
                    output: 8,
                    width: 1280,
                    height: 800
                },
                Event::Scale {
                    output: 8,
                    factor: 2
                },
                Event::Wallpaper("default.png".into()),
                Event::Scheme(2),
            ]
        );
    }

    #[test]
    fn reads_the_error_of_the_connection() {
        let mut out = Out::default();
        out.message(1, 0, |w| {
            w.uint(5).uint(0).string("not allowed");
        });
        let objects = Objects {
            registry: 2,
            theme: None,
            shell: None,
            outputs: &[],
            buffers: &[],
        };

        let message = &parse(&out.bytes).unwrap()[0];
        let seen = event(&objects, message.object, message.opcode, message.args).unwrap();
        assert_eq!(
            seen,
            Some(Event::Error {
                object: 5,
                code: 0,
                message: "not allowed".into()
            })
        );
    }
}
