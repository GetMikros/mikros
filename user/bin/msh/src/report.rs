//! The records that an interactive msh writes about its progress while the
//! environment variable `MSH_REPORT` is set (MIKSPEC-0084.R73): the texts
//! and the count, which do not depend on the system. No record holds any
//! byte that the user typed, the name of a command, a path or an argument.

/// The count of the lines that were reported, from which the texts of the
/// records are made.
#[derive(Debug, Default)]
pub struct Reporter {
    reported: u32,
}

impl Reporter {
    pub const fn new() -> Reporter {
        Reporter { reported: 0 }
    }

    /// The record for the start of a wait for a line.
    pub fn ready(&self) -> String {
        format!("msh: ready {}", self.reported)
    }

    /// The record for the line `line`, as msh takes it to run it and
    /// without the byte that ends it, when it is one that is reported: it
    /// has a byte other than a space and a tab. The line counts then.
    pub fn accept(&mut self, line: &str) -> Option<String> {
        if line.bytes().all(|b| b == b' ' || b == b'\t') {
            return None;
        }
        self.reported += 1;
        Some(format!("msh: line {} {}", self.reported, line.len()))
    }

    /// The record for a job that becomes the foreground job.
    pub fn foreground(&self) -> String {
        format!("msh: foreground {}", self.reported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_is_the_lines_that_were_reported() {
        let mut reporter = Reporter::new();
        assert_eq!(reporter.ready(), "msh: ready 0");

        assert_eq!(reporter.accept("yes").as_deref(), Some("msh: line 1 3"));
        assert_eq!(reporter.foreground(), "msh: foreground 1");
        assert_eq!(reporter.ready(), "msh: ready 1");

        assert_eq!(reporter.accept("a  b").as_deref(), Some("msh: line 2 4"));
        assert_eq!(reporter.foreground(), "msh: foreground 2");
    }

    #[test]
    fn a_line_of_spaces_and_tabs_is_not_reported_and_does_not_count() {
        let mut reporter = Reporter::new();
        assert_eq!(reporter.accept(""), None);
        assert_eq!(reporter.accept(" \t  "), None);
        assert_eq!(reporter.ready(), "msh: ready 0");
        assert!(reporter.accept(" x").is_some());
        assert_eq!(reporter.ready(), "msh: ready 1");
    }

    #[test]
    fn the_length_is_in_bytes_and_the_text_is_not_in_a_record() {
        let mut reporter = Reporter::new();
        let record = reporter.accept("é secret").unwrap();
        assert_eq!(record, "msh: line 1 9");
        assert!(!record.contains("secret"));
    }
}
