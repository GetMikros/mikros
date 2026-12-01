//! What the `desktop` part does (MIKSPEC-0075.R22, MIKSPEC-0075.R44): it binds
//! the globals that it needs, learns the size of each output, the scheme of the
//! theme and the name of the wallpaper, and gives the compositor the wallpaper
//! of each output whenever one of them changes. It reads and writes nothing
//! itself; the program that runs it carries the messages and makes the memory.

use crate::image::{self, Image};
use crate::protocol::{self, Event, Objects};
use mikros_wlwire::Out;

/// The folder of the wallpapers.
pub const FOLDER: &str = "/system/share/desktop/wallpapers";

/// The colour of the surface of the theme in the scheme `light` and `dark`
/// (MIKSPEC-0066.R47).
const LIGHT: [u8; 3] = [255, 255, 255];
const DARK: [u8; 3] = [0, 0, 0];

/// The highest version of `wl_output` that the part knows.
const OUTPUT_VERSION: u32 = 3;

/// An output, as the part knows it.
struct Output {
    object: u32,
    size: Option<(u32, u32)>,
    /// What the last wallpaper that was made for it was made for.
    made_for: Option<((u32, u32), u32, String)>,
}

/// The wallpaper of one output to give the compositor.
#[derive(Debug, PartialEq, Eq)]
pub struct Wallpaper {
    pub output: u32,
    pub size: (u32, u32),
    pub pixels: Vec<u32>,
}

pub struct Desktop {
    registry: u32,
    next: u32,
    factory: Option<u32>,
    shell: Option<u32>,
    theme: Option<u32>,
    outputs: Vec<Output>,
    output_objects: Vec<u32>,
    buffers: Vec<u32>,
    /// 1 for the scheme light and 2 for dark.
    scheme: u32,
    /// The image that was read last, with its name.
    image: Option<(String, Image)>,
    /// What the part has to say, which the program logs.
    pub log: Vec<String>,
}

/// Reads the file `name` of the wallpapers' folder.
pub type Read<'a> = &'a dyn Fn(&str) -> std::io::Result<Vec<u8>>;

impl Desktop {
    /// A part that has asked for the registry, and the request that does.
    pub fn new() -> (Desktop, Out) {
        let mut out = Out::default();
        protocol::get_registry(&mut out, 2);
        let desktop = Desktop {
            registry: 2,
            next: 3,
            factory: None,
            shell: None,
            theme: None,
            outputs: Vec::new(),
            output_objects: Vec::new(),
            buffers: Vec::new(),
            scheme: 1,
            image: None,
            log: Vec::new(),
        };
        (desktop, out)
    }

