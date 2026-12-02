//! The generations of the store in a folder (MIKSPEC-0108.R4,
//! MIKSPEC-0108.R5): `data.<n>` holds the whole store, a change is written
//! as a new generation and only then answered.

use crate::codec::{self, Bad};
use crate::store::Store;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// How many bad generations are kept, with the highest numbers.
const KEEP_BAD: usize = 4;
/// How many good generations are kept.
const KEEP: usize = 2;

/// Why a generation could not be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The file system is full or read-only.
    NoSpace,
    /// The file system cannot be reached, or failed in another way.
    Unavailable,
}

impl From<&io::Error> for WriteError {
    fn from(error: &io::Error) -> WriteError {
        match error.kind() {
            io::ErrorKind::StorageFull
            | io::ErrorKind::QuotaExceeded
            | io::ErrorKind::ReadOnlyFilesystem => WriteError::NoSpace,
            _ => WriteError::Unavailable,
        }
    }
}

/// What the start found, and what to log about it.
pub struct Recovered {
    pub disk: Disk,
    pub store: Store,
    /// The lines to log (MIKSPEC-0108.R5).
    pub log: Vec<String>,
}

/// The folder of the generations.
pub struct Disk {
    dir: PathBuf,
    /// The number of the next generation.
    next: u64,
}

/// What a name in the folder is.
#[derive(Debug, PartialEq, Eq)]
enum Name {
    Data(u64),
    Bad(u64),
    Temp,
}

fn classify(name: &str) -> Option<Name> {
    let rest = name.strip_prefix("data.")?;
    if let Some(number) = rest.strip_suffix(".tmp") {
        return number.parse::<u64>().ok().map(|_| Name::Temp);
    }
    if let Some(number) = rest.strip_suffix(".bad") {
        return number.parse().ok().map(Name::Bad);
    }
    rest.parse().ok().map(Name::Data)
}

impl Disk {
    /// Starts on the folder `dir`: deletes the temporary files of an
    /// earlier run, and takes the generation with the highest number whose
    /// checksum verifies. A store that is empty, with a line to log, takes
    /// its place when none does.
    pub fn open(dir: &Path) -> io::Result<Recovered> {
        fs::create_dir_all(dir)?;
        let mut data = Vec::new();
        let mut bad = Vec::new();
        let mut log = Vec::new();

        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            match classify(&name) {
                Some(Name::Temp) => {
                    let _ = fs::remove_file(dir.join(&name));
                }
                Some(Name::Data(n)) => data.push(n),
                Some(Name::Bad(n)) => bad.push(n),
                None => {}
            }
        }
        data.sort_unstable_by(|a, b| b.cmp(a));

        let next = data.iter().chain(&bad).max().map_or(1, |n| n + 1);
        let mut store = None;

        for &n in &data {
            let path = dir.join(format!("data.{n}"));
            match fs::read(&path)
                .map_err(|_| Bad::Content)
                .and_then(|b| codec::decode(&b))
            {
                Ok(found) => {
                    store = Some(found);
                    break;
                }
                Err(reason) => {
                    log.push(format!("generation data.{n} is bad: {reason:?}"));
                    let bad_path = dir.join(format!("data.{n}.bad"));
                    if fs::rename(&path, &bad_path).is_ok() {
                        bad.push(n);
                    }
                }
            }
        }

        bad.sort_unstable_by(|a, b| b.cmp(a));
        for n in bad.iter().skip(KEEP_BAD) {
            let _ = fs::remove_file(dir.join(format!("data.{n}.bad")));
        }

