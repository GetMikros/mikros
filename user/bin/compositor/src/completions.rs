//! The commits that the display has shown and nobody has asked for yet.

/// Commit IDs, each at most once.
///
/// One commit is made and awaited at a time, so before a commit is made
/// every ID held is of a commit that nobody waits for any more, and
/// `clear` forgets them. Nothing is dropped while a commit waits.
#[derive(Default)]
pub struct Completions {
    ids: Vec<u64>,
}

impl Completions {
    /// Records that the display showed commit `id`. A second report of the
    /// same commit changes nothing.
    pub fn add(&mut self, id: u64) {
        if !self.ids.contains(&id) {
            self.ids.push(id);
        }
    }

    /// Whether the display showed commit `id`, which is then forgotten.
    pub fn take(&mut self, id: u64) -> bool {
        match self.ids.iter().position(|&c| c == id) {
            Some(at) => {
                self.ids.swap_remove(at);
                true
            }
            None => false,
        }
    }

    /// Forgets every completion held.
    pub fn clear(&mut self) {
        self.ids.clear();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.ids.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completion_is_taken_once() {
        let mut completions = Completions::default();
        completions.add(7);

        assert!(completions.take(7));
        assert!(!completions.take(7));
    }

    #[test]
    fn a_commit_that_was_not_shown_is_not_taken() {
        let mut completions = Completions::default();
        completions.add(7);

        assert!(!completions.take(8));
        assert!(completions.take(7));
    }

    #[test]
    fn a_report_that_comes_twice_leaves_nothing_behind() {
        let mut completions = Completions::default();
        completions.add(7);
        completions.add(7);

        assert!(completions.take(7));
        assert_eq!(completions.len(), 0);
    }

    #[test]
    fn completions_of_commits_nobody_waits_for_are_forgotten_by_clear() {
        let mut completions = Completions::default();
        for id in 0..1000 {
            completions.add(id);
        }
        completions.clear();

        assert_eq!(completions.len(), 0);
        assert!(!completions.take(999));
    }

    #[test]
    fn a_completion_that_came_before_the_wait_is_found_among_many() {
        let mut completions = Completions::default();
        completions.add(5);
        for id in 100..1000 {
            completions.add(id);
        }

        assert!(completions.take(5));
        assert!(completions.take(999));
    }

    #[test]
    fn a_commit_made_after_clear_finds_only_its_own_completion() {
        let mut completions = Completions::default();
        completions.add(1);
        completions.clear();
        completions.add(2);

        assert!(!completions.take(1));
        assert!(completions.take(2));
    }
}
