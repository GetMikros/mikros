//! What the Settings app asks for and what it knows of the settings: the
//! values that the compositor last told, with the failures of the requests
//! (MIKSPEC-0105.R10). It draws nothing and speaks no protocol.

use std::collections::{BTreeMap, VecDeque};

/// A request that the app sends (MIKSPEC-0105.R10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Set { key: String, value: String },
    Reset { key: String },
    Discard { key: String },
}

/// The colours of a named accent in the two schemes, as `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accent {
    pub name: String,
    pub light: String,
    pub dark: String,
}

/// What the app knows of the settings.
#[derive(Debug, Default)]
pub struct Settings {
    /// The latest value and source of each key.
    values: BTreeMap<String, (String, u32)>,
    pub accents: Vec<Accent>,
    /// The error code of the latest failed request of each key.
    errors: BTreeMap<String, u32>,
    /// The key of a request that failed because the user's file of its key is
    /// invalid, and which the user has not chosen to replace yet or whose
    /// replacement is not done.
    invalid_file: Option<String>,
    /// The kinds of the requests that no `done` has answered yet, oldest
    /// first, and whether each is a `discard`.
    in_flight: VecDeque<bool>,
}

impl Settings {
    /// The value that the latest `value` event gave for `key`, or none when
    /// it is empty or not known.
    pub fn value(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .map(|(v, _)| v.as_str())
            .filter(|v| !v.is_empty())
    }

    /// Where the value comes from: 1 for none, 2 for a system file, 3 for the
    /// user's file.
    pub fn source(&self, key: &str) -> u32 {
        self.values.get(key).map_or(1, |&(_, s)| s)
    }

    /// Whether the row of `key` offers to go back to what the system gives
    /// (MIKSPEC-0105.R10).
    pub fn can_reset(&self, key: &str) -> bool {
        self.source(key) == 3
    }

    /// The error code that the latest request of `key` failed with.
    pub fn error(&self, key: &str) -> Option<u32> {
        self.errors.get(key).copied()
    }

    /// Whether the file of the user's settings was found invalid, which the
    /// app shows until the user's choice to replace it is done.
    pub fn invalid_file(&self) -> bool {
        self.invalid_file.is_some()
    }

    /// The scheme in use, `light` unless the compositor said `dark`.
    pub fn scheme(&self) -> &str {
        match self.value("scheme") {
            Some("dark") => "dark",
            _ => "light",
        }
    }

    /// The colour of the accent `name` in the scheme in use, as `#rrggbb`.
    pub fn accent_colour(&self, name: &str) -> Option<&str> {
        let accent = self.accents.iter().find(|a| a.name == name)?;
        Some(match self.scheme() {
            "dark" => &accent.dark,
            _ => &accent.light,
        })
    }

