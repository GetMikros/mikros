//! The messages that programs write to the serial output and that a system
//! test of the host waits for (MIKSPEC-0023.R69): `msh: ready K`,
//! `msh: line K L` and `msh: foreground K` of an interactive msh
//! (MIKSPEC-0084.R73) and `console: authorization N shown: <action>` and
//! `console: authorization N ended` of the console (MIKSPEC-0067.R25). A line
//! of the output is `[seconds.microseconds] L p<id>: <message>`, whose
//! origin is the log service's for every writer, so a marker is the whole
//! message after the origin, a colon and a space, from its first byte.

/// A message that a test waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    /// A message that is exactly this.
    Exact(String),
    /// A message that begins with this, as `console: authorization N
    /// shown: ` does before the action.
    Prefix(String),
    /// `msh: line K L` for line number `k`, with the length `bytes` when
    /// the test knows it.
    Line { k: u32, bytes: Option<usize> },
}

impl Marker {
    pub fn ready(k: u32) -> Marker {
        Marker::Exact(format!("msh: ready {k}"))
    }

    pub fn foreground(k: u32) -> Marker {
        Marker::Exact(format!("msh: foreground {k}"))
    }

    pub fn shown(n: u32) -> Marker {
        Marker::Prefix(format!("console: authorization {n} shown: "))
    }

    pub fn ended(n: u32) -> Marker {
        Marker::Exact(format!("console: authorization {n} ended"))
    }

    /// Whether `message` is this marker.
    fn is(&self, message: &str) -> bool {
        match self {
            Marker::Exact(text) => message == text,
            Marker::Prefix(text) => message.starts_with(text.as_str()),
            Marker::Line { k, bytes } => {
                let Some(rest) = message.strip_prefix(&format!("msh: line {k} ")) else {
                    return false;
                };
                match bytes {
                    Some(bytes) => rest == bytes.to_string(),
                    None => !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()),
                }
            }
        }
    }

    /// What the marker looks like, for the message of a failure.
    pub fn describe(&self) -> String {
        match self {
            Marker::Exact(text) => text.clone(),
            Marker::Prefix(text) => format!("{text}..."),
            Marker::Line { k, bytes: Some(b) } => format!("msh: line {k} {b}"),
            Marker::Line { k, bytes: None } => format!("msh: line {k} ..."),
        }
    }
}

/// The message of a line of the serial output, after its origin.
fn message(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('[')?;
    let (_, rest) = rest.split_once("] ")?;
    let (_level, rest) = rest.split_once(' ')?;
    let (origin, message) = rest.split_once(": ")?;
    (!origin.is_empty() && !origin.contains(' ')).then_some(message)
}

/// Whether the serial output `serial` holds the marker. A `selftest:` or
/// `KERNEL PANIC:` message is never one.
pub fn holds(serial: &str, marker: &Marker) -> bool {
    serial
        .lines()
        .filter_map(message)
        .filter(|m| !m.starts_with("selftest:") && !m.starts_with("KERNEL PANIC:"))
        .any(|m| marker.is(m))
}

/// Whether the serial output holds a kernel panic report.
pub fn panicked(serial: &str) -> bool {
    serial.lines().any(|l| l.contains("KERNEL PANIC:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERIAL: &str = "\
[1.000001] I p64: sessionmgr: started the console as pid 31
[20.5] I p1133: msh: ready 0
[21.0] I p1133: msh: line 1 3
[21.1] I p1133: msh: foreground 1
[25.0] I p31: console: authorization 2 shown: admin.power.control
[26.0] I p31: console: authorization 2 ended
[27.0] I p1133: selftest: PASS msh: ready 9
[28.0] E p1133: nonsense without a message
";

    #[test]
    fn a_marker_is_the_whole_message_after_the_origin() {
        assert!(holds(SERIAL, &Marker::ready(0)));
        assert!(!holds(SERIAL, &Marker::ready(1)));
        assert!(holds(SERIAL, &Marker::foreground(1)));
        assert!(holds(SERIAL, &Marker::ended(2)));
        assert!(!holds(SERIAL, &Marker::ended(1)));
        assert!(holds(SERIAL, &Marker::shown(2)));
        assert!(!holds(SERIAL, &Marker::shown(3)));
    }

    #[test]
    fn a_line_has_its_number_and_perhaps_its_length() {
        assert!(holds(SERIAL, &Marker::Line { k: 1, bytes: None }));
        assert!(holds(
            SERIAL,
            &Marker::Line {
                k: 1,
                bytes: Some(3)
            }
        ));
        assert!(!holds(
            SERIAL,
            &Marker::Line {
                k: 1,
                bytes: Some(4)
            }
        ));
        assert!(!holds(SERIAL, &Marker::Line { k: 2, bytes: None }));
    }

    #[test]
    fn text_inside_another_message_is_no_marker() {
        // The `selftest:` line holds the text of a marker, which is none.
        assert!(!holds(SERIAL, &Marker::ready(9)));
        let embedded = "[1.0] I p1: log: msh: ready 5\n[2.0] I p1: x msh: ready 6\n";
        assert!(!holds(embedded, &Marker::ready(5)));
        assert!(!holds(embedded, &Marker::ready(6)));
    }

    #[test]
    fn a_panic_report_is_found() {
        assert!(!panicked(SERIAL));
        assert!(panicked("[3.0] KERNEL PANIC: something\n"));
    }
}
