//! What a change must satisfy before the library sends it
//! (MIKSPEC-0109.R6).

use crate::defaults::Defaults;
use crate::error::{Error, Value};

/// The most changes in one `Set`, and keys in one `Reset`.
pub const MAX_CHANGES: usize = 32;

/// Whether the changes `changes` may be sent: at most 32, each of a key
/// that the schema declares and of a value that is valid for it.
pub fn check_changes(defaults: &Defaults, changes: &[(String, Value)]) -> Result<(), Error> {
    if changes.len() > MAX_CHANGES {
        return Err(Error::NoResources);
    }
    changes
        .iter()
        .try_for_each(|(key, value)| defaults.check(key, value))
}

/// Whether the keys `keys` may be reset: at most 32, each declared.
pub fn check_keys(defaults: &Defaults, keys: &[String]) -> Result<(), Error> {
    if keys.len() > MAX_CHANGES {
        return Err(Error::NoResources);
    }
    match defaults.has_schema() {
        true => keys
            .iter()
            .try_for_each(|key| match defaults.is_declared(key) {
                true => Ok(()),
                false => Err(Error::UnknownKey),
            }),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = "version: 1
owner: app.test
settings:
  - {place: p/s, key: a, type: int, default: 1, min: 0, max: 10}
  - {place: p/s, key: b, type: bool, default: true}
";

    fn defaults() -> Defaults {
        Defaults::from_yaml("app.test", YAML, true).unwrap()
    }

    fn change(key: &str, value: Value) -> (String, Value) {
        (key.to_string(), value)
    }

    #[test]
    fn valid_changes_pass_and_an_invalid_one_fails_the_group() {
        let d = defaults();
        let good = vec![change("a", Value::Int(5)), change("b", Value::Bool(false))];
        assert_eq!(check_changes(&d, &good), Ok(()));

        let bad = vec![change("a", Value::Int(5)), change("b", Value::Int(1))];
        assert_eq!(check_changes(&d, &bad), Err(Error::InvalidValue));
        let out = vec![change("a", Value::Int(50))];
        assert_eq!(check_changes(&d, &out), Err(Error::InvalidValue));
        let unknown = vec![change("c", Value::Int(1))];
        assert_eq!(check_changes(&d, &unknown), Err(Error::UnknownKey));
    }

    #[test]
    fn more_than_32_changes_or_keys_need_too_many_resources() {
        let d = defaults();
        let many: Vec<(String, Value)> = (0..33).map(|_| change("a", Value::Int(1))).collect();
        assert_eq!(check_changes(&d, &many), Err(Error::NoResources));
        assert_eq!(check_changes(&d, &many[..32]), Ok(()));

        let keys: Vec<String> = (0..33).map(|_| "a".to_string()).collect();
        assert_eq!(check_keys(&d, &keys), Err(Error::NoResources));
        assert_eq!(check_keys(&d, &keys[..32]), Ok(()));
    }

    #[test]
    fn a_reset_names_declared_keys_where_there_is_a_schema() {
        let d = defaults();
        assert_eq!(check_keys(&d, &["a".to_string()]), Ok(()));
        assert_eq!(check_keys(&d, &["z".to_string()]), Err(Error::UnknownKey));
        assert_eq!(check_keys(&Defaults::none(), &["z".to_string()]), Ok(()));
    }
}
