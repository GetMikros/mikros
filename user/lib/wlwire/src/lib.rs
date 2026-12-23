//! The Wayland wire format as the compositor carries it over a channel
//! (MIKSPEC-0066.R24): messages of an 8-byte header, the object and the
//! size and opcode, and arguments in whole words, with the handles of the
//! `fd` arguments in a list beside the bytes, in order, and the requests of
//! `wl_display` and `wl_registry` that every client makes.

/// What is wrong with the bytes of a channel message.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// A message that is shorter than its header, or than it says.
    Short,
    /// A string that is not UTF-8, or has no end.
    String,
}

/// A message received: the object, the opcode and the bytes of its arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct Message<'a> {
    pub object: u32,
    pub opcode: u16,
    pub args: &'a [u8],
}

/// The messages in the bytes of one channel message.
pub fn parse(mut bytes: &[u8]) -> Result<Vec<Message<'_>>, Error> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let head: [u8; 8] = bytes.get(..8).ok_or(Error::Short)?.try_into().unwrap();
        let object = u32::from_ne_bytes(head[..4].try_into().unwrap());
        let second = u32::from_ne_bytes(head[4..].try_into().unwrap());
        let (size, opcode) = ((second >> 16) as usize, (second & 0xffff) as u16);

        if size < 8 || size % 4 != 0 || size > bytes.len() {
            return Err(Error::Short);
        }
        out.push(Message {
            object,
            opcode,
            args: &bytes[8..size],
        });
        bytes = &bytes[size..];
    }
    Ok(out)
}

/// A reader of the arguments of a message.
pub struct Args<'a> {
    data: &'a [u8],
}

impl<'a> Args<'a> {
    pub fn new(data: &'a [u8]) -> Args<'a> {
        Args { data }
    }

    pub fn uint(&mut self) -> Result<u32, Error> {
        let word = self.data.get(..4).ok_or(Error::Short)?;
        self.data = &self.data[4..];
        Ok(u32::from_ne_bytes(word.try_into().unwrap()))
    }

    /// A string, whose length counts its end, padded to a whole word.
    pub fn string(&mut self) -> Result<&'a str, Error> {
        let len = self.uint()? as usize;
        let padded = len.next_multiple_of(4);
        let bytes = self.data.get(..padded).ok_or(Error::Short)?;
        self.data = &self.data[padded..];

        let (text, end) = bytes[..len].split_at(len.saturating_sub(1));
        if len == 0 || end != [0] {
            return Err(Error::String);
        }
        std::str::from_utf8(text).map_err(|_| Error::String)
    }
}

/// The messages to send in one channel message, with their handles.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub bytes: Vec<u8>,
    pub handles: Vec<u32>,
}

/// The arguments of a message being made.
pub struct Writer<'a> {
    out: &'a mut Out,
}

impl Writer<'_> {
    pub fn uint(&mut self, value: u32) -> &mut Self {
        self.out.bytes.extend(value.to_ne_bytes());
        self
    }

    pub fn string(&mut self, text: &str) -> &mut Self {
        let len = text.len() + 1;
        self.uint(len as u32);
        self.out.bytes.extend(text.as_bytes());
        self.out.bytes.resize(
            self.out.bytes.len() + len.next_multiple_of(4) - text.len(),
            0,
        );
        self
    }

    /// A handle, which goes in the list beside the bytes.
    pub fn handle(&mut self, handle: u32) -> &mut Self {
        self.out.handles.push(handle);
        self
    }
}

impl Out {
    /// Adds a message to `object` with `opcode`, whose arguments `args` writes.
    pub fn message(&mut self, object: u32, opcode: u16, args: impl FnOnce(&mut Writer<'_>)) {
        let start = self.bytes.len();
        self.bytes.extend(object.to_ne_bytes());
        self.bytes.extend(0u32.to_ne_bytes());
        args(&mut Writer { out: self });

        let size = (self.bytes.len() - start) as u32;
        let second = (size << 16) | u32::from(opcode);
        self.bytes[start + 4..start + 8].copy_from_slice(&second.to_ne_bytes());
    }
}

/// The object that every connection has.
pub const DISPLAY: u32 = 1;

pub mod display {
    pub const SYNC: u16 = 0;
    pub const GET_REGISTRY: u16 = 1;
    pub const ERROR: u16 = 0;
}

pub mod registry {
    pub const BIND: u16 = 0;
    pub const GLOBAL: u16 = 0;
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_and_reads_messages_with_words_and_strings() {
        let mut out = Out::default();
        out.message(1, 1, |w| {
            w.uint(2);
        });
        out.message(2, 0, |w| {
            w.uint(5).string("mikros_shell_v1").uint(1).uint(9);
        });

        let messages = parse(&out.bytes).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!((messages[0].object, messages[0].opcode), (1, 1));
        assert_eq!(Args::new(messages[0].args).uint(), Ok(2));

        let mut args = Args::new(messages[1].args);
        assert_eq!(args.uint(), Ok(5));
        assert_eq!(args.string(), Ok("mikros_shell_v1"));
        assert_eq!((args.uint(), args.uint()), (Ok(1), Ok(9)));
        assert_eq!(args.uint(), Err(Error::Short));
    }

    #[test]
    fn pads_a_string_to_a_whole_word() {
        let mut out = Out::default();
        // 3 letters and the end fill a word; 4 need two.
        out.message(1, 0, |w| {
            w.string("abc").string("abcd");
        });
        assert_eq!(out.bytes.len(), 8 + (4 + 4) + (4 + 8));
        let messages = parse(&out.bytes).unwrap();
        let mut args = Args::new(messages[0].args);
        assert_eq!((args.string(), args.string()), (Ok("abc"), Ok("abcd")));
    }

    #[test]
    fn keeps_handles_beside_the_bytes_in_order() {
        let mut out = Out::default();
        out.message(3, 2, |w| {
            w.handle(7).uint(1).handle(9);
        });
        assert_eq!(out.handles, [7, 9]);
        assert_eq!(out.bytes.len(), 12);
    }

    #[test]
    fn refuses_what_is_cut_short_or_has_a_wrong_size() {
        assert_eq!(parse(&[1, 0, 0]), Err(Error::Short));
        let mut out = Out::default();
        out.message(1, 0, |w| {
            w.uint(1);
        });
        assert_eq!(parse(&out.bytes[..11]), Err(Error::Short));
        let mut bad = out.bytes.clone();
        bad[6] = 0;
        bad[7] = 0;
        assert_eq!(parse(&bad), Err(Error::Short));
    }

    #[test]
    fn refuses_a_string_without_its_end() {
        let mut args = Args::new(&[2, 0, 0, 0, b'a', b'b', 0, 0]);
        assert_eq!(args.string(), Err(Error::String));
        assert_eq!(Args::new(&[0, 0, 0, 0]).string(), Err(Error::String));
    }
}