    /// The objects whose events the part looks at.
    pub fn objects(&self) -> Objects<'_> {
        Objects {
            registry: self.registry,
            theme: self.theme,
            shell: self.shell,
            outputs: &self.output_objects,
            buffers: &self.buffers,
        }
    }

    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    /// Takes an event, and returns the requests that follow from it and the
    /// wallpapers to give the compositor, which `read` makes from the files.
    pub fn event(&mut self, event: Event, read: Read<'_>) -> (Out, Vec<Wallpaper>) {
        let mut out = Out::default();

        match event {
            Event::Global {
                name,
                interface,
                version,
            } => {
                self.bind(&mut out, name, &interface, version);
            }
            Event::Mode {
                output,
                width,
                height,
            } => {
                if let Some(o) = self.outputs.iter_mut().find(|o| o.object == output) {
                    o.size = Some((width, height));
                }
            }

            Event::Scale { .. } | Event::Done { .. } => {}
            Event::Scheme(scheme) => self.scheme = scheme,
            Event::Wallpaper(name) => self.read_image(&name, read),
            Event::Released(buffer) => self.buffers.retain(|&b| b != buffer),
            Event::Error {
                object,
                code,
                message,
            } => {
                self.log.push(format!(
                    "the compositor says of {object}: {code}, {message}"
                ));
            }
        }
        (out, self.wallpapers())
    }

    /// Binds the global `name` if it is one that the part uses.
    fn bind(&mut self, out: &mut Out, name: u32, interface: &str, version: u32) {
        let version = match interface {
            "wl_output" => version.min(OUTPUT_VERSION),
            "mikros_buffer_v1" | "mikros_shell_v1" | "mikros_theme_v1" => 1,
            _ => return,
        };
        let id = self.id();
        protocol::bind(out, self.registry, name, interface, version, id);

        match interface {
            "wl_output" => {
                self.outputs.push(Output {
                    object: id,
                    size: None,
                    made_for: None,
                });
                self.output_objects.push(id);
            }
            "mikros_buffer_v1" => self.factory = Some(id),
            "mikros_shell_v1" => self.shell = Some(id),
            _ => self.theme = Some(id),
        }
    }

    /// Reads the image that the settings name, when it is a file name of the
    /// folder and a valid image, and logs why not otherwise, leaving the
    /// wallpaper as it is (MIKSPEC-0075.R44).
    fn read_image(&mut self, name: &str, read: Read<'_>) {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            self.log
                .push(format!("the settings name no wallpaper: {name:?}"));
            return;
        }
        match read(name) {
            Err(e) => self
                .log
                .push(format!("the wallpaper {name} cannot be read: {e}")),
            Ok(bytes) => match image::decode(&bytes) {
                Ok(image) => self.image = Some((name.to_owned(), image)),
                Err(e) => self
                    .log
                    .push(format!("the wallpaper {name} is invalid: {e:?}")),
            },
        }
    }

    /// The wallpapers that the outputs lack: those whose size, the scheme or
    /// the image is not what their last wallpaper was made for.
    fn wallpapers(&mut self) -> Vec<Wallpaper> {
        let (Some((name, image)), Some(_), Some(_)) = (&self.image, self.factory, self.shell)
        else {
            return Vec::new();
        };
        let background = if self.scheme == 2 { DARK } else { LIGHT };
        let mut made = Vec::new();

        for output in &mut self.outputs {
            let Some(size) = output.size else {
                continue;
            };
            let key = (size, self.scheme, name.clone());
            if output.made_for.as_ref() == Some(&key) {
                continue;
            }
            output.made_for = Some(key);
            made.push(Wallpaper {
                output: output.object,
                size,
                pixels: image::cover(image, size, background),
            });
        }
        made
    }

    /// The requests that give the compositor `wallpaper`, whose pixels are in
    /// the memory object `memory` made for them.
    pub fn give(&mut self, out: &mut Out, wallpaper: &Wallpaper, memory: u32) -> u32 {
        let (factory, shell) = (
            self.factory.expect("a factory"),
            self.shell.expect("a shell"),
        );
        let buffer = self.id();
        self.buffers.push(buffer);

        let stride = wallpaper.size.0 * 4;
        protocol::create_buffer(out, factory, buffer, memory, wallpaper.size, stride);
        protocol::set_wallpaper(out, shell, wallpaper.output, buffer);
        buffer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mikros_wlwire::{Args, parse};

    /// A PNG of one pixel of `rgba`.
    fn pixel(rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        writer.finish().unwrap();
        out
    }

    fn files(name: &str) -> std::io::Result<Vec<u8>> {
        match name {
            "red.png" => Ok(pixel([255, 0, 0, 255])),
            "glass.png" => Ok(pixel([255, 0, 0, 128])),
            "broken.png" => Ok(b"not a picture".to_vec()),
            _ => Err(std::io::ErrorKind::NotFound.into()),
        }
    }

    /// A part that has bound an output, the buffers, the shell and the theme.
    fn ready() -> Desktop {
        let (mut desktop, _) = Desktop::new();
        for (name, interface, version) in [
            (1, "wl_output", 3),
            (2, "mikros_buffer_v1", 1),
            (3, "mikros_shell_v1", 1),
            (4, "mikros_theme_v1", 1),
        ] {
            let global = Event::Global {
                name,
                interface: interface.into(),
                version,
            };
            desktop.event(global, &files);
        }
        desktop
    }

    #[test]
    fn asks_for_the_registry_and_binds_what_it_uses() {
        let (mut desktop, out) = Desktop::new();
        assert_eq!(
            parse(&out.bytes).unwrap()[0].opcode,
            protocol::display::GET_REGISTRY
        );

        let global = |name, interface: &str, version| Event::Global {
            name,
            interface: interface.into(),
            version,
        };
        let (out, _) = desktop.event(global(1, "wl_output", 4), &files);
        let messages = parse(&out.bytes).unwrap();
        let mut bind = Args::new(messages[0].args);
        assert_eq!(
            (bind.uint(), bind.string(), bind.uint(), bind.uint()),
            (Ok(1), Ok("wl_output"), Ok(3), Ok(3))
        );

        // Other globals are left alone, and each bind has an id of its own.
        let (out, _) = desktop.event(global(2, "wl_seat", 7), &files);
        assert!(out.bytes.is_empty());
        let (out, _) = desktop.event(global(3, "mikros_shell_v1", 1), &files);
        let mut bind = Args::new(parse(&out.bytes).unwrap()[0].args);
        assert_eq!(
            (bind.uint(), bind.string(), bind.uint(), bind.uint()),
            (Ok(3), Ok("mikros_shell_v1"), Ok(1), Ok(4))
        );
    }

    #[test]
    fn gives_each_output_a_wallpaper_of_its_size_when_the_name_arrives() {
        let mut desktop = ready();
        let output = desktop.objects().outputs[0];
        assert!(
            desktop
                .event(
                    Event::Mode {
                        output,
                        width: 4,
                        height: 2
                    },
                    &files
                )
                .1
                .is_empty()
        );
        let (_, made) = desktop.event(Event::Wallpaper("red.png".into()), &files);

        assert_eq!(made.len(), 1);
        assert_eq!((made[0].output, made[0].size), (output, (4, 2)));
        assert_eq!(made[0].pixels, [0x00ff_0000; 8]);
        // Nothing changed: nothing is made again.
        assert!(desktop.event(Event::Done { output }, &files).1.is_empty());
    }

    #[test]
    fn makes_the_wallpaper_again_for_a_new_size_or_scheme() {
        let mut desktop = ready();
        let output = desktop.objects().outputs[0];
        desktop.event(
            Event::Mode {
                output,
                width: 2,
                height: 2,
            },
            &files,
        );
        desktop.event(Event::Wallpaper("glass.png".into()), &files);
        // The scheme light is the default: red at half over white.
        let light = desktop.event(Event::Scheme(2), &files).1;
        // The scheme dark: over black.
        assert_eq!(light.len(), 1);
        assert_eq!(light[0].pixels[0] >> 16, 128);
        assert_eq!(light[0].pixels[0] & 0xffff, 0);

        let (_, bigger) = desktop.event(
            Event::Mode {
                output,
                width: 3,
                height: 3,
            },
            &files,
        );
        assert_eq!(bigger[0].size, (3, 3));
    }

    #[test]
    fn keeps_the_wallpaper_when_the_image_cannot_be_used() {
        let mut desktop = ready();
        let output = desktop.objects().outputs[0];
        desktop.event(
            Event::Mode {
                output,
                width: 2,
                height: 2,
            },
            &files,
        );
        desktop.event(Event::Wallpaper("red.png".into()), &files);

        for name in [
            "",
            "nothing.png",
            "broken.png",
            "../red.png",
            "a/b.png",
            "..",
        ] {
            let (_, made) = desktop.event(Event::Wallpaper(name.into()), &files);
            assert!(made.is_empty(), "{name}");
        }
        assert_eq!(desktop.log.len(), 6);
        assert!(desktop.log[1].contains("cannot be read"));
        assert!(desktop.log[2].contains("invalid"));
    }

    #[test]
    fn gives_the_compositor_a_buffer_and_the_wallpaper_and_forgets_the_buffer_when_released() {
        let mut desktop = ready();
        let output = desktop.objects().outputs[0];
        desktop.event(
            Event::Mode {
                output,
                width: 2,
                height: 1,
            },
            &files,
        );
        let (_, made) = desktop.event(Event::Wallpaper("red.png".into()), &files);

        let mut out = Out::default();
        let buffer = desktop.give(&mut out, &made[0], 99);
        assert_eq!(out.handles, [99]);
        let messages = parse(&out.bytes).unwrap();
        assert_eq!(messages.len(), 2);
        let mut create = Args::new(messages[0].args);
        assert_eq!(
            (create.uint(), create.uint(), create.uint()),
            (Ok(buffer), Ok(2), Ok(1))
        );
        assert_eq!(
            (create.uint(), create.uint()),
            (Ok(protocol::XRGB8888), Ok(8))
        );
        assert_eq!(messages[1].opcode, protocol::shell::SET_WALLPAPER);

        assert_eq!(desktop.objects().buffers, [buffer]);
        desktop.event(Event::Released(buffer), &files);
        assert!(desktop.objects().buffers.is_empty());
    }
}
