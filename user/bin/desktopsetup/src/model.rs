//! What the setup decides without a screen or a service: the order of the
//! steps, and what a name, a password and a host name must look like
//! (MIKSPEC-0104.R2, MIKSPEC-0104.R5, MIKSPEC-0104.R6).

/// The steps, in the order that the setup takes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Keyboard,
    Zone,
    Host,
    User,
    Done,
}

impl Step {
    /// The step after this one, once it was confirmed.
    pub fn next(self) -> Step {
        match self {
            Step::Keyboard => Step::Zone,
            Step::Zone => Step::Host,
            Step::Host => Step::User,
            Step::User | Step::Done => Step::Done,
        }
    }

    /// The step before this one: none goes back from the first, and none
    /// from the completion page, which has no way back.
    pub fn back(self) -> Step {
        match self {
            Step::Keyboard | Step::Zone => Step::Keyboard,
            Step::Host => Step::Zone,
            Step::User => Step::Host,
            Step::Done => Step::Done,
        }
    }

    /// The number of the step, from 1, for the line that says where the
    /// person is; the completion page has none.
    pub fn number(self) -> Option<usize> {
        match self {
            Step::Keyboard => Some(1),
            Step::Zone => Some(2),
            Step::Host => Some(3),
            Step::User => Some(4),
            Step::Done => None,
        }
    }
}

/// The number of steps that have a number.
pub const STEPS: usize = 4;
/// The name that the host name step suggests.
pub const HOST_SUGGESTED: &str = "mikros";
/// The longest host name, the longest full name and password that the
/// accounts service takes.
pub const HOST_MAX: usize = 63;
pub const FULL_NAME_MAX: usize = 128;
pub const PASSWORD_MAX: usize = 1024;

/// The indices of the labels in `labels` that hold `filter`, ignoring case and
/// taking a space for an underscore, in order; all of them for an empty
/// filter.
pub fn filter_indices(labels: &[String], filter: &str) -> Vec<usize> {
    let filter = filter.trim().to_lowercase().replace('_', " ");
    labels
        .iter()
        .enumerate()
        .filter(|(_, l)| filter.is_empty() || l.to_lowercase().replace('_', " ").contains(&filter))
        .map(|(i, _)| i)
        .collect()
}

/// Whether `name` is a host name that MIKSPEC-0100.R21 allows: 1 to 63
/// ASCII letters, digits and `-`, not starting or ending with `-`.
pub fn valid_host(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= HOST_MAX
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Why the first user's details are not complete, if they are not; the
/// password is checked in the order that the page shows its fields.
pub fn user_problem(
    name: &str,
    full_name: &str,
    password: &str,
    again: &str,
) -> Option<&'static str> {
    if !mikros_userdb::valid_name(name) {
        return Some(
            "The user name starts with a lowercase letter, followed by at most 31 lowercase letters, digits and hyphens.",
        );
    }
    if full_name.trim().is_empty() || full_name.len() > FULL_NAME_MAX {
        return Some("Enter a full name of at most 128 bytes.");
    }
    if password.is_empty() || password.len() > PASSWORD_MAX {
        return Some("Enter a password.");
    }
    if password != again {
        return Some("The passwords differ.");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_go_on_in_order_and_back() {
        let mut step = Step::Keyboard;
        let mut seen = vec![step];
        while step != Step::Done {
            step = step.next();
            seen.push(step);
        }
        assert_eq!(
            seen,
            [
                Step::Keyboard,
                Step::Zone,
                Step::Host,
                Step::User,
                Step::Done
            ]
        );
        assert_eq!(Step::Done.next(), Step::Done);
        assert_eq!(Step::User.back(), Step::Host);
        assert_eq!(Step::Host.back(), Step::Zone);
        assert_eq!(Step::Zone.back(), Step::Keyboard);
        assert_eq!(Step::Keyboard.back(), Step::Keyboard);
        // The completion page has no way back, as the user exists then.
        assert_eq!(Step::Done.back(), Step::Done);
        assert_eq!(Step::Done.number(), None);
        assert_eq!(Step::User.number(), Some(STEPS));
    }

    #[test]
    fn filters_labels_by_a_part_ignoring_case_and_underscores() {
        let labels: Vec<String> = ["English (US)", "America/New_York", "Europe/Berlin"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(filter_indices(&labels, ""), [0, 1, 2]);
        assert_eq!(filter_indices(&labels, "new york"), [1]);
        assert_eq!(filter_indices(&labels, "NEW_YORK"), [1]);
        assert_eq!(filter_indices(&labels, "e"), [0, 1, 2]);
        assert_eq!(filter_indices(&labels, "berl"), [2]);
        assert!(filter_indices(&labels, "zzz").is_empty());
    }

    #[test]
    fn host_names_follow_the_rule_of_the_file() {
        for good in ["mikros", "a", "My-PC2", &"a".repeat(63), "a-b"] {
            assert!(valid_host(good), "{good}");
        }
        for bad in ["", "-a", "a-", "a b", "a.b", "ä", &"a".repeat(64), "a_b"] {
            assert!(!valid_host(bad), "{bad}");
        }
    }

    #[test]
    fn the_details_of_the_first_user_are_checked_in_order() {
        assert_eq!(user_problem("dee", "Dee", "secret", "secret"), None);
        assert!(user_problem("Dee", "Dee", "secret", "secret").is_some());
        assert!(user_problem("", "Dee", "secret", "secret").is_some());
        assert!(user_problem("dee", "  ", "secret", "secret").is_some());
        assert!(user_problem("dee", &"x".repeat(129), "secret", "secret").is_some());
        assert!(user_problem("dee", "Dee", "", "").is_some());
        assert_eq!(
            user_problem("dee", "Dee", "secret", "other"),
            Some("The passwords differ.")
        );
    }
}
