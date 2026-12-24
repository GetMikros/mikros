//! Budgets: limits on the kernel memory and pages of groups of processes.

use super::{Header, Object, ObjectType, signals};
use crate::status::Error;
use crate::sync::SpinLock;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The limit or threshold that is never reached.
pub const UNLIMITED: u64 = u64::MAX;

/// The topic of the budget information record.
pub const INFO_BUDGET: u32 = 6;
/// The size of the budget information record.
pub const INFO_BUDGET_SIZE: usize = 0x38;

/// Serializes every change to usage, limits and thresholds, so that a
/// charge sees the usage of each budget on its path as it is, without
/// parts of other charges that are about to be undone.
static ACCOUNTS: SpinLock<()> = SpinLock::new(crate::lock_order::BUDGET_ACCOUNTS, ());

/// One kind of usage. The fields change only under `ACCOUNTS`; they are
/// atomic so that they can be read without it.
struct Account {
    limit: AtomicU64,
    used: AtomicU64,
    threshold: AtomicU64,
}

impl Account {
    fn new(limit: u64) -> Account {
        Account {
            limit: AtomicU64::new(limit),
            used: AtomicU64::new(0),
            threshold: AtomicU64::new(UNLIMITED),
        }
    }

    fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    fn fits(&self, amount: u64) -> bool {
        let limit = self.limit.load(Ordering::Relaxed);
        self.used()
            .checked_add(amount)
            .is_some_and(|total| total <= limit)
    }

    fn over_threshold(&self) -> bool {
        self.used() >= self.threshold.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Kernel,
    Pages,
}

/// Maximum nesting depth of child budgets (bounds ancestor walks under the
/// global `ACCOUNTS` lock).
pub const MAX_DEPTH: u32 = 32;

pub struct Budget {
    header: Header,
    parent: Option<Arc<Budget>>,
    depth: u32,
    kernel: Account,
    pages: Account,
    process_count: AtomicU32,
    /// The budget charged `BUDGET_COST` for this one.
    charged: Option<Arc<Budget>>,
    /// The next budget waiting to be destroyed, while this one waits in
    /// the list kept by `Drop`.
    pending: Option<Arc<Budget>>,
}

/// The kernel memory charged for a budget created by a system call.
pub const BUDGET_COST: u64 = size_of::<Budget>() as u64;

impl Budget {
    /// The root budget, with no limits.
    pub fn root() -> Arc<Budget> {
        Arc::new(Budget::with(None, 0, UNLIMITED, UNLIMITED))
    }

    /// A child budget of `parent` with the given limits and no usage. The
    /// child keeps its parent alive. When `charge` is given, `BUDGET_COST`
    /// is charged to it, and released when the child is dropped.
    pub fn child(
        parent: &Arc<Budget>,
        kernel_limit: u64,
        page_limit: u64,
        charge: Option<&Arc<Budget>>,
    ) -> Result<Arc<Budget>, Error> {
        if parent.depth >= MAX_DEPTH {
            return Err(Error::NoResources);
        }
        if let Some(charge) = charge {
            charge.charge_kernel(BUDGET_COST)?;
        }
        let mut child = Budget::with(
            Some(parent.clone()),
            parent.depth + 1,
            kernel_limit,
            page_limit,
        );
        child.charged = charge.cloned();
        crate::fallible::try_arc(child)
    }

    fn with(parent: Option<Arc<Budget>>, depth: u32, kernel_limit: u64, page_limit: u64) -> Budget {
        Budget {
            charged: None,
            pending: None,
            header: Header::new(ObjectType::Budget),
            parent,
            depth,
            kernel: Account::new(kernel_limit),
            pages: Account::new(page_limit),
            process_count: AtomicU32::new(0),
        }
    }

    pub fn parent(&self) -> Option<&Arc<Budget>> {
        self.parent.as_ref()
    }

    fn account(&self, kind: Kind) -> &Account {
        match kind {
            Kind::Kernel => &self.kernel,
            Kind::Pages => &self.pages,
        }
    }

