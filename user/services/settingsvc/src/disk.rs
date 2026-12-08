//! The generations of the store in a folder (MIKSPEC-0108.R4,
//! MIKSPEC-0108.R5): `data.<n>` holds the whole store, a change is written
//! as a new generation and only then answered. The version of the catalog is
//! in the file `catalog.version` beside them (MIKSPEC-0108.R29).

use crate::codec::{self, Bad};
use crate::crc::crc32c;
use mikros_prefs::engine::{Persist, WriteError};
use mikros_prefs::store::Store;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// How many bad generations are kept, with the highest numbers.
const KEEP_BAD: usize = 4;
/// How many good generations are kept.
const KEEP: usize = 2;
/// The file of the version of the catalog, and the one that it is written
/// in first.
const VERSION_FILE: &str = "catalog.version";
const VERSION_TEMP: &str = "catalog.version.tmp";

/// Why a write failed, as the engine sees it.
fn write_error(error: &io::Error) -> WriteError {
    match error.kind() {
        io::ErrorKind::StorageFull
        | io::ErrorKind::QuotaExceeded
        | io::ErrorKind::ReadOnlyFilesystem => WriteError::NoSpace,
        _ => WriteError::Unavailable,
    }
}

impl Persist for Disk {
    fn write(&mut self, store: &Store) -> Result<(), WriteError> {
        Disk::write(self, store)
    }

    fn write_version(&mut self, version: u64) -> Result<(), WriteError> {
        Disk::write_version(self, version)
    }
}

/// The bytes of the file of `version`: the number, and the CRC-32C of it.
fn version_bytes(version: u64) -> [u8; 12] {
    let number = version.to_le_bytes();
    let mut bytes = [0u8; 12];
    bytes[..8].copy_from_slice(&number);
    bytes[8..].copy_from_slice(&crc32c(&number).to_le_bytes());
    bytes
}

/// The version that `bytes` hold, when they are a file of one whose
/// checksum verifies.
fn version_of(bytes: &[u8]) -> Option<u64> {
    let bytes: &[u8; 12] = bytes.try_into().ok()?;
    let (number, sum) = bytes.split_at(8);
    let sum = u32::from_le_bytes(sum.try_into().ok()?);
    (crc32c(number) == sum).then(|| u64::from_le_bytes(number.try_into().expect("eight bytes")))
}

