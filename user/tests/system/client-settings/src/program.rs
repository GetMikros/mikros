//! The checks of the system test.

use mikros_settings::{Defaults, Error, Origin, Reply, Settings, Value, remote};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The app that the test opens.
const APP: &str = "client-settings";
const WAIT: Duration = Duration::from_secs(5);

type Log = Arc<Mutex<Vec<(Value, Origin)>>>;

/// Waits until `done` holds, for at most `WAIT`.
fn eventually(done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    done()
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

/// Fails with `step` unless `condition` holds.
fn check(condition: bool, step: u8) -> Result<(), u8> {
    condition.then_some(()).ok_or(step)
}

/// Waits for the answer to a change. A failure says how long the wait was
/// and why it failed, and ends with `step` when the wait ran out and with
/// `step` plus 100 when the service answered with an error.
fn acknowledged(reply: Reply, step: u8) -> Result<(), u8> {
    let started = Instant::now();
    let Err(error) = reply.wait_timeout(WAIT) else {
        return Ok(());
    };

    let waited = started.elapsed();
    eprintln!("client-settings: step {step} failed after {waited:?}: {error:?}");
    Err(if error == Error::Unavailable {
        step
    } else {
        step + 100
    })
}

fn run() -> Result<(), u8> {
    let settings = remote::open(APP, Defaults::none()).map_err(|_| 1)?;
    check(settings.connected(), 2)?;
    check(settings.value("note").is_none(), 3)?;

    let log: Log = Arc::default();
    let seen = log.clone();
    let _listener = settings.on_change("note", move |v, o| {
        seen.lock().unwrap().push((v.clone(), o))
    });

    // A change is stored, and heard of with the origin of its own handle.
    let set = settings.set(&[("note", text("hello"))]);
    acknowledged(set, 4)?;
    check(
        eventually(|| settings.value("note") == Some(text("hello"))),
        5,
    )?;
    check(
        eventually(|| {
            log.lock()
                .unwrap()
                .contains(&(text("hello"), Origin::SelfMade))
        }),
        6,
    )?;

    // A second handle of the app shares the connection and hears of it.
    let second: Settings = remote::open(APP, Defaults::none()).map_err(|_| 7)?;
    check(
        second.connected() && second.value("note") == Some(text("hello")),
        8,
    )?;
    acknowledged(second.set(&[("note", text("again"))]), 9)?;
    check(
        eventually(|| settings.value("note") == Some(text("again"))),
        10,
    )?;

    // A reset takes the key away from an app that has no schema.
    acknowledged(settings.reset(&["note"]), 11)?;
    check(eventually(|| settings.value("note").is_none()), 12)?;

    // A transient change is stored without a durable write.
    check(settings.transient(&[("live", text("now"))]).is_ok(), 13)?;
    check(
        eventually(|| settings.value("live") == Some(text("now"))),
        14,
    )?;
    let reset = settings.reset(&["live"]);
    acknowledged(reset, 15)?;
    check(eventually(|| settings.value("live").is_none()), 16)?;
    Ok(())
}

pub fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(step) => ExitCode::from(step),
    }
}
