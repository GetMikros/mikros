//! The format of a generation (MIKSPEC-0108.R4): a header, the store, and
//! the CRC-32C of everything before it, which is in the last four bytes.

use crate::crc::crc32c;
use mikros_prefs::store::{Registered, SchemaFile, Store, Values};
use mikros_schema::Value;

const MAGIC: &[u8; 4] = b"MSET";
/// The version that it writes, and the oldest that it reads: version 1 has
/// no name and icon of a registered schema.
const VERSION: u32 = 2;
const OLDEST: u32 = 1;

/// Why bytes are not a generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// Fewer bytes than a header and a checksum.
    Short,
    /// The checksum does not match the content.
    Checksum,
    /// The bytes do not start as a generation does, or have a version that
    /// this service does not know.
    Header,
    /// The content does not hold what its lengths say.
    Content,
}

/// The bytes of `store` as a generation.
pub fn encode(store: &Store) -> Vec<u8> {
    write(store, VERSION)
}

fn write(store: &Store, version: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    put_u32(&mut out, version);
    out.extend_from_slice(&store.catalog_version.to_le_bytes());

    put_values(&mut out, &store.defaults);
    put_values(&mut out, &store.system);
    put_u32(&mut out, store.users.len() as u32);
    for (user, values) in &store.users {
        put_u32(&mut out, *user);
        put_values(&mut out, values);
    }

    put_u32(&mut out, store.schemas.len() as u32);
    for schema in &store.schemas {
        put_bytes(&mut out, schema.owner.as_bytes());
        put_u32(&mut out, schema.user);
        put_u32(&mut out, schema.files.len() as u32);
        for file in &schema.files {
            put_bytes(&mut out, file.name.as_bytes());
            put_bytes(&mut out, &file.data);
        }
        if version >= 2 {
            put_bytes(&mut out, schema.name.as_bytes());
            put_bytes(&mut out, schema.icon.as_bytes());
        }
    }

    let sum = crc32c(&out);
    put_u32(&mut out, sum);
    out
}