/// What the start found, and what to log about it.
pub struct Recovered {
    pub disk: Disk,
    pub store: Store,
    /// The version of the catalog that the file holds, none when it is
    /// missing or its checksum fails (MIKSPEC-0108.R29).
    pub version: Option<u64>,
    /// Whether the folder held no generation, bad generation or version
    /// file once the temporary files were deleted, as a new or wiped folder
    /// does (MIKSPEC-0108.R29).
    pub fresh: bool,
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
    /// earlier run and reads the version of the catalog, and takes the
    /// generation with the highest number whose
    /// checksum verifies. A store that is empty, with a line to log, takes
    /// its place when none does.
    pub fn open(dir: &Path) -> io::Result<Recovered> {
        fs::create_dir_all(dir)?;
        let _ = fs::remove_file(dir.join(VERSION_TEMP));
        let version = fs::read(dir.join(VERSION_FILE))
            .ok()
            .and_then(|bytes| version_of(&bytes));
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

        // Before a generation that is not good is renamed to `.bad`.
        let fresh = data.is_empty() && bad.is_empty() && !dir.join(VERSION_FILE).exists();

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
            version,
            fresh,
            log,
        })
    }

    /// Writes the version of the catalog, which is durable when this
    /// returns (MIKSPEC-0108.R29).
    pub fn write_version(&mut self, version: u64) -> Result<(), WriteError> {
        let temp = self.dir.join(VERSION_TEMP);
        let last = self.dir.join(VERSION_FILE);

        let written = (|| {
            let mut file = File::create(&temp)?;
            file.write_all(&version_bytes(version))?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &last)?;
            File::open(&self.dir)?.sync_all()
        })();

        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(write_error(&error));
        }
        Ok(())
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
            return Err(write_error(&error));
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
    fn the_version_of_the_catalog_comes_back_and_is_none_when_missing() {
        let temp = Temp::new();
        let mut recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.version, None);

        recovered.disk.write_version(41).unwrap();
        recovered.disk.write_version(42).unwrap();
        assert_eq!(names(&temp.0), ["catalog.version"]);
        assert_eq!(Disk::open(&temp.0).unwrap().version, Some(42));
    }

    #[test]
    fn a_new_folder_and_one_with_only_temporary_files_are_fresh() {
        let temp = Temp::new();
        assert!(Disk::open(&temp.0).unwrap().fresh);

        fs::write(temp.0.join("data.4.tmp"), b"half").unwrap();
        fs::write(temp.0.join(VERSION_TEMP), b"half").unwrap();
        assert!(Disk::open(&temp.0).unwrap().fresh);
    }

    #[test]
    fn a_folder_with_a_generation_a_bad_one_or_a_version_file_is_not_fresh() {
        for file in ["data.1", "data.2.bad", VERSION_FILE] {
            let temp = Temp::new();
            fs::create_dir_all(&temp.0).unwrap();
            // Whatever the file holds, even what does not verify.
            fs::write(temp.0.join(file), b"garbage that is long enough").unwrap();
            assert!(!Disk::open(&temp.0).unwrap().fresh, "{file}");
        }
    }

    #[test]
    fn a_folder_that_was_fresh_is_not_once_a_version_is_written() {
        let temp = Temp::new();
        let mut recovered = Disk::open(&temp.0).unwrap();
        assert!(recovered.fresh);
        recovered.disk.write_version(1).unwrap();
        assert!(!Disk::open(&temp.0).unwrap().fresh);
    }

    #[test]
    fn a_version_whose_checksum_fails_is_none() {
        let temp = Temp::new();
        let mut disk = Disk::open(&temp.0).unwrap().disk;
        disk.write_version(7).unwrap();

        let path = temp.0.join(VERSION_FILE);
        for at in 0..12 {
            let mut bytes = fs::read(&path).unwrap();
            bytes[at] ^= 0x01;
            fs::write(&path, bytes).unwrap();
            assert_eq!(Disk::open(&temp.0).unwrap().version, None, "byte {at}");
            disk.write_version(7).unwrap();
        }
        fs::write(&path, b"short").unwrap();
        assert_eq!(Disk::open(&temp.0).unwrap().version, None);
    }

    #[test]
    fn deletes_the_temporary_file_of_a_version_that_an_earlier_run_left() {
        let temp = Temp::new();
        let mut disk = Disk::open(&temp.0).unwrap().disk;
        disk.write_version(3).unwrap();
        fs::write(temp.0.join(VERSION_TEMP), b"half").unwrap();

        let recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.version, Some(3));
        assert_eq!(names(&temp.0), ["catalog.version"]);
    }

    #[test]
    fn recovering_an_older_generation_or_an_empty_store_does_not_change_the_version() {
        let temp = Temp::new();
        let mut disk = Disk::open(&temp.0).unwrap().disk;
        disk.write(&store(1)).unwrap();
        disk.write_version(99).unwrap();
        fs::write(temp.0.join("data.1"), b"garbage that is long enough").unwrap();

        let recovered = Disk::open(&temp.0).unwrap();
        assert_eq!(recovered.store, Store::default());
        assert_eq!(recovered.version, Some(99));
    }

    #[test]
    fn a_failure_is_no_space_or_unavailable() {
        use io::ErrorKind::*;
        let kind = |k| write_error(&io::Error::from(k));
        assert_eq!(kind(StorageFull), WriteError::NoSpace);
        assert_eq!(kind(ReadOnlyFilesystem), WriteError::NoSpace);
        assert_eq!(kind(NotFound), WriteError::Unavailable);
        assert_eq!(kind(PermissionDenied), WriteError::Unavailable);
    }
}
