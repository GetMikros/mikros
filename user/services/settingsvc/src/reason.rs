//! The reason of a request of `admin.settings.write` (MIKSPEC-0108.R13).

use mikros_schema::Value;

/// The most bytes of a reason.
const MAX: usize = 256;

/// A value as text.
fn text_of(value: &Value) -> String {
    match value {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Text(t) => t.clone(),
        Value::List(items) => items.join(", "),
    }
}

/// What `verb` does to `key`, with the new value after ` = ` unless there
/// is none or the key's reading is protected, cut to fit with `...` at the
/// end when it is too long.
pub fn text(verb: &str, key: &str, value: Option<&Value>, hide: bool) -> String {
    let mut reason = format!("{verb} {key}");
    if let (Some(value), false) = (value, hide) {
        reason.push_str(" = ");
        reason.push_str(&text_of(value));
    }

    if reason.len() > MAX {
        let mut end = MAX - 3;
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
        reason.push_str("...");
    }
    reason
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_key_and_the_new_value() {
        let five = Value::Int(5);
        assert_eq!(
            text("Change", "a.b/x", Some(&five), false),
            "Change a.b/x = 5"
        );
        let yes = Value::Bool(true);
        assert_eq!(
            text("Change", "a.b/x", Some(&yes), false),
            "Change a.b/x = true"
        );
        let list = Value::List(vec!["a".into(), "b".into()]);
        assert_eq!(
            text("Change", "a.b/x", Some(&list), false),
            "Change a.b/x = a, b"
        );
        assert_eq!(text("Reset", "a.b/x", None, false), "Reset a.b/x");
    }

    #[test]
    fn leaves_the_value_out_of_a_key_whose_reading_is_protected() {
        let secret = Value::Text("hunter2".into());
        assert_eq!(text("Change", "a.b/x", Some(&secret), true), "Change a.b/x");
    }

    #[test]
    fn cuts_a_long_reason_with_three_dots() {
        let long = Value::Text("é".repeat(300));
        let reason = text("Change", "a.b/x", Some(&long), false);
        assert!(reason.len() <= MAX);
        assert!(reason.ends_with("..."));
        assert!(reason.starts_with("Change a.b/x = é"));

        let exact = Value::Text("x".repeat(MAX - "Change a.b/x = ".len()));
        let reason = text("Change", "a.b/x", Some(&exact), false);
        assert_eq!(reason.len(), MAX);
        assert!(!reason.ends_with("..."));
    }
}