    /// This budget and its ancestors, nearest first.
    fn path(&self) -> impl Iterator<Item = &Budget> {
        core::iter::successors(Some(self), |b| b.parent.as_deref())
    }

    /// Whether this budget is `ancestor` or lies below it.
    pub fn is_within(&self, ancestor: &Budget) -> bool {
        self.path().any(|b| core::ptr::eq(b, ancestor))
    }

    /// Sets or clears `OVER_THRESHOLD` to match the usage without invoking
    /// the signal hook. Runs under `ACCOUNTS`.
    fn update_signal_quietly(&self) -> bool {
        if self.kernel.over_threshold() || self.pages.over_threshold() {
            self.header
                .update_signals_quietly(0, signals::OVER_THRESHOLD)
        } else {
            self.header
                .update_signals_quietly(signals::OVER_THRESHOLD, 0)
        }
    }

    /// Announces signal changes recorded in `changed`, and from path index
    /// `overflow` onward if more budgets changed than fit in `changed`.
    /// Must be called without holding `ACCOUNTS` or any lock ordered at or
    /// after `PORT_REGISTRATIONS`.
    fn announce_changed(&self, changed: &[Option<&Budget>], overflow: Option<usize>) {
        for b in changed.iter().flatten() {
            b.header.announce();
        }
        if let Some(start) = overflow {
            for b in self.path().skip(start) {
                b.header.announce();
            }
        }
    }

    /// Announces current signals on this budget and all ancestors. Must be
    /// called without holding `ACCOUNTS` or any lock ordered at or after
    /// `PORT_REGISTRATIONS`.
    pub(crate) fn announce_path(&self) {
        for b in self.path() {
            b.header.announce();
        }
    }

    fn charge(&self, kind: Kind, amount: u64) -> Result<(), Error> {
        let mut changed: [Option<&Budget>; 64] = [None; 64];
        let mut count = 0;
        let mut overflow = None;
        {
            let _lock = ACCOUNTS.lock();
            if !self.path().all(|b| b.account(kind).fits(amount)) {
                return Err(Error::NoResources);
            }
            for (depth, b) in self.path().enumerate() {
                b.account(kind).used.fetch_add(amount, Ordering::Relaxed);
                if b.update_signal_quietly() {
                    if let Some(slot) = changed.get_mut(count) {
                        *slot = Some(b);
                        count += 1;
                    } else if overflow.is_none() {
                        overflow = Some(depth);
                    }
                }
            }
        }
        self.announce_changed(&changed[..count], overflow);
        Ok(())
    }

    fn release(&self, kind: Kind, amount: u64) {
        let mut changed: [Option<&Budget>; 64] = [None; 64];
        let mut count = 0;
        let mut overflow = None;
        {
            let _lock = ACCOUNTS.lock();
            for (depth, b) in self.path().enumerate() {
                let used = &b.account(kind).used;
                let left = used.load(Ordering::Relaxed).checked_sub(amount);
                used.store(
                    left.unwrap_or_else(|| panic!("released more than was charged to a budget")),
                    Ordering::Relaxed,
                );
                if b.update_signal_quietly() {
                    if let Some(slot) = changed.get_mut(count) {
                        *slot = Some(b);
                        count += 1;
                    } else if overflow.is_none() {
                        overflow = Some(depth);
                    }
                }
            }
        }

        self.announce_changed(&changed[..count], overflow);
    }

    /// Charges `bytes` of kernel memory without announcing signal changes.
    /// Returns whether any budget on the path changed `OVER_THRESHOLD`, so
    /// the caller can call `announce_path` after releasing its locks.
    pub(crate) fn charge_kernel_quiet(&self, bytes: u64) -> Result<bool, Error> {
        let mut changed = false;
        let _lock = ACCOUNTS.lock();
        if !self.path().all(|b| b.account(Kind::Kernel).fits(bytes)) {
            return Err(Error::NoResources);
        }
        for b in self.path() {
            b.account(Kind::Kernel)
                .used
                .fetch_add(bytes, Ordering::Relaxed);
            changed |= b.update_signal_quietly();
        }
        Ok(changed)
    }