    /// A change of the control of `key` to `value`, sent at once, with no
    /// button to apply it.
    pub fn change(&mut self, key: &str, value: &str) -> Request {
        self.errors.remove(key);
        self.in_flight.push_back(false);
        Request::Set {
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    /// The request to go back to what the system gives for `key`, only
    /// where the value comes from the user's file.
    pub fn reset(&mut self, key: &str) -> Option<Request> {
        if !self.can_reset(key) {
            return None;
        }
        self.errors.remove(key);
        self.in_flight.push_back(false);
        Some(Request::Reset {
            key: key.to_owned(),
        })
    }

    /// The user chose to replace the invalid file, which discards its
    /// content: the request, and none when no request failed for that
    /// reason. The failed change is not sent again.
    pub fn replace_invalid_file(&mut self) -> Option<Request> {
        let key = self.invalid_file.clone()?;
        self.in_flight.push_back(true);
        Some(Request::Discard { key })
    }

    /// A `value` event.
    pub fn on_value(&mut self, key: &str, value: &str, source: u32) {
        self.errors.remove(key);
        self.values
            .insert(key.to_owned(), (value.to_owned(), source));
    }

    /// An `accent_colour` event.
    pub fn on_accent(&mut self, name: &str, light: &str, dark: &str) {
        let accent = Accent {
            name: name.to_owned(),
            light: light.to_owned(),
            dark: dark.to_owned(),
        };
        match self.accents.iter_mut().find(|a| a.name == name) {
            Some(known) => *known = accent,
            None => self.accents.push(accent),
        }
    }

    /// An `error` event: `invalid_file`, code 4, also shows that the file
    /// is invalid.
    pub fn on_error(&mut self, key: &str, code: u32) {
        self.errors.insert(key.to_owned(), code);
        if code == 4 {
            self.invalid_file = Some(key.to_owned());
        }
    }

    /// A `done` event, which ends the oldest request; the end of a `discard`
    /// clears the notice about the invalid file.
    pub fn on_done(&mut self) {
        if self.in_flight.pop_front() == Some(true) {
            self.invalid_file = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_a_reset_only_for_a_value_of_the_users_file() {
        let mut settings = Settings::default();
        settings.on_value("noise", "2", 1);
        assert!(settings.reset("noise").is_none());
        settings.on_value("noise", "2", 2);
        assert!(settings.reset("noise").is_none());
        settings.on_value("noise", "4", 3);
        assert!(settings.can_reset("noise"));
        assert_eq!(
            settings.reset("noise"),
            Some(Request::Reset {
                key: "noise".into()
            })
        );
    }

    #[test]
    fn shows_no_choice_for_an_empty_value_and_the_latest_value_otherwise() {
        let mut settings = Settings::default();
        assert_eq!(settings.value("wallpaper"), None);
        settings.on_value("wallpaper", "", 1);
        assert_eq!(settings.value("wallpaper"), None);
        settings.on_value("wallpaper", "blue.png", 3);
        assert_eq!(settings.value("wallpaper"), Some("blue.png"));
        assert_eq!(settings.source("wallpaper"), 3);
    }

    #[test]
    fn shows_an_accent_in_the_colours_of_the_scheme_in_use() {
        let mut settings = Settings::default();
        settings.on_accent("purple", "#af52de", "#bf5af2");
        assert_eq!(settings.accent_colour("purple"), Some("#af52de"));
        settings.on_value("scheme", "dark", 3);
        assert_eq!(settings.accent_colour("purple"), Some("#bf5af2"));
        assert_eq!(settings.accent_colour("teal"), None);
        // A second event for the name replaces the colours.
        settings.on_accent("purple", "#000001", "#000002");
        assert_eq!(settings.accents.len(), 1);
        assert_eq!(settings.accent_colour("purple"), Some("#000002"));
    }

    #[test]
    fn sends_a_change_at_once_and_shows_a_failure_at_its_row_until_the_next_request() {
        let mut settings = Settings::default();
        settings.on_value("scheme", "light", 2);
        let request = settings.change("scheme", "dark");
        assert_eq!(
            request,
            Request::Set {
                key: "scheme".into(),
                value: "dark".into()
            }
        );
        settings.on_error("scheme", 2);
        settings.on_done();
        assert_eq!(settings.error("scheme"), Some(2));
        // The value shown is the latest value event, not the failed change.
        assert_eq!(settings.value("scheme"), Some("light"));
        assert!(!settings.invalid_file());

        settings.change("scheme", "dark");
        assert_eq!(settings.error("scheme"), None);
    }

    #[test]
    fn shows_an_invalid_file_until_its_replacement_is_done_and_never_resends_the_change() {
        let mut settings = Settings::default();
        settings.change("scheme", "dark");
        settings.on_error("scheme", 4);
        settings.on_done();
        assert!(settings.invalid_file());
        // Nothing is sent until the user chooses.
        assert_eq!(settings.error("scheme"), Some(4));

        let discard = settings.replace_invalid_file();
        assert_eq!(
            discard,
            Some(Request::Discard {
                key: "scheme".into()
            })
        );
        // The notice stays until `done` ends the discard.
        assert!(settings.invalid_file());
        settings.on_value("scheme", "light", 1);
        assert!(settings.invalid_file());
        settings.on_done();
        assert!(!settings.invalid_file());
        // With no invalid file, there is nothing to replace.
        assert_eq!(settings.replace_invalid_file(), None);
    }

    #[test]
    fn a_done_of_another_request_does_not_clear_the_notice() {
        let mut settings = Settings::default();
        settings.change("scheme", "dark");
        settings.on_error("scheme", 4);
        settings.on_done();
        settings.replace_invalid_file();
        // A request made while the discard is open is answered after it.
        settings.change("noise", "3");
        settings.on_done();
        assert!(!settings.invalid_file());
        settings.on_done();
        assert!(!settings.invalid_file());
    }
}
