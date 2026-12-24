//! Timelines: values that only grow, and the threads waiting for them.

use crate::object::budget::Budget;
use crate::object::{Header, Object, ObjectType};
use crate::process::Process;
use crate::sched::{self, Thread};
use crate::status::Error;
use crate::sync::SpinLock;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

const SHARDS: usize = 64;

fn shard(mut x: u64) -> usize {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((x ^ (x >> 31)) as usize) & (SHARDS - 1)
}

pub struct Timeline {
    header: Header,
    budget: Arc<Budget>,
    value: AtomicU64,
}

/// A thread in `timeline_wait`: the timeline's object ID and the value.
struct Waiter {
    koid: u64,
    value: u64,
    thread: Arc<Thread>,
}

static WAITERS: [SpinLock<Vec<Waiter>>; SHARDS] =
    [const { SpinLock::new(crate::lock_order::TIMELINE_WAITERS, Vec::new()) }; SHARDS];

/// The kernel memory charged to the waiting process for the length of a
/// wait: its place in `WAITERS` and that place's share of the storage.
const WAITER_COST: u64 = 2 * size_of::<Waiter>() as u64;

impl Timeline {
    const COST: u64 = size_of::<Timeline>() as u64;

    /// A timeline at `initial`, charged to `budget`.
    pub fn new(budget: &Arc<Budget>, initial: u64) -> Result<Arc<Timeline>, Error> {
        budget.charge_kernel(Self::COST)?;
        crate::fallible::try_arc(Timeline {
            header: Header::new(ObjectType::Timeline),
            budget: budget.clone(),
            value: AtomicU64::new(initial),
        })
    }

    pub fn value(&self) -> u64 {
        self.value.load(Ordering::Acquire)
    }

    /// Raises the value to `value`, waking the waits it reaches, or fails
    /// with `InvalidArgs` when `value` is lower.
    pub fn signal(&self, value: u64) -> Result<(), Error> {
        self.value
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                (value >= cur).then_some(value)
            })
            .map_err(|_| Error::InvalidArgs)?;
        let koid = self.header.koid();
        for w in WAITERS[shard(koid)].lock().iter() {
            if w.koid == koid && w.value <= value {
                sched::wake_sleeper(&w.thread);
            }
        }
        let current = self.value().max(value);
        crate::port::timeline_raised(koid, current);
        Ok(())
    }

    /// Blocks the running thread until the value is at least `value`, as
    /// `timeline_wait` does.
    pub fn wait(
        &self,
        process: &Process,
        value: u64,
        deadline: i64,
        closed: impl Fn() -> bool,
    ) -> Result<(), Error> {
        let thread = sched::current().ok_or(Error::BadState)?;
        let koid = self.header.koid();
        let _charge = process.budget().hold_kernel(WAITER_COST)?;
        {
            let mut waiters = WAITERS[shard(koid)].lock();
            waiters.try_reserve(1).map_err(|_| Error::NoMemory)?;
            waiters.push(Waiter {
                koid,
                value,
                thread: thread.clone(),
            });
        }

        let result = loop {
            if closed() {
                break Err(Error::Canceled);
            }
            if self.value() >= value {
                break Ok(());
            }
            if crate::signal::interrupted(&thread, process) || thread.leave_wait_to_suspend() {
                break Err(Error::Interrupted);
            }
            if thread.state() == sched::DEAD || deadline <= crate::arch::monotonic_now() {
                break Err(Error::TimedOut);
            }
            if let Err(e) = sched::wait_for_signals(&thread, deadline) {
                break Err(e);
            }
        };
        WAITERS[shard(koid)]
            .lock()
            .retain(|w| !(w.koid == koid && Arc::ptr_eq(&w.thread, &thread)));
        result
    }
}

impl Drop for Timeline {
    fn drop(&mut self) {
        self.budget.release_kernel(Self::COST);
    }
}

impl Object for Timeline {
    fn header(&self) -> &Header {
        &self.header
    }
}