    /// Releases `bytes` of kernel memory without announcing signal changes.
    /// Returns whether any budget on the path changed `OVER_THRESHOLD`, so
    /// the caller can call `announce_path` after releasing its locks.
    pub(crate) fn release_kernel_quiet(&self, bytes: u64) -> bool {
        let mut changed = false;
        let _lock = ACCOUNTS.lock();
        for b in self.path() {
            let used = &b.account(Kind::Kernel).used;
            let left = used.load(Ordering::Relaxed).checked_sub(bytes);
            used.store(
                left.unwrap_or_else(|| panic!("released more than was charged to a budget")),
                Ordering::Relaxed,
            );
            changed |= b.update_signal_quietly();
        }
        changed
    }

    /// Charges `bytes` of kernel memory to this budget and its ancestors,
    /// or fails with no effect when that would exceed a limit.
    pub fn charge_kernel(&self, bytes: u64) -> Result<(), Error> {
        self.charge(Kind::Kernel, bytes)
    }

    /// Releases `bytes` of kernel memory charged by `charge_kernel`.
    pub fn release_kernel(&self, bytes: u64) {
        self.release(Kind::Kernel, bytes)
    }

    /// Charges `bytes` of kernel memory as `charge_kernel` does, and
    /// returns the charge, which releases it when dropped.
    pub fn hold_kernel(self: &Arc<Self>, bytes: u64) -> Result<Held, Error> {
        self.charge_kernel(bytes)?;
        Ok(Held {
            budget: self.clone(),
            bytes,
        })
    }

    /// Charges `pages` pages to this budget and its ancestors, or fails
    /// with no effect when that would exceed a limit.
    pub fn charge_pages(&self, pages: u64) -> Result<(), Error> {
        self.charge(Kind::Pages, pages)
    }

    /// Releases `pages` pages charged by `charge_pages`.
    pub fn release_pages(&self, pages: u64) {
        self.release(Kind::Pages, pages)
    }

    pub fn set_limits(&self, kernel_limit: u64, page_limit: u64) {
        let _lock = ACCOUNTS.lock();
        self.kernel.limit.store(kernel_limit, Ordering::Relaxed);
        self.pages.limit.store(page_limit, Ordering::Relaxed);
    }

    pub fn set_thresholds(&self, kernel_threshold: u64, page_threshold: u64) {
        let changed = {
            let _lock = ACCOUNTS.lock();
            self.kernel
                .threshold
                .store(kernel_threshold, Ordering::Relaxed);
            self.pages
                .threshold
                .store(page_threshold, Ordering::Relaxed);
            self.update_signal_quietly()
        };
        if changed {
            self.header.announce();
        }
    }

    /// Counts a process that belongs to this budget.
    pub fn add_process(&self) {
        self.process_count.fetch_add(1, Ordering::Relaxed);
    }

    /// Stops counting a process counted by `add_process`.
    pub fn remove_process(&self) {
        self.process_count.fetch_sub(1, Ordering::Relaxed);
    }

    /// The budget information record.
    /// In the diagnostic build, the kernel memory and the pages charged
    /// to the budget and those below it.
    #[cfg(any(feature = "diag", test))]
    pub fn usage(&self) -> (u64, u64) {
        (self.kernel.used(), self.pages.used())
    }

    pub fn info(&self) -> [u8; INFO_BUDGET_SIZE] {
        let (kernel, pages) = {
            let _lock = ACCOUNTS.lock();
            let read = |a: &Account| {
                (
                    a.limit.load(Ordering::Relaxed),
                    a.used(),
                    a.threshold.load(Ordering::Relaxed),
                )
            };
            (read(&self.kernel), read(&self.pages))
        };

        let mut record = [0u8; INFO_BUDGET_SIZE];
        let mut put = |at: usize, v: u64| record[at..at + 8].copy_from_slice(&v.to_le_bytes());
        put(0x00, kernel.0);
        put(0x08, kernel.1);
        put(0x10, pages.0);
        put(0x18, pages.1);

        put(0x28, kernel.2);
        put(0x30, pages.2);
        let count = self.process_count.load(Ordering::Relaxed);
        record[0x20..0x24].copy_from_slice(&count.to_le_bytes());
        record
    }
}

impl core::fmt::Debug for Budget {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Budget")
            .field("koid", &self.header.koid())
            .finish_non_exhaustive()
    }
}

