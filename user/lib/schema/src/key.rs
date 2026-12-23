//! Keys (MIKSPEC-0107.R2).

use alloc::string::String;

/// The longest full key, in bytes, that the protocols carry.
pub const MAX_KEY: usize = 256;
/// The most segments that the path of a key has.
const MAX_SEGMENTS: usize = 6;
/// The longest segment, in bytes.
const MAX_SEGMENT: usize = 64;
/// The longest path, in bytes.
const MAX_PATH: usize = 120;

/// Why a text is not a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// The key is longer than `MAX_KEY` bytes.
    TooLong,
    /// The owner is missing or holds a `/`.
    Owner,
    /// The path has no segment, too many, a segment that is empty or too
    /// long, a character that is not allowed, or is too long.
    Path,
}

/// A full key: an owner, `/`, and a path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    full: String,
    split: usize,
}

impl Key {
    /// The key that `text` is, which is the full key, or when `owner` is
    /// given and the text does not start with it, the path alone, that is
    /// read relative to the owner. A full key must start with `<owner>/`
    /// when an owner is given.
    pub fn parse(text: &str, owner: Option<&str>) -> Result<Key, KeyError> {
        if let Some(owner) = owner {
            let prefix = text.strip_prefix(owner).and_then(|r| r.strip_prefix('/'));
            if prefix.is_none() {
                return Key::new(owner, text);
            }
        }
        let (owner, path) = text.split_once('/').ok_or(KeyError::Path)?;
        Key::new(owner, path)
    }

    /// The key of `owner` with the path `path`.
    pub fn new(owner: &str, path: &str) -> Result<Key, KeyError> {
        if owner.is_empty() || owner.contains('/') {
            return Err(KeyError::Owner);
        }
        if !valid_path(path) {
            return Err(KeyError::Path);
        }
        if owner.len() + 1 + path.len() > MAX_KEY {
            return Err(KeyError::TooLong);
        }

        let mut full = String::with_capacity(owner.len() + 1 + path.len());
        full.push_str(owner);
        full.push('/');
        full.push_str(path);
        Ok(Key {
            split: owner.len(),
            full,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.full
    }

    pub fn owner(&self) -> &str {
        &self.full[..self.split]
    }

    pub fn path(&self) -> &str {
        &self.full[self.split + 1..]
    }
}

/// Whether `path` is one to six segments of lower case letters, digits and
/// `_` that are separated by `/`, in at most 120 bytes.
fn valid_path(path: &str) -> bool {
    if path.len() > MAX_PATH {
        return false;
    }

    let mut segments = 0;
    for segment in path.split('/') {
        segments += 1;
        let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if segment.is_empty() || segment.len() > MAX_SEGMENT || !segment.chars().all(allowed) {
            return false;
        }
    }
    segments <= MAX_SEGMENTS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_full_key() {
        let key = Key::parse("system.mikros.files/view/icon_size", None).unwrap();
        assert_eq!(key.owner(), "system.mikros.files");
        assert_eq!(key.path(), "view/icon_size");
        assert_eq!(key.as_str(), "system.mikros.files/view/icon_size");
    }

    #[test]
    fn reads_a_path_relative_to_the_owner() {
        let key = Key::parse("view/icon_size", Some("com.example.app")).unwrap();
        assert_eq!(key.as_str(), "com.example.app/view/icon_size");

        let full = Key::parse("com.example.app/theme", Some("com.example.app")).unwrap();
        assert_eq!(full.path(), "theme");
    }

    #[test]
    fn reads_text_that_does_not_start_with_the_owner_as_a_path() {
        let key = Key::parse("other/x", Some("com.example.app")).unwrap();
        assert_eq!(key.as_str(), "com.example.app/other/x");
    }

    #[test]
    fn checks_the_path() {
        assert_eq!(Key::new("a.b", ""), Err(KeyError::Path));
        assert_eq!(Key::new("a.b", "/x"), Err(KeyError::Path));
        assert_eq!(Key::new("a.b", "x//y"), Err(KeyError::Path));
        assert_eq!(Key::new("a.b", "X"), Err(KeyError::Path));
        assert_eq!(Key::new("a.b", "a-b"), Err(KeyError::Path));
        assert_eq!(
            Key::new("a.b", "a/b/c/d/e/f"),
            Ok(Key::new("a.b", "a/b/c/d/e/f").unwrap())
        );
        assert_eq!(Key::new("a.b", "a/b/c/d/e/f/g"), Err(KeyError::Path));
        assert_eq!(Key::new("", "x"), Err(KeyError::Owner));
        assert_eq!(Key::new("a/b", "x"), Err(KeyError::Owner));
    }

    #[test]
    fn checks_the_lengths() {
        let segment = "a".repeat(64);
        assert!(Key::new("o", &segment).is_ok());
        assert_eq!(Key::new("o", &"a".repeat(65)), Err(KeyError::Path));

        // 64 + 1 + 55 is 120 bytes of path.
        let path = alloc::format!("{segment}/{}", "b".repeat(55));
        assert_eq!(path.len(), 120);
        assert!(Key::new("o", &path).is_ok());
        let long = alloc::format!("{segment}/{}", "b".repeat(56));
        assert_eq!(Key::new("o", &long), Err(KeyError::Path));

        // The owner and the path must fit in 256 bytes together.
        let owner = "o".repeat(200);
        assert_eq!(Key::new(&owner, &path), Err(KeyError::TooLong));
    }
}