/// The store that `bytes` hold, when they are a generation.
pub fn decode(bytes: &[u8]) -> Result<Store, Bad> {
    if bytes.len() < MAGIC.len() + 4 + 8 + 4 {
        return Err(Bad::Short);
    }
    let (body, sum) = bytes.split_at(bytes.len() - 4);
    if crc32c(body) != u32::from_le_bytes(sum.try_into().expect("four bytes")) {
        return Err(Bad::Checksum);
    }

    let mut r = Reader { rest: body };
    if r.take(4)? != MAGIC {
        return Err(Bad::Header);
    }
    let version = r.u32()?;
    if !(OLDEST..=VERSION).contains(&version) {
        return Err(Bad::Header);
    }

    let mut store = Store {
        catalog_version: r.u64()?,
        defaults: r.values()?,
        system: r.values()?,
        ..Store::default()
    };

    for _ in 0..r.count(8)? {
        let user = r.u32()?;
        store.users.insert(user, r.values()?);
    }

    for _ in 0..r.count(12)? {
        let owner = r.string()?;
        let user = r.u32()?;
        let mut files = Vec::new();
        for _ in 0..r.count(8)? {
            files.push(SchemaFile {
                name: r.string()?,
                data: r.bytes()?.to_vec(),
            });
        }
        let (name, icon) = match version {
            1 => (String::new(), String::new()),
            _ => (r.string()?, r.string()?),
        };
        store.schemas.push(Registered {
            owner,
            user,
            files,
            name,
            icon,
        });
    }

    if r.rest.is_empty() {
        Ok(store)
    } else {
        Err(Bad::Content)
    }
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

fn put_values(out: &mut Vec<u8>, values: &Values) {
    put_u32(out, values.len() as u32);
    for (key, value) in values {
        put_bytes(out, key.as_bytes());
        put_value(out, value);
    }
}

fn put_value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Bool(b) => out.extend_from_slice(&[1, u8::from(*b)]),
        Value::Int(i) => {
            out.push(2);
            out.extend_from_slice(&i.to_le_bytes());
        }
        Value::Number(n) => {
            out.push(3);
            out.extend_from_slice(&n.to_bits().to_le_bytes());
        }
        Value::Text(text) => {
            out.push(4);
            put_bytes(out, text.as_bytes());
        }
        Value::List(items) => {
            out.push(5);
            put_u32(out, items.len() as u32);
            for item in items {
                put_bytes(out, item.as_bytes());
            }
        }
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], Bad> {
        if self.rest.len() < len {
            return Err(Bad::Content);
        }
        let (head, rest) = self.rest.split_at(len);
        self.rest = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, Bad> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, Bad> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn u64(&mut self) -> Result<u64, Bad> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    /// A count of items that each take at least `least` bytes, which is
    /// refused when the bytes left cannot hold that many.
    fn count(&mut self, least: usize) -> Result<usize, Bad> {
        let count = self.u32()? as usize;
        if count.checked_mul(least).is_none_or(|b| b > self.rest.len()) {
            return Err(Bad::Content);
        }
        Ok(count)
    }

    fn bytes(&mut self) -> Result<&'a [u8], Bad> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    fn string(&mut self) -> Result<String, Bad> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| Bad::Content)
    }

    fn value(&mut self) -> Result<Value, Bad> {
        Ok(match self.u8()? {
            1 => Value::Bool(self.u8()? != 0),
            2 => Value::Int(i64::from_le_bytes(
                self.take(8)?.try_into().expect("eight bytes"),
            )),
            3 => Value::Number(f64::from_bits(self.u64()?)),
            4 => Value::Text(self.string()?),
            5 => {
                let mut items = Vec::new();
                for _ in 0..self.count(4)? {
                    items.push(self.string()?);
                }
                Value::List(items)
            }
            _ => return Err(Bad::Content),
        })
    }

    fn values(&mut self) -> Result<Values, Bad> {
        let mut values = Values::new();
        for _ in 0..self.count(5)? {
            let key = self.string()?;
            values.insert(key, self.value()?);
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Store {
        let mut store = Store {
            catalog_version: 7,
            ..Store::default()
        };
        store.defaults.insert("a.b/x".into(), Value::Bool(true));
        store.system.insert("a.b/y".into(), Value::Int(-5));
        let mut user = Values::new();
        user.insert("a.b/z".into(), Value::Number(1.5));
        user.insert("a.b/t".into(), Value::Text("héllo".into()));
        user.insert("a.b/l".into(), Value::List(vec!["p".into(), "q".into()]));
        store.users.insert(1000, user);
        store.users.insert(1001, Values::new());

        store.schemas.push(Registered {
            owner: "a.b".into(),
            user: u32::MAX,
            files: vec![SchemaFile {
                name: "settings.yaml".into(),
                data: b"version: 1\n".to_vec(),
            }],
            name: "Ünit".into(),
            icon: "icons/a.svg".into(),
        });
        store
    }

    #[test]
    fn keeps_every_part_of_the_store() {
        let store = sample();
        assert_eq!(decode(&encode(&store)), Ok(store));
        assert_eq!(decode(&encode(&Store::default())), Ok(Store::default()));
    }

    #[test]
    fn notices_a_change_of_any_byte() {
        let bytes = encode(&sample());
        for at in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[at] ^= 0x01;
            assert!(decode(&changed).is_err(), "byte {at}");
        }
    }

    #[test]
    fn refuses_short_and_cut_bytes() {
        let bytes = encode(&sample());
        assert_eq!(decode(&[]), Err(Bad::Short));
        for len in 0..bytes.len() {
            assert!(decode(&bytes[..len]).is_err(), "length {len}");
        }
    }

    #[test]
    fn refuses_a_count_that_the_bytes_cannot_hold() {
        // A valid checksum over a content that claims four billion users.
        let mut body = Vec::new();
        body.extend_from_slice(MAGIC);
        put_u32(&mut body, VERSION);
        body.extend_from_slice(&1u64.to_le_bytes());
        put_u32(&mut body, 0);
        put_u32(&mut body, 0);
        put_u32(&mut body, u32::MAX);
        let sum = crc32c(&body);
        put_u32(&mut body, sum);
        assert_eq!(decode(&body), Err(Bad::Content));
    }

    #[test]
    fn reads_a_generation_of_version_1_with_no_name_and_icon() {
        let store = sample();
        let old = decode(&write(&store, 1)).unwrap();
        assert_eq!(old.schemas[0].owner, "a.b");
        assert_eq!(old.schemas[0].files, store.schemas[0].files);
        assert_eq!(old.schemas[0].name, "");
        assert_eq!(old.schemas[0].icon, "");
        assert_eq!(old.catalog_version, store.catalog_version);
        assert_eq!(old.users, store.users);
    }

    #[test]
    fn refuses_another_version() {
        let mut body = Vec::new();
        body.extend_from_slice(MAGIC);
        put_u32(&mut body, VERSION + 1);
        body.extend_from_slice(&[0; 20]);
        let sum = crc32c(&body);
        put_u32(&mut body, sum);
        assert_eq!(decode(&body), Err(Bad::Header));
    }
}
