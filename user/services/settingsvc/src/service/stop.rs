//! The stop of the service: when the service manager sends `TERM`, the
//! service exits at the next point where it waits, so that a change that it
//! is writing is finished and no other starts (MIKSPEC-0108.R19).
//!
//! A change is built and written without a wait in between, and the
//! executor has one thread, so this task runs only between two changes.
//! Exiting closes every connection, and a request that was not started is
//! not applied (MIKSPEC-0108.R16).

use mikros_rt::exec::Reactor;
use mikros_rt::sys;

/// The mask bit of `TERM`, signal 15.
const TERM: u64 = 1 << (15 - 1);
/// How often the task looks for a pending `TERM`, in nanoseconds.
const POLL: i64 = 100_000_000;

/// Makes `TERM` stay pending for the calling thread and every thread that
/// it creates afterwards, instead of ending the process.
pub fn hold_term() {
    // SAFETY: the call takes no pointers but `old`, which is null.
    unsafe { sys::signal_set_mask(0, TERM, std::ptr::null_mut()) };
}

/// Waits for `TERM`, then logs that the service stops and exits.
pub async fn wait(reactor: Reactor) {
    let mut info = [0u8; 64];
    // SAFETY: the pointer refers to room for the signal's information.
    while unsafe { sys::signal_wait(TERM, 0, info.as_mut_ptr()) } != mikros_rt::OK {
        let _ = reactor
            .sleep_until(mikros_rt::objects::now().saturating_add(POLL))
            .await;
    }

    mikros_rt::log!(Info, "settingsvc: stopping");
    // SAFETY: the call takes no pointers.
    unsafe { sys::process_exit(0) };
}