impl Object for Budget {
    fn header(&self) -> &Header {
        &self.header
    }
}

impl Budget {
    /// Releases the charge for this budget and moves the budgets it holds
    /// onto `list`, leaving it nothing that its drop would release.
    fn unlink(&mut self, list: &mut Option<Arc<Budget>>) {
        if let Some(charged) = self.charged.take() {
            charged.release_kernel(BUDGET_COST);
            push(list, charged);
        }

        if let Some(parent) = self.parent.take() {
            push(list, parent);
        }
    }
}

/// Puts `budget` on `list` when this is its last reference, so that it is
/// destroyed by the loop in `Drop` rather than by a nested drop.
fn push(list: &mut Option<Arc<Budget>>, mut budget: Arc<Budget>) {
    if let Some(b) = Arc::get_mut(&mut budget) {
        b.pending = list.take();
        *list = Some(budget);
    }
}

impl Drop for Budget {
    /// Destroys the chain of budgets that this one kept alive in a loop,
    /// so the stack used does not grow with the length of the chain.
    fn drop(&mut self) {
        let mut list = self.pending.take();
        self.unlink(&mut list);

        while let Some(mut budget) = list {
            // Only `push` adds to the list, and only the last reference.
            let b = Arc::get_mut(&mut budget).expect("a pending budget is shared");
            list = b.pending.take();
            b.unlink(&mut list);
            drop(budget);
            crate::sync::destroyed(1);
        }
    }
}

/// Kernel memory charged by `Budget::hold_kernel`, released when this is
/// dropped.
pub struct Held {
    budget: Arc<Budget>,
    bytes: u64,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.budget.release_kernel(self.bytes);
    }
}

/// Kernel memory charged for the buffers that a call uses while it runs,
/// which grows as they do and is released when this is dropped. Without
/// a budget nothing is charged.
pub struct Scratch {
    budget: Option<Arc<Budget>>,
    bytes: u64,
}

impl Scratch {
    pub fn new(budget: Option<&Arc<Budget>>) -> Scratch {
        Scratch {
            budget: budget.cloned(),
            bytes: 0,
        }
    }

    /// Charges `bytes` more, or fails with no effect.
    pub fn charge(&mut self, bytes: u64) -> Result<(), Error> {
        let total = self.bytes.checked_add(bytes).ok_or(Error::NoResources)?;
        if let Some(budget) = &self.budget {
            budget.charge_kernel(bytes)?;
        }
        self.bytes = total;
        Ok(())
    }

    /// Makes room in `vec` for `additional` more elements, charging the
    /// room it adds first. Grows the room at least twofold, as `Vec` does.
    pub fn reserve<T>(&mut self, vec: &mut Vec<T>, additional: usize) -> Result<(), Error> {
        let needed = vec.len().checked_add(additional).ok_or(Error::NoMemory)?;
        self.reserve_to(vec, needed.max(vec.capacity().saturating_mul(2)).max(4))
    }

    /// Makes room in `vec` for exactly `additional` more elements,
    /// charging the room it adds first.
    pub fn reserve_exact<T>(&mut self, vec: &mut Vec<T>, additional: usize) -> Result<(), Error> {
        let needed = vec.len().checked_add(additional).ok_or(Error::NoMemory)?;
        self.reserve_to(vec, needed)
    }

