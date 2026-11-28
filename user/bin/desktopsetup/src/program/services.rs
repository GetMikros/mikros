//! The services that the setup calls: the accounts service for the first
//! user, the time service for the time zone, and the files of
//! `/system/config`. The calls run on a thread of their own, as creating a
//! user takes seconds.

use crate::{keyboard_file, model};
use mikros_command::Directory;
use mikros_rt::interfaces::mikros::base::Status;
use mikros_rt::interfaces::mikros::session::{AccountsClient, UserKind};
use mikros_rt::interfaces::mikros::time::ClockClient;

const ACCOUNTS: &str = "mikros.session.Accounts";
const CLOCK: &str = "mikros.time.Clock";
const HOSTNAME: &str = "/system/config/hostname";
const FOREVER: i64 = i64::MAX;

fn directory() -> Result<Directory, String> {
    Directory::new(std::os::mikros::directory().as_raw_handle())
        .ok_or_else(|| "cannot reach the service directory".to_owned())
}

/// Whether a user account exists, from the accounts service
/// (MIKSPEC-0056.R3).
pub fn user_exists() -> Result<bool, String> {
    let accounts = AccountsClient::new(directory()?.connect(ACCOUNTS)?);
    match accounts.list_users(0, FOREVER) {
        Ok(listed) => Ok(!listed.users.is_empty()),
        Err(error) => Err(format!("the accounts service gave no list: {error:?}")),
    }
}

/// The name of the system's time zone, or none.
pub fn zone() -> Option<String> {
    let clock = ClockClient::new(directory().ok()?.connect(CLOCK).ok()?);
    clock.get_timezone(FOREVER).ok().map(|r| r.name)
}

/// What a step writes or calls, once the person confirmed it.
pub enum Action {
    Keyboard {
        layout: String,
        variant: String,
    },
    Zone(String),
    Host(String),
    User {
        name: String,
        full_name: String,
        password: String,
    },
}

/// Does `action`; the line to show when it fails.
pub fn perform(action: Action) -> Result<(), String> {
    match action {
        Action::Keyboard { layout, variant } => {
            // A file that exists and cannot be read is not overwritten, which
            // would drop its other keys.
            let before = match std::fs::read_to_string(keyboard_file::PATH) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(format!("The keyboard file could not be read: {e}.")),
            };
            let after = keyboard_file::with_layout(&before, &layout, &variant);
            std::fs::write(keyboard_file::PATH, after)
                .map_err(|e| format!("The keyboard layout could not be written: {e}."))
        }
        Action::Zone(name) => {
            let clock = ClockClient::new(
                directory()
                    .and_then(|d| d.connect(CLOCK))
                    .map_err(|e| format!("The time service cannot be reached: {e}."))?,
            );
            match clock.set_timezone(name, FOREVER) {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(status)) => Err(format!("The time zone could not be set: {status:?}.")),
                Err(error) => Err(format!("The time service did not answer: {error:?}.")),
            }
        }
        Action::Host(name) => {
            if !model::valid_host(&name) {
                return Err("This is not a name that a computer may have.".to_owned());
            }
            std::fs::write(HOSTNAME, format!("{name}\n"))
                .map_err(|e| format!("The computer's name could not be written: {e}."))
        }
        Action::User {
            name,
            full_name,
            password,
        } => {
            let accounts = AccountsClient::new(
                directory()
                    .and_then(|d| d.connect(ACCOUNTS))
                    .map_err(|e| format!("The accounts service cannot be reached: {e}."))?,
            );
            match accounts.create_user(name.clone(), full_name, UserKind::Admin, password, FOREVER)
            {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(Status::AlreadyExists)) => {
                    Err(format!("The name {name} is taken. Choose another."))
                }
                Ok(Err(Status::AccessDenied)) => {
                    Err("An account exists already, so no user can be created here.".to_owned())
                }
                Ok(Err(status)) => Err(format!("The user could not be created: {status:?}.")),
                Err(error) => Err(format!("The accounts service did not answer: {error:?}.")),
            }
        }
    }
}
