//! The version of the catalog that a start takes when the file of the
//! version does not verify (MIKSPEC-0108.R29): the time when the clock gives
//! one, else 1 for a state folder that is new or wiped, else a random number.

/// 1 January 2020 UTC in milliseconds since 1970: a clock that gives a time
/// at or before it is not read.
const CLOCK_AFTER_MS: u64 = 1_577_836_800_000;
/// The range of the random version: from 4294967296 to
/// 9223372036854775807.
const RANDOM_FROM: u64 = 1 << 32;
const RANDOM_TO: u64 = (1 << 63) - 1;

/// The number in the range of the random version that the eight random
/// bytes `random` map to.
pub fn random_version(random: u64) -> u64 {
    RANDOM_FROM + random % (RANDOM_TO - RANDOM_FROM + 1)
}

/// The version of a start whose file did not verify: the time in
/// milliseconds when the clock was read and gave a time after 2020, else 1
/// when the state folder is `fresh` (it held no generation, bad generation or
/// version file), else `random`, which is a number of the random range.
pub fn without_file(clock_ms: Option<u64>, fresh: bool, random: u64) -> u64 {
    match clock_ms.filter(|ms| *ms > CLOCK_AFTER_MS) {
        Some(ms) => ms,
        None if fresh => 1,
        None => random,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_random_numbers_stay_in_the_range() {
        assert_eq!(random_version(0), 4_294_967_296);
        assert_eq!(random_version(RANDOM_TO - RANDOM_FROM), RANDOM_TO);
        assert_eq!(random_version(RANDOM_TO - RANDOM_FROM + 1), RANDOM_FROM);
        let largest = random_version(u64::MAX);
        assert!((RANDOM_FROM..=RANDOM_TO).contains(&largest));
        for random in [1, 12345, 1 << 40, 1 << 63, u64::MAX - 1] {
            let version = random_version(random);
            assert!((RANDOM_FROM..=RANDOM_TO).contains(&version), "{random}");
        }
    }

    #[test]
    fn a_clock_after_2020_gives_the_version_whatever_the_folder_is() {
        let now = 1_800_000_000_000;
        assert_eq!(without_file(Some(now), true, 7), now);
        assert_eq!(without_file(Some(now), false, 7), now);
    }

    #[test]
    fn a_clock_that_is_not_read_or_gives_2020_or_earlier_is_one_for_a_new_folder() {
        assert_eq!(without_file(None, true, 7), 1);
        assert_eq!(without_file(Some(CLOCK_AFTER_MS), true, 7), 1);
        assert_eq!(without_file(Some(5), true, 7), 1);
    }

    #[test]
    fn a_clock_that_is_not_read_is_a_random_number_for_a_folder_that_had_files() {
        let random = random_version(99);
        assert_eq!(without_file(None, false, random), random);
        assert_eq!(without_file(Some(CLOCK_AFTER_MS), false, random), random);
        assert_eq!(
            without_file(Some(CLOCK_AFTER_MS + 1), false, random),
            CLOCK_AFTER_MS + 1
        );
    }
}