        let store = store.unwrap_or_else(|| {
            log.push("no generation of the store verifies: starting empty".into());
            Store::default()
        });
        Ok(Recovered {
            disk: Disk {
                dir: dir.to_path_buf(),
                next,
            },
            store,
            log,
        })
    }

    /// Writes `store` as a new generation, which is durable when this
    /// returns, and deletes the generations older than the two newest.
    pub fn write(&mut self, store: &Store) -> Result<(), WriteError> {
        let n = self.next;
        let temp = self.dir.join(format!("data.{n}.tmp"));
        let last = self.dir.join(format!("data.{n}"));

        let written = (|| {
            let mut file = File::create(&temp)?;
            file.write_all(&codec::encode(store))?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &last)?;
            File::open(&self.dir)?.sync_all()
        })();

        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(WriteError::from(&error));
        }
        self.next = n + 1;
        self.prune();
        Ok(())
    }

    /// Deletes the generations but the two newest, which a new generation
    /// that is durable allows.
    fn prune(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut data: Vec<u64> = entries
            .flatten()
            .filter_map(|e| match classify(&e.file_name().to_string_lossy()) {
                Some(Name::Data(n)) => Some(n),
                _ => None,
            })
            .collect();
        data.sort_unstable_by(|a, b| b.cmp(a));

        for n in data.iter().skip(KEEP) {
            let _ = fs::remove_file(self.dir.join(format!("data.{n}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mikros_schema::Value;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A folder of its own that is removed when the test ends.
    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Temp {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("settingsvc-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn store(n: i64) -> Store {
        let mut store = Store::default();
        store.system.insert("a/x".into(), Value::Int(n));
        store
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn starts_empty_in_a_new_folder() {
        let temp = Temp::new();
        let recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.store, Store::default());
        assert_eq!(recovered.log.len(), 1);
    }

    #[test]
    fn a_written_generation_comes_back() {
        let temp = Temp::new();
        let mut disk = Disk::open(&temp.0).unwrap().disk;
        disk.write(&store(1)).unwrap();
        disk.write(&store(2)).unwrap();
        disk.write(&store(3)).unwrap();

        // Only the two newest are kept.
        assert_eq!(names(&temp.0), ["data.2", "data.3"]);
        let recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.store, store(3));
        assert!(recovered.log.is_empty());
    }

    #[test]
    fn deletes_what_an_earlier_run_left_half_written() {
        let temp = Temp::new();
        let mut disk = Disk::open(&temp.0).unwrap().disk;
        disk.write(&store(1)).unwrap();
        fs::write(temp.0.join("data.2.tmp"), b"half").unwrap();

        let recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.store, store(1));
        assert_eq!(names(&temp.0), ["data.1"]);
    }

    #[test]
    fn falls_back_to_the_newest_generation_that_verifies() {
        let temp = Temp::new();
        let mut disk = Disk::open(&temp.0).unwrap().disk;
        disk.write(&store(1)).unwrap();
        disk.write(&store(2)).unwrap();
        let mut bytes = fs::read(temp.0.join("data.2")).unwrap();
        bytes[10] ^= 0xFF;
        fs::write(temp.0.join("data.2"), bytes).unwrap();

        let mut recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.store, store(1));
        assert_eq!(recovered.log.len(), 1);
        assert!(recovered.log[0].contains("data.2"));
        assert_eq!(names(&temp.0), ["data.1", "data.2.bad"]);

        // The next generation is above the bad one.
        recovered.disk.write(&store(9)).unwrap();
        assert_eq!(names(&temp.0), ["data.1", "data.2.bad", "data.3"]);
    }

    #[test]
    fn starts_empty_when_no_generation_verifies() {
        let temp = Temp::new();
        fs::create_dir_all(&temp.0).unwrap();
        fs::write(temp.0.join("data.5"), b"garbage that is long enough").unwrap();

        let recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.store, Store::default());
        assert_eq!(recovered.log.len(), 2);
        assert_eq!(names(&temp.0), ["data.5.bad"]);
    }

    #[test]
    fn keeps_the_four_bad_generations_with_the_highest_numbers() {
        let temp = Temp::new();
        fs::create_dir_all(&temp.0).unwrap();
        for n in 1..=6 {
            fs::write(temp.0.join(format!("data.{n}.bad")), b"x").unwrap();
        }
        Disk::open(&temp.0).unwrap();
        assert_eq!(
            names(&temp.0),
            ["data.3.bad", "data.4.bad", "data.5.bad", "data.6.bad"]
        );
    }

    #[test]
    fn a_failure_is_no_space_or_unavailable() {
        use io::ErrorKind::*;
        let kind = |k| WriteError::from(&io::Error::from(k));
        assert_eq!(kind(StorageFull), WriteError::NoSpace);
        assert_eq!(kind(ReadOnlyFilesystem), WriteError::NoSpace);
        assert_eq!(kind(NotFound), WriteError::Unavailable);
        assert_eq!(kind(PermissionDenied), WriteError::Unavailable);
    }
}