    fn reserve_to<T>(&mut self, vec: &mut Vec<T>, capacity: usize) -> Result<(), Error> {
        if capacity <= vec.capacity() {
            return Ok(());
        }
        let added = ((capacity - vec.capacity()) as u64)
            .checked_mul(size_of::<T>() as u64)
            .ok_or(Error::NoResources)?;
        self.charge(added)?;
        if vec.try_reserve_exact(capacity - vec.len()).is_err() {
            self.bytes -= added;
            if let Some(budget) = &self.budget {
                budget.release_kernel(added);
            }
            return Err(Error::NoMemory);
        }
        Ok(())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(budget) = &self.budget {
            budget.release_kernel(self.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a chain of `depth` budgets below the root, each kept alive
    /// only by the next, linked by parent or by the budget charged for
    /// it, and drops it on a thread with a kernel-sized stack. The parent
    /// chain charges nothing, as each charge walks every ancestor.
    fn drop_deep_chain(by_charge: bool) {
        let worker = std::thread::Builder::new().stack_size(32 * 1024);

        let handle = worker
            .spawn(move || {
                let root = Budget::root();
                let mut leaf = Budget::child(&root, UNLIMITED, UNLIMITED, None).unwrap();
                for _ in 0..100_000 {
                    leaf = if by_charge {
                        Budget::child(&root, UNLIMITED, UNLIMITED, Some(&leaf)).unwrap()
                    } else {
                        Budget::child(&leaf, UNLIMITED, UNLIMITED, None).unwrap()
                    };
                }

                drop(leaf);
                let used = u64::from_le_bytes(root.info()[0x08..0x10].try_into().unwrap());
                assert_eq!(used, 0);
            })
            .unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn drops_deep_chains_without_recursing() {
        drop_deep_chain(true);
    }

    #[test]
    fn limits_hierarchy_depth() {
        let root = Budget::root();
        let mut cur = root;
        for _ in 0..MAX_DEPTH {
            cur = Budget::child(&cur, UNLIMITED, UNLIMITED, None).unwrap();
        }
        assert_eq!(
            Budget::child(&cur, UNLIMITED, UNLIMITED, None).err(),
            Some(Error::NoResources)
        );
    }

    fn word(record: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(record[at..at + 8].try_into().unwrap())
    }

    #[test]
    fn charges_the_whole_path_or_nothing() {
        let root = Budget::root();
        let mid = Budget::child(&root, 1000, UNLIMITED, None).unwrap();
        let leaf = Budget::child(&mid, UNLIMITED, 5, None).unwrap();
        let sibling = Budget::child(&mid, UNLIMITED, UNLIMITED, None).unwrap();
        leaf.charge_kernel(600).unwrap();
        assert_eq!(sibling.charge_kernel(401), Err(Error::NoResources));
        assert_eq!(mid.kernel.used(), 600);
        assert_eq!(root.kernel.used(), 600);

        sibling.charge_kernel(400).unwrap();
        assert_eq!(leaf.charge_pages(6), Err(Error::NoResources));
        leaf.charge_pages(5).unwrap();
        assert_eq!(root.pages.used(), 5);
        leaf.release_kernel(600);
        sibling.release_kernel(400);
        leaf.release_pages(5);
        assert_eq!((root.kernel.used(), root.pages.used()), (0, 0));
        assert_eq!(root.charge_kernel(u64::MAX), Ok(()));
        assert_eq!(root.charge_kernel(1), Err(Error::NoResources));
    }

    #[test]
    fn knows_the_budgets_it_lies_within() {
        let root = Budget::root();
        let mid = Budget::child(&root, UNLIMITED, UNLIMITED, None).unwrap();
        let leaf = Budget::child(&mid, UNLIMITED, UNLIMITED, None).unwrap();
        let sibling = Budget::child(&root, UNLIMITED, UNLIMITED, Some(&leaf)).unwrap();
        assert!(leaf.is_within(&leaf) && leaf.is_within(&mid) && leaf.is_within(&root));
        assert!(!mid.is_within(&leaf));
        // Being charged for a budget does not put one below it.
        assert!(!sibling.is_within(&leaf) && !sibling.is_within(&mid));
        assert!(sibling.is_within(&root));
    }

    #[test]
    fn lets_limits_drop_below_usage() {
        let root = Budget::root();
        let b = Budget::child(&root, UNLIMITED, UNLIMITED, None).unwrap();
        b.charge_pages(10).unwrap();
        b.set_limits(UNLIMITED, 4);
        assert_eq!(b.charge_pages(1), Err(Error::NoResources));
        b.release_pages(7);
        b.charge_pages(1).unwrap();
        assert_eq!(b.pages.used(), 4);
    }

    #[test]
    fn signals_usage_over_a_threshold() {
        let root = Budget::root();
        let b = Budget::child(&root, UNLIMITED, UNLIMITED, None).unwrap();
        b.set_thresholds(100, UNLIMITED);
        root.set_thresholds(UNLIMITED, 2);
        let over = |b: &Budget| b.header.signals() & signals::OVER_THRESHOLD != 0;
        b.charge_kernel(99).unwrap();
        assert!(!over(&b));

        b.charge_kernel(1).unwrap();
        assert!(over(&b));
        b.charge_pages(2).unwrap();
        assert!(over(&root));
        b.release_pages(1);
        assert!(!over(&root));
        b.set_thresholds(UNLIMITED, UNLIMITED);
        assert!(!over(&b));
    }

    #[test]
    fn writes_the_information_record() {
        let root = Budget::root();
        let b = Budget::child(&root, 1 << 20, 64, None).unwrap();
        let child = Budget::child(&b, UNLIMITED, UNLIMITED, None).unwrap();
        child.charge_kernel(300).unwrap();
        child.charge_pages(3).unwrap();
        b.add_process();
        b.add_process();
        b.remove_process();

        b.set_thresholds(1 << 19, UNLIMITED);
        let r = b.info();
        assert_eq!(word(&r, 0x00), 1 << 20);
        assert_eq!(word(&r, 0x08), 300);
        assert_eq!(word(&r, 0x10), 64);
        assert_eq!(word(&r, 0x18), 3);
        assert_eq!(&r[0x20..0x28], &[1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(word(&r, 0x28), 1 << 19);
        assert_eq!(word(&r, 0x30), UNLIMITED);
    }

    #[test]
    fn children_keep_parents_alive() {
        let root = Budget::root();
        let weak = Arc::downgrade(&root);
        let child = Budget::child(&root, UNLIMITED, UNLIMITED, None).unwrap();
        drop(root);
        assert!(weak.upgrade().is_some());
        drop(child);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn releases_held_charges_when_dropped() {
        let root = Budget::root();
        let b = Budget::child(&root, 100, UNLIMITED, None).unwrap();
        let held = b.hold_kernel(60).unwrap();
        assert_eq!(b.hold_kernel(41).err(), Some(Error::NoResources));
        assert_eq!(word(&root.info(), 0x08), 60);
        drop(held);
        assert_eq!(word(&root.info(), 0x08), 0);
    }

    #[test]
    fn charges_scratch_room_before_adding_it() {
        let root = Budget::root();
        let b = Budget::child(&root, 48, UNLIMITED, None).unwrap();
        let mut scratch = Scratch::new(Some(&b));
        let mut v: Vec<u64> = Vec::new();
        scratch.reserve_exact(&mut v, 3).unwrap();
        assert_eq!((v.capacity(), word(&b.info(), 0x08)), (3, 24));

        v.extend([1, 2, 3]);
        assert_eq!(scratch.reserve(&mut v, 4), Err(Error::NoResources));
        assert_eq!(v.capacity(), 3);
        scratch.reserve(&mut v, 2).unwrap();
        assert_eq!((v.capacity(), word(&b.info(), 0x08)), (6, 48));
        drop(scratch);
        assert_eq!(word(&root.info(), 0x08), 0);
    }

    #[test]
    fn charges_a_created_budget_to_the_creator() {
        let root = Budget::root();
        let creator = Budget::child(&root, BUDGET_COST, UNLIMITED, None).unwrap();
        let b = Budget::child(&root, UNLIMITED, UNLIMITED, Some(&creator)).unwrap();
        assert_eq!(word(&creator.info(), 0x08), BUDGET_COST);
        assert_eq!(word(&b.info(), 0x08), 0);

        assert_eq!(
            Budget::child(&b, 1, 1, Some(&creator)).err(),
            Some(Error::NoResources)
        );
        drop(b);
        assert_eq!(word(&root.info(), 0x08), 0);
    }

    #[test]
    fn announces_signals_outside_accounts_lock_and_past_stack_buffer() {
        static TARGET: AtomicU64 = AtomicU64::new(0);
        static HITS: AtomicU32 = AtomicU32::new(0);
        static SAW_LOCKED: core::sync::atomic::AtomicBool =
            core::sync::atomic::AtomicBool::new(false);

        fn hook(header: &Header, _signals: u32) {
            if header.koid() != TARGET.load(Ordering::Relaxed) {
                return;
            }
            HITS.fetch_add(1, Ordering::Relaxed);

            // Retry briefly so transient `ACCOUNTS` contention from parallel
            // host tests does not masquerade as re-entrant locking.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
            while ACCOUNTS.try_lock().is_none() {
                if std::time::Instant::now() >= deadline {
                    SAW_LOCKED.store(true, Ordering::Release);
                    break;
                }
                std::thread::yield_now();
            }
        }

        let _mock = crate::arch::mock::lock();
        crate::object::set_signal_hook(hook);

        // Build a `MAX_DEPTH`-deep chain and exercise deferred signaling
        // outside `ACCOUNTS`.
        let root = Budget::root();
        let mut chain = alloc::vec::Vec::new();
        chain.push(root.clone());
        for _ in 0..MAX_DEPTH {
            let next = Budget::child(chain.last().unwrap(), UNLIMITED, UNLIMITED, None).unwrap();
            chain.push(next);
        }
        let leaf = chain.last().unwrap();
        let deep_target = chain[0].header.koid();
        for b in &chain {
            b.set_thresholds(10, UNLIMITED);
        }
        chain[0].header.watch();
        TARGET.store(deep_target, Ordering::Relaxed);
        HITS.store(0, Ordering::Relaxed);
        SAW_LOCKED.store(false, Ordering::Relaxed);

        leaf.charge_kernel(10).unwrap();
        assert_eq!(HITS.load(Ordering::Relaxed), 1);
        assert!(!SAW_LOCKED.load(Ordering::Acquire));

        leaf.release_kernel(10);
        assert_eq!(HITS.load(Ordering::Relaxed), 2);
        assert!(!SAW_LOCKED.load(Ordering::Acquire));

        // Verify `set_thresholds` also releases `ACCOUNTS` before announcing.
        chain[0].set_thresholds(0, UNLIMITED);
        assert_eq!(HITS.load(Ordering::Relaxed), 3);
        assert!(!SAW_LOCKED.load(Ordering::Acquire));

        // Verify quiet charge/release defer signaling until `announce_path`.
        chain[0].set_thresholds(1, UNLIMITED);
        HITS.store(0, Ordering::Relaxed);
        assert!(leaf.charge_kernel_quiet(1).unwrap());
        assert_eq!(HITS.load(Ordering::Relaxed), 0);
        leaf.announce_path();
        assert_eq!(HITS.load(Ordering::Relaxed), 1);
        assert!(!SAW_LOCKED.load(Ordering::Acquire));

        HITS.store(0, Ordering::Relaxed);
        assert!(leaf.release_kernel_quiet(1));
        assert_eq!(HITS.load(Ordering::Relaxed), 0);
        leaf.announce_path();
        assert_eq!(HITS.load(Ordering::Relaxed), 1);
        assert!(!SAW_LOCKED.load(Ordering::Acquire));

        chain[0].header.unwatch();
        TARGET.store(0, Ordering::Relaxed);
    }
}
