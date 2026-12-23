//! The weighted fair scheduling of ordinary threads on one processor.
//!
//! The processor keeps a virtual time that advances by the run time of
//! these threads divided by the total weight of the runnable ones. Each
//! runnable thread has a virtual point `v`, which advances by its own run
//! time divided by its weight, and its lag, the time it should have had
//! minus the time it had, is its weight times how far `v` is behind the
//! virtual time. A thread that stops takes its lag with it, and the
//! virtual time moves so that the others' lags still add up to zero; a
//! thread that starts again brings its lag back if it was not positive.
//!
//! A thread is eligible while its lag is not negative. It asks for a
//! request, its part of the scheduling period, and its virtual deadline
//! is `v` plus its request over its weight. The eligible thread with the
//! earliest virtual deadline runs next, for its request.
//!
//! A queued thread also gets a deadline in run time, the period it is
//! queued for, as `wait_limit` gives it. No slice runs past the earliest
//! of those deadlines, and a thread whose deadline has come runs before
//! the others, for no more than `MIN_SLICE` when it is not eligible.
//! Threads whose deadlines come together start up to `MIN_SLICE` apart.

use alloc::collections::TryReserveError;
use alloc::vec::Vec;

/// The weights of priorities 0 to 32: `round(1024 × 1.25^(p − 16))`.
const WEIGHTS: [u64; 33] = [
    29, 36, 45, 56, 70, 88, 110, 137, 172, 215, 268, 336, 419, 524, 655, 819, 1024, 1280, 1600,
    2000, 2500, 3125, 3906, 4883, 6104, 7629, 9537, 11921, 14901, 18626, 23283, 29104, 36380,
];

/// The priority of a new thread.
pub const DEFAULT_PRIORITY: u32 = 16;
/// The highest priority a thread can be given.
pub const MAX_PRIORITY: u32 = 31;

/// The shortest scheduling period, and the longest wait.
pub const SLICE_MAX: i64 = 10_000_000;
/// The scheduling period grows by this much per runnable thread.
pub const PERIOD_PER_THREAD: i64 = 1_000_000;
/// The longest request, which bounds how far a thread's lag moves in
/// one run.
pub const REQUEST_MAX: i64 = 4_000_000;
/// The shortest request.
pub const MIN_SLICE: i64 = 50_000;

/// The fraction bits of virtual times.
const SHIFT: u32 = 32;

/// The weight of priority `priority`, which is at most 32.
pub fn weight(priority: u32) -> u64 {
    WEIGHTS[priority.min(32) as usize]
}

/// The longest a thread queued among `n` runnable threads, itself
/// included, may wait for its next run.
pub fn wait_limit(n: usize) -> i64 {
    SLICE_MAX.max(n as i64 * PERIOD_PER_THREAD)
}

/// `time` in virtual time units for `weight`.
fn virt(time: i64, weight: u64) -> i128 {
    (i128::from(time) << SHIFT) / i128::from(weight.max(1))
}

/// A thread's scheduling state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entity {
    pub weight: u64,
    /// Its virtual point while it is runnable.
    v: i128,
    /// Its virtual deadline while it is runnable.
    vd: i128,
    /// What it asked for its current run.
    request: i64,
    /// Its lag when it last stopped, in nanoseconds with `SHIFT`
    /// fraction bits.
    lag: i128,
    /// Whether it was picked to run since it was made.
    ran: bool,
}

impl Entity {
    /// The state of a new thread with `priority`.
    pub fn new(priority: u32) -> Entity {
        Entity {
            weight: weight(priority),
            v: 0,
            vd: 0,
            request: 0,
            lag: 0,
            ran: false,
        }
    }

    /// Its lag when it last stopped, which it starts with again when it
    /// is not positive.
    pub fn saved_lag(&self) -> i64 {
        (self.lag >> SHIFT) as i64
    }
}

const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Node<T> {
    id: T,
    entity: Entity,
    /// The run time by which it must have started to run.
    deadline: i64,
    /// Monotonic tie-breaker for equal virtual deadlines.
    seq: u64,
    /// Parent link while live; next free-slot link while `!live`.
    parent: u32,
    left: u32,
    right: u32,
    red: bool,
    /// Minimum `entity.v` in this subtree.
    min_v: i128,
    /// Minimum `deadline` in this subtree.
    min_deadline: i64,
    live: bool,
}

impl<T: Copy + PartialEq> Node<T> {
    fn key(&self) -> (i128, u64) {
        (self.entity.vd, self.seq)
    }
}

/// The runnable ordinary threads of one processor: the queued ones in an
/// augmented red-black tree keyed by `(vd, seq)` with subtree minimums for
/// `v` and `deadline`, and the running one, if any. Queuing a thread does
/// not allocate as long as room was reserved for it.
pub struct Fair<T: Copy + PartialEq> {
    nodes: Vec<Node<T>>,
    root: u32,
    free_head: u32,
    free_count: usize,
    len: usize,
    next_seq: u64,
    /// The total weight of the queued threads.
    total: u64,
    /// The running thread, which `pick` took.
    running: Option<(T, Entity)>,
    /// The running thread again, when it was made runnable again before
    /// it stopped, to be queued instead of stopping.
    rewoken: Option<T>,
    /// The virtual time.
    vtime: i128,
    /// The run time charged so far.
    elapsed: i64,
}

impl<T: Copy + PartialEq> Default for Fair<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + PartialEq> Fair<T> {
    /// The size of the entry of one queued thread.
    pub const ENTRY_SIZE: usize = size_of::<Node<T>>();

    pub const fn new() -> Self {
        Fair {
            nodes: Vec::new(),
            root: NONE,
            free_head: NONE,
            free_count: 0,
            len: 0,
            next_seq: 0,
            total: 0,
            running: None,
            rewoken: None,
            vtime: 0,
            elapsed: 0,
        }
    }

    /// Makes room for `additional` more queued threads.
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), TryReserveError> {
        let need = additional.saturating_sub(self.free_count);
        self.nodes.try_reserve(need)
    }

    /// The number of queued threads.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The queued threads, in no particular order.
    pub fn queued(&self) -> impl Iterator<Item = T> + '_ {
        self.nodes.iter().filter(|n| n.live).map(|n| n.id)
    }

    /// The total weight of the runnable threads.
    pub fn runnable_weight(&self) -> u64 {
        self.total + self.running.map_or(0, |(_, e)| e.weight)
    }

    /// The number of runnable threads.
    fn runnable(&self) -> usize {
        self.len + usize::from(self.running.is_some())
    }

    fn alloc_node(&mut self, id: T, entity: Entity, deadline: i64, seq: u64) -> u32 {
        let node = Node {
            id,
            entity,
            deadline,
            seq,
            parent: NONE,
            left: NONE,
            right: NONE,
            red: true,
            min_v: entity.v,
            min_deadline: deadline,
            live: true,
        };

        if self.free_head != NONE {
            let idx = self.free_head;
            self.free_head = self.nodes[idx as usize].parent;
            self.free_count -= 1;
            self.nodes[idx as usize] = node;
            idx
        } else {
            debug_assert!(self.nodes.len() < NONE as usize);
            let idx = self.nodes.len() as u32;
            self.nodes.push(node);
            idx
        }
    }

    fn free_node(&mut self, idx: u32) {
        let n = &mut self.nodes[idx as usize];
        n.live = false;
        n.parent = self.free_head;
        n.left = NONE;
        n.right = NONE;
        n.red = false;
        self.free_head = idx;
        self.free_count += 1;
    }

    fn is_red(&self, idx: u32) -> bool {
        idx != NONE && self.nodes[idx as usize].red
    }

    fn recompute(&mut self, idx: u32) {
        let (left, right, mut min_v, mut min_d) = {
            let n = &self.nodes[idx as usize];
            (n.left, n.right, n.entity.v, n.deadline)
        };
        if left != NONE {
            let l = &self.nodes[left as usize];
            min_v = min_v.min(l.min_v);
            min_d = min_d.min(l.min_deadline);
        }
        if right != NONE {
            let r = &self.nodes[right as usize];
            min_v = min_v.min(r.min_v);
            min_d = min_d.min(r.min_deadline);
        }
        let n = &mut self.nodes[idx as usize];
        n.min_v = min_v;
        n.min_deadline = min_d;
    }

    fn recompute_up(&mut self, mut idx: u32) {
        while idx != NONE {
            self.recompute(idx);
            idx = self.nodes[idx as usize].parent;
        }
    }

    fn rotate_left(&mut self, x: u32) {
        let y = self.nodes[x as usize].right;
        debug_assert!(y != NONE);
        let y_left = self.nodes[y as usize].left;
        self.nodes[x as usize].right = y_left;
        if y_left != NONE {
            self.nodes[y_left as usize].parent = x;
        }
        let x_parent = self.nodes[x as usize].parent;
        self.nodes[y as usize].parent = x_parent;
        if x_parent == NONE {
            self.root = y;
        } else if self.nodes[x_parent as usize].left == x {
            self.nodes[x_parent as usize].left = y;
        } else {
            self.nodes[x_parent as usize].right = y;
        }
        self.nodes[y as usize].left = x;
        self.nodes[x as usize].parent = y;
        self.recompute(x);
        self.recompute(y);
    }

    fn rotate_right(&mut self, x: u32) {
        let y = self.nodes[x as usize].left;
        debug_assert!(y != NONE);
        let y_right = self.nodes[y as usize].right;
        self.nodes[x as usize].left = y_right;
        if y_right != NONE {
            self.nodes[y_right as usize].parent = x;
        }
        let x_parent = self.nodes[x as usize].parent;
        self.nodes[y as usize].parent = x_parent;
        if x_parent == NONE {
            self.root = y;
        } else if self.nodes[x_parent as usize].right == x {
            self.nodes[x_parent as usize].right = y;
        } else {
            self.nodes[x_parent as usize].left = y;
        }
        self.nodes[y as usize].right = x;
        self.nodes[x as usize].parent = y;
        self.recompute(x);
        self.recompute(y);
    }

    fn rb_insert(&mut self, z: u32) {
        let key = self.nodes[z as usize].key();
        let mut parent = NONE;
        let mut cur = self.root;
        while cur != NONE {
            parent = cur;
            cur = if key < self.nodes[cur as usize].key() {
                self.nodes[cur as usize].left
            } else {
                self.nodes[cur as usize].right
            };
        }
        self.nodes[z as usize].parent = parent;
        if parent == NONE {
            self.root = z;
        } else if key < self.nodes[parent as usize].key() {
            self.nodes[parent as usize].left = z;
        } else {
            self.nodes[parent as usize].right = z;
        }
        self.recompute_up(parent);
        self.rb_insert_fixup(z);
    }

    fn rb_insert_fixup(&mut self, mut z: u32) {
        while z != self.root {
            let p = self.nodes[z as usize].parent;
            if p == NONE || !self.nodes[p as usize].red {
                break;
            }
            let g = self.nodes[p as usize].parent;
            if g == NONE {
                break;
            }

            if p == self.nodes[g as usize].left {
                let u = self.nodes[g as usize].right;
                if self.is_red(u) {
                    self.nodes[p as usize].red = false;
                    self.nodes[u as usize].red = false;
                    self.nodes[g as usize].red = true;
                    z = g;
                } else {
                    if z == self.nodes[p as usize].right {
                        z = p;
                        self.rotate_left(z);
                    }

                    let p = self.nodes[z as usize].parent;
                    let g = self.nodes[p as usize].parent;
                    self.nodes[p as usize].red = false;
                    self.nodes[g as usize].red = true;
                    self.rotate_right(g);
                }
            } else {
                let u = self.nodes[g as usize].left;
                if self.is_red(u) {
                    self.nodes[p as usize].red = false;
                    self.nodes[u as usize].red = false;
                    self.nodes[g as usize].red = true;
                    z = g;
                } else {
                    if z == self.nodes[p as usize].left {
                        z = p;
                        self.rotate_right(z);
                    }

                    let p = self.nodes[z as usize].parent;
                    let g = self.nodes[p as usize].parent;
                    self.nodes[p as usize].red = false;
                    self.nodes[g as usize].red = true;
                    self.rotate_left(g);
                }
            }
        }
        if self.root != NONE {
            self.nodes[self.root as usize].red = false;
        }
    }

    fn transplant(&mut self, u: u32, v: u32) {
        let p = self.nodes[u as usize].parent;
        if p == NONE {
            self.root = v;
        } else if u == self.nodes[p as usize].left {
            self.nodes[p as usize].left = v;
        } else {
            self.nodes[p as usize].right = v;
        }
        if v != NONE {
            self.nodes[v as usize].parent = p;
        }
    }

    fn min_in(&self, mut x: u32) -> u32 {
        while self.nodes[x as usize].left != NONE {
            x = self.nodes[x as usize].left;
        }
        x
    }

    fn rb_delete(&mut self, z: u32) {
        let (z_left, z_right, z_parent, z_red) = {
            let n = &self.nodes[z as usize];
            (n.left, n.right, n.parent, n.red)
        };

        let mut y_original_red = z_red;
        let x: u32;
        let x_parent: u32;
        if z_left == NONE {
            x = z_right;
            x_parent = z_parent;
            self.transplant(z, z_right);
        } else if z_right == NONE {
            x = z_left;
            x_parent = z_parent;
            self.transplant(z, z_left);
        } else {
            let y = self.min_in(z_right);
            y_original_red = self.nodes[y as usize].red;
            x = self.nodes[y as usize].right;
            let y_parent = self.nodes[y as usize].parent;
            if y_parent == z {
                x_parent = y;
            } else {
                x_parent = y_parent;
                self.transplant(y, x);
                self.nodes[y as usize].right = z_right;
                self.nodes[z_right as usize].parent = y;
            }

            self.transplant(z, y);
            self.nodes[y as usize].left = z_left;
            self.nodes[z_left as usize].parent = y;
            self.nodes[y as usize].red = z_red;
        }
        self.recompute_up(x_parent);
        if !y_original_red {
            self.rb_delete_fixup(x, x_parent);
        }
        self.free_node(z);
    }

    fn rb_delete_fixup(&mut self, mut x: u32, mut x_parent: u32) {
        while x != self.root && !self.is_red(x) {
            if x_parent == NONE {
                break;
            }
            if x == self.nodes[x_parent as usize].left {
                let mut w = self.nodes[x_parent as usize].right;
                if self.is_red(w) {
                    self.nodes[w as usize].red = false;
                    self.nodes[x_parent as usize].red = true;
                    self.rotate_left(x_parent);
                    w = self.nodes[x_parent as usize].right;
                }

                if w == NONE
                    || (!self.is_red(self.nodes[w as usize].left)
                        && !self.is_red(self.nodes[w as usize].right))
                {
                    if w != NONE {
                        self.nodes[w as usize].red = true;
                    }
                    x = x_parent;
                    x_parent = self.nodes[x as usize].parent;
                } else {
                    if !self.is_red(self.nodes[w as usize].right) {
                        let wl = self.nodes[w as usize].left;
                        if wl != NONE {
                            self.nodes[wl as usize].red = false;
                        }
                        self.nodes[w as usize].red = true;
                        self.rotate_right(w);
                        w = self.nodes[x_parent as usize].right;
                    }

                    let xp_red = self.nodes[x_parent as usize].red;
                    self.nodes[w as usize].red = xp_red;
                    self.nodes[x_parent as usize].red = false;
                    let wr = self.nodes[w as usize].right;
                    if wr != NONE {
                        self.nodes[wr as usize].red = false;
                    }
                    self.rotate_left(x_parent);
                    x = self.root;
                    x_parent = NONE;
                }
            } else {
                let mut w = self.nodes[x_parent as usize].left;
                if self.is_red(w) {
                    self.nodes[w as usize].red = false;
                    self.nodes[x_parent as usize].red = true;
                    self.rotate_right(x_parent);
                    w = self.nodes[x_parent as usize].left;
                }

                if w == NONE
                    || (!self.is_red(self.nodes[w as usize].right)
                        && !self.is_red(self.nodes[w as usize].left))
                {
                    if w != NONE {
                        self.nodes[w as usize].red = true;
                    }
                    x = x_parent;
                    x_parent = self.nodes[x as usize].parent;
                } else {
                    if !self.is_red(self.nodes[w as usize].left) {
                        let wr = self.nodes[w as usize].right;
                        if wr != NONE {
                            self.nodes[wr as usize].red = false;
                        }
                        self.nodes[w as usize].red = true;
                        self.rotate_left(w);
                        w = self.nodes[x_parent as usize].left;
                    }

                    let xp_red = self.nodes[x_parent as usize].red;
                    self.nodes[w as usize].red = xp_red;
                    self.nodes[x_parent as usize].red = false;
                    let wl = self.nodes[w as usize].left;
                    if wl != NONE {
                        self.nodes[wl as usize].red = false;
                    }
                    self.rotate_right(x_parent);
                    x = self.root;
                    x_parent = NONE;
                }
            }
        }
        if x != NONE {
            self.nodes[x as usize].red = false;
        }
    }

    fn find_id(&self, id: T) -> Option<u32> {
        self.nodes
            .iter()
            .enumerate()
            .find(|(_, n)| n.live && n.id == id)
            .map(|(i, _)| i as u32)
    }

    fn take_at(&mut self, idx: u32) -> (T, Entity, i64, u64) {
        let n = &self.nodes[idx as usize];
        let out = (n.id, n.entity, n.deadline, n.seq);
        self.rb_delete(idx);
        self.len -= 1;
        self.total -= out.1.weight;
        out
    }

    fn find_min_deadline(&self) -> Option<u32> {
        let mut cur = self.root;
        if cur == NONE {
            return None;
        }
        let target = self.nodes[cur as usize].min_deadline;
        loop {
            let n = &self.nodes[cur as usize];
            if n.left != NONE && self.nodes[n.left as usize].min_deadline == target {
                cur = n.left;
            } else if n.deadline == target {
                return Some(cur);
            } else {
                cur = n.right;
            }
        }
    }

    fn find_eligible(&self) -> Option<u32> {
        let mut cur = self.root;
        if cur == NONE || self.nodes[cur as usize].min_v > self.vtime {
            return None;
        }
        loop {
            let n = &self.nodes[cur as usize];
            if n.left != NONE && self.nodes[n.left as usize].min_v <= self.vtime {
                cur = n.left;
            } else if n.entity.v <= self.vtime {
                return Some(cur);
            } else {
                cur = n.right;
            }
        }
    }

    fn find_min_v(&self) -> Option<u32> {
        let mut cur = self.root;
        if cur == NONE {
            return None;
        }
        let target = self.nodes[cur as usize].min_v;
        loop {
            let n = &self.nodes[cur as usize];
            if n.left != NONE && self.nodes[n.left as usize].min_v == target {
                cur = n.left;
            } else if n.entity.v == target {
                return Some(cur);
            } else {
                cur = n.right;
            }
        }
    }

    /// The lag of `entity`, which is runnable, with `SHIFT` fraction
    /// bits, so that stopping and starting again loses nothing.
    fn lag_of(&self, entity: &Entity) -> i128 {
        (self.vtime - entity.v) * i128::from(entity.weight)
    }

    /// Moves the virtual time for a thread with lag `lag` stopping, when
    /// `rest` is the weight of the runnable threads left.
    fn on_stop(&mut self, lag: i128, rest: u64) {
        if rest > 0 {
            self.vtime += lag / i128::from(rest);
        }
    }

    /// Makes `entity` runnable with lag `lag`, moving the virtual time
    /// back; `others` is the weight of the other runnable threads.
    fn on_start(&mut self, entity: &mut Entity, lag: i128, others: u64) {
        entity.v = self.vtime - lag / i128::from(entity.weight.max(1));
        self.vtime -= lag / i128::from((others + entity.weight).max(1));
    }

    /// Gives `entity`, about to be queued, its request and virtual
    /// deadline, queues it under `id` and returns it as queued.
    fn insert(&mut self, id: T, mut entity: Entity) -> Entity {
        let n = self.runnable() + 1;
        let period = SLICE_MAX.max(n as i64 * PERIOD_PER_THREAD);
        let total = self.runnable_weight() + entity.weight;
        let share = (i128::from(period) * i128::from(entity.weight) / i128::from(total)) as i64;
        entity.request = share.clamp(MIN_SLICE, REQUEST_MAX);
        entity.vd = entity.v + virt(entity.request, entity.weight);
        let deadline = self.elapsed + wait_limit(n);
        let seq = self.next_seq;
        self.next_seq += 1;
        let idx = self.alloc_node(id, entity, deadline, seq);
        self.rb_insert(idx);
        self.len += 1;
        self.total += entity.weight;
        entity
    }

    /// Makes a thread that is new or stopped runnable and queues it. It
    /// starts with the lag it stopped with when that was not positive.
    /// When it is the running thread, which was made runnable again
    /// before it stopped, it is queued when it stops instead. Returns
    /// whether a thread is running that the queue would now pick it
    /// before: it is eligible, with an earlier virtual deadline.
    pub fn enqueue(&mut self, id: T, entity: Entity) -> bool {
        if self.running.is_some_and(|(r, _)| r == id) {
            debug_assert!(self.rewoken.is_none(), "running thread was rewoken twice");
            self.rewoken = Some(id);
            return false;
        }
        let mut entity = entity;
        let lag = if entity.ran && entity.lag <= 0 {
            entity.lag
        } else {
            0
        };
        let others = self.runnable_weight();
        self.on_start(&mut entity, lag, others);
        let entity = self.insert(id, entity);
        self.running
            .is_some_and(|(_, r)| entity.v <= self.vtime && entity.vd < r.vd)
    }

    /// Queues the running thread again, under `id`, as it stays runnable.
    pub fn requeue(&mut self, id: T) {
        // A thread made runnable again while it ran stops before it can
        // be preempted, which takes the record.
        debug_assert!(
            self.rewoken.is_none(),
            "a running thread was made runnable again"
        );
        if let Some((_, entity)) = self.running.take() {
            self.insert(id, entity);
        }
    }

    /// Takes the running thread out, as it stopped being runnable, and
    /// returns its state with its lag kept. When it was made runnable
    /// again meanwhile, it is queued instead and `None` is returned.
    pub fn stop(&mut self) -> Option<Entity> {
        if let Some(id) = self.rewoken.take() {
            self.requeue(id);
            return None;
        }
        let (_, mut entity) = self.running.take()?;
        entity.lag = self.lag_of(&entity);
        let rest = self.runnable_weight();
        self.on_stop(entity.lag, rest);
        Some(entity)
    }

    /// Removes queued thread `id`, as it stopped being runnable, and
    /// returns its state with its lag kept.
    pub fn remove(&mut self, id: T) -> Option<Entity> {
        let idx = self.find_id(id)?;
        let (_, mut entity, _, _) = self.take_at(idx);
        entity.lag = self.lag_of(&entity);
        let rest = self.runnable_weight();
        self.on_stop(entity.lag, rest);
        Some(entity)
    }

    /// Gives queued thread `id` `weight`, as if it stopped and started
    /// again with the same lag, and returns whether it is queued.
    pub fn reweigh(&mut self, id: T, weight: u64) -> bool {
        let Some(idx) = self.find_id(id) else {
            return false;
        };
        let (id, mut entity, deadline, seq) = self.take_at(idx);
        let lag = self.lag_of(&entity);
        let rest = self.runnable_weight();
        self.on_stop(lag, rest);
        entity.weight = weight;
        self.on_start(&mut entity, lag, rest);
        entity.vd = entity.v + virt(entity.request, weight);
        let new_idx = self.alloc_node(id, entity, deadline, seq);
        self.rb_insert(new_idx);
        self.len += 1;
        self.total += weight;
        true
    }

    /// Gives the running thread `weight` in the same way, and returns
    /// whether there is one.
    pub fn reweigh_running(&mut self, weight: u64) -> bool {
        let Some((id, mut entity)) = self.running.take() else {
            return false;
        };
        let lag = self.lag_of(&entity);
        let rest = self.runnable_weight();
        self.on_stop(lag, rest);
        entity.weight = weight;
        self.on_start(&mut entity, lag, rest);
        entity.vd = entity.v + virt(entity.request, weight);
        self.running = Some((id, entity));
        true
    }

    /// The run time left until the earliest deadline of the queued
    /// threads, at least 1.
    fn until_due(&self) -> i64 {
        if self.root == NONE {
            i64::MAX
        } else {
            (self.nodes[self.root as usize].min_deadline - self.elapsed).max(1)
        }
    }

    /// Takes the thread to run next and makes it the running one: the
    /// one whose deadline came first if any has come, otherwise the
    /// eligible one with the earliest virtual deadline. The running
    /// thread must have been queued again or stopped first.
    pub fn pick(&mut self) -> Option<(T, Entity)> {
        debug_assert!(self.running.is_none());
        if self.root == NONE {
            return None;
        }
        let due = (self.nodes[self.root as usize].min_deadline <= self.elapsed)
            .then(|| self.find_min_deadline())
            .flatten();
        let idx = due
            .or_else(|| self.find_eligible())
            // Some thread is eligible, as the lags add up to zero; the one
            // furthest behind is taken should rounding hide it.
            .or_else(|| self.find_min_v())?;
        let (id, mut entity, _, _) = self.take_at(idx);
        entity.ran = true;
        if due.is_some() && entity.v > self.vtime {
            entity.request = MIN_SLICE;
        }
        self.running = Some((id, entity));
        Some((id, entity))
    }

    /// How long the running thread may run before the next thread's
    /// turn.
    pub fn slice(&self) -> i64 {
        let request = self.running.map_or(REQUEST_MAX, |(_, e)| e.request);
        request.min(self.until_due())
    }

    /// Accounts for `ran` nanoseconds that the running thread ran.
    pub fn charge(&mut self, ran: i64) {
        let ran = ran.max(0);
        let total = self.runnable_weight();
        if let Some((_, entity)) = &mut self.running {
            entity.v += virt(ran, entity.weight);
            self.vtime += virt(ran, total);
            self.elapsed += ran;
        }
    }

    /// The lag of runnable thread `id`, for tests.
    pub fn lag(&self, id: T) -> Option<i64> {
        let entity = match self.running {
            Some((r, e)) if r == id => e,
            _ => self.nodes[self.find_id(id)? as usize].entity,
        };
        Some((self.lag_of(&entity) >> SHIFT) as i64)
    }

    #[cfg(test)]
    fn verify_invariants(&self) {
        fn check<T: Copy + PartialEq>(
            fair: &Fair<T>,
            idx: u32,
            parent: u32,
            lo: Option<(i128, u64)>,
            hi: Option<(i128, u64)>,
        ) -> (usize, usize, i128, i64) {
            if idx == NONE {
                return (1, 0, i128::MAX, i64::MAX);
            }
            let n = &fair.nodes[idx as usize];
            assert!(n.live);
            assert_eq!(n.parent, parent);
            let k = n.key();
            if let Some(l) = lo {
                assert!(k > l);
            }

            if let Some(h) = hi {
                assert!(k < h);
            }
            if n.red {
                assert!(!fair.is_red(n.left));
                assert!(!fair.is_red(n.right));
            }
            let (bl, cl, vl, dl) = check(fair, n.left, idx, lo, Some(k));
            let (br, cr, vr, dr) = check(fair, n.right, idx, Some(k), hi);
            assert_eq!(bl, br);
            let min_v = n.entity.v.min(vl).min(vr);
            let min_d = n.deadline.min(dl).min(dr);
            assert_eq!(n.min_v, min_v);
            assert_eq!(n.min_deadline, min_d);
            (bl + usize::from(!n.red), cl + cr + 1, min_v, min_d)
        }
        assert!(!self.is_red(self.root));
        let (_, count, _, _) = check(self, self.root, NONE, None, None);
        assert_eq!(count, self.len);
        assert_eq!(self.len + self.free_count, self.nodes.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// The bound on lags.
    const LAG_MAX: i64 = 10_000_000;

    #[test]
    fn weights_follow_the_formula() {
        for p in 0..=32 {
            let expected = (1024.0 * 1.25f64.powi(p as i32 - 16)).round() as u64;
            assert_eq!(weight(p), expected, "priority {p}");
        }
    }

    #[test]
    fn rb_tree_invariants_and_scale_with_256_threads() {
        let mut fair = Fair::new();
        fair.try_reserve(256).unwrap();
        for i in 0..256u32 {
            fair.enqueue(i, Entity::new(i % (MAX_PRIORITY + 1)));
            if i % 16 == 15 {
                fair.verify_invariants();
            }
        }
        assert_eq!(fair.len(), 256);
        fair.verify_invariants();
        for step in 0..500u32 {
            let (id, _) = fair.pick().unwrap();
            let slice = fair.slice();
            fair.charge(slice / 2 + 1);
            if step % 3 == 0 {
                fair.requeue(id);
            } else {
                let e = fair.stop().unwrap();
                fair.enqueue(id, e);
            }

            if step % 5 == 0 {
                fair.reweigh((step * 17) % 256, weight(step % 32));
            }
            if step % 17 == 0 {
                fair.verify_invariants();
            }
        }
        for i in 0..256u32 {
            if fair.running.filter(|&(r, _)| r == i).is_some() {
                fair.stop();
            } else {
                fair.remove(i);
            }
            if i % 32 == 31 {
                fair.verify_invariants();
            }
        }
        assert!(fair.is_empty());
        fair.verify_invariants();
    }

    /// Checks that every runnable thread's lag is within the bound.
    fn check_lags(fair: &Fair<u32>, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            if let Some(lag) = fair.lag(id) {
                assert!(lag.abs() <= LAG_MAX, "thread {id} has lag {lag}");
            }
        }
    }

    /// Runs `priorities` for `duration` ns, all always runnable, and
    /// checks each thread's lag, its time against its share and the gaps
    /// between its runs.
    fn simulate(priorities: &[u32], duration: i64) {
        let n = priorities.len();
        let mut fair = Fair::new();
        let mut ran = vec![0i64; n];
        let mut last_end = vec![0i64; n];
        let mut max_gap = vec![0i64; n];
        for (i, &p) in priorities.iter().enumerate() {
            fair.enqueue(i as u32, Entity::new(p));
        }

        let total: u64 = priorities.iter().map(|&p| weight(p)).sum();
        let interval = wait_limit(n);
        let mut now = 0i64;
        while now < duration {
            let (id, _) = fair.pick().unwrap();
            let id = id as usize;
            let slice = fair.slice();
            max_gap[id] = max_gap[id].max(now - last_end[id]);
            now += slice;
            ran[id] += slice;
            last_end[id] = now;
            fair.charge(slice);
            check_lags(&fair, 0..n as u32);
            fair.requeue(id as u32);
            for (j, &p) in priorities.iter().enumerate() {
                let share = (i128::from(now) * i128::from(weight(p)) / i128::from(total)) as i64;
                assert!(
                    (ran[j] - share).abs() <= LAG_MAX,
                    "thread {j} at {now}: ran {} for a share of {share}",
                    ran[j]
                );
            }
        }

        // Threads whose deadlines come together start 1 ns apart.
        for (j, &gap) in max_gap.iter().enumerate() {
            assert!(gap <= interval + n as i64, "thread {j} waited {gap} ns");
        }
    }

    #[test]
    fn shares_by_weight() {
        simulate(&[16, 16], 1_000_000_000);
        simulate(&[16, 17, 20], 1_000_000_000);
        simulate(&[0, 31], 1_000_000_000);
    }

    #[test]
    fn holds_for_many_mixes_of_priorities() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..50 {
            let n = 1 + (next() % 24) as usize;
            let priorities: Vec<u32> = (0..n).map(|_| (next() % 32) as u32).collect();
            simulate(&priorities, 300_000_000);
        }
    }

    /// Runs the next thread for its slice, or for `ran` if that is
    /// shorter, then queues it again, or stops it when `block` is set and
    /// returns its state.
    fn run(fair: &mut Fair<u32>, ran: Option<i64>, block: bool) -> (u32, i64, Option<Entity>) {
        let (id, _) = fair.pick().unwrap();
        let slice = fair.slice();
        let ran = ran.map_or(slice, |r| r.min(slice));
        fair.charge(ran);
        if block {
            (id, ran, fair.stop())
        } else {
            fair.requeue(id);
            (id, ran, None)
        }
    }

    #[test]
    fn keeps_lags_bounded_while_a_thread_keeps_blocking() {
        // Threads 0 to 2 are always runnable; thread 3 runs, blocks and
        // is woken again after the next run, over and over.
        let mut fair = Fair::new();
        for (id, p) in [(0, 16), (1, 25), (2, 10), (3, 16)] {
            fair.enqueue(id, Entity::new(p));
        }
        let mut sleeping = None;
        for _ in 0..20_000 {
            let (id, _) = fair.pick().unwrap();
            fair.charge(fair.slice());
            let stopped = if id == 3 {
                fair.stop()
            } else {
                fair.requeue(id);
                None
            };
            if let Some(e) = sleeping.take() {
                fair.enqueue(3, e);
            }
            sleeping = stopped;
            check_lags(&fair, 0..4);
        }
    }

    #[test]
    fn gives_no_credit_for_blocked_time() {
        let mut fair = Fair::new();
        fair.enqueue(1, Entity::new(16));
        fair.enqueue(2, Entity::new(16));
        // Thread 1 runs a little and blocks, then thread 2 runs alone for
        // a second.
        let (first, _, _) = run(&mut fair, Some(1_000), true);
        let blocked = if first == 1 { 1 } else { 2 };
        let stopped = fair.lag(blocked);
        assert!(stopped.is_none());
        let other = 3 - blocked;
        for _ in 0..300 {
            run(&mut fair, None, false);
        }

        // A blocked thread that was ahead keeps that; one that was behind
        // starts again at zero.
        let mut ahead = Entity::new(16);
        ahead.ran = true;
        ahead.lag = -2_000_000 << SHIFT;
        fair.enqueue(blocked, ahead);
        let lag = fair.lag(blocked).unwrap();
        assert!((-2_000_000..-900_000).contains(&lag), "lag {lag}");
        let _ = fair.remove(blocked);
        let mut behind = ahead;
        behind.lag = 5_000_000 << SHIFT;
        fair.enqueue(blocked, behind);
        assert_eq!(fair.lag(blocked), Some(0));
        check_lags(&fair, [other]);
    }

    #[test]
    fn bounds_the_wait_when_the_queue_shrinks() {
        let mut fair = Fair::new();
        for id in [1, 2, 3, 4] {
            fair.enqueue(id, Entity::new(16));
        }
        // Three threads run whole slices and block; the fourth waits no
        // more than one period.
        let mut waited = 0;
        let mut ran_ids = Vec::new();
        for _ in 0..3 {
            let (id, ran, _) = run(&mut fair, None, true);
            ran_ids.push(id);
            waited += ran;
        }
        assert!(waited <= wait_limit(4), "waited {waited} ns");
        check_lags(&fair, 1..=4);
    }

    #[test]
    fn handles_a_weight_change_as_a_stop_and_a_start() {
        let mut fair = Fair::new();
        for id in [1, 2, 3] {
            fair.enqueue(id, Entity::new(16));
        }
        for _ in 0..10 {
            run(&mut fair, None, false);
        }
        let queued = (1..=3).find(|&id| fair.lag(id).is_some()).unwrap();
        let before = fair.lag(queued).unwrap();
        assert!(fair.reweigh(queued, weight(25)));
        // The thread keeps its lag up to the share of it that the moved
        // virtual time takes back.
        let after = fair.lag(queued).unwrap();
        assert!(
            (after - before).abs() <= before.abs(),
            "{before} -> {after}"
        );
        for _ in 0..1000 {
            run(&mut fair, None, false);
            check_lags(&fair, 1..=3);
        }
    }

    #[test]
    fn handles_a_weight_change_of_the_running_thread() {
        let mut fair = Fair::new();
        for id in [1, 2, 3] {
            fair.enqueue(id, Entity::new(16));
        }
        for _ in 0..10 {
            run(&mut fair, None, false);
        }

        assert!(!fair.reweigh_running(weight(25)));
        let (id, _) = fair.pick().unwrap();
        fair.charge(fair.slice() / 2);
        let before = fair.lag(id).unwrap();
        assert!(fair.reweigh_running(weight(25)));
        let after = fair.lag(id).unwrap();
        assert!(
            (after - before).abs() <= before.abs(),
            "{before} -> {after}"
        );
        fair.charge(fair.slice());
        fair.requeue(id);
        // The heavier thread now gets the larger share.
        let mut ran = [0i64; 4];
        for _ in 0..3000 {
            let (id, ran_now, _) = run(&mut fair, None, false);
            ran[id as usize] += ran_now;
            check_lags(&fair, 1..=3);
        }
        let others = ran
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != 0 && i as u32 != id);
        assert!(others.into_iter().all(|(_, &r)| ran[id as usize] > 2 * r));
    }

    #[test]
    fn queues_the_running_thread_woken_before_it_stops() {
        let mut fair = Fair::new();
        fair.enqueue(1, Entity::new(16));
        let (id, _) = fair.pick().unwrap();
        fair.charge(1_000);
        // Woken while it still runs, as by an interrupt before it
        // switched out.
        fair.enqueue(id, Entity::new(16));
        assert!(fair.stop().is_none());
        assert_eq!(fair.len(), 1);
        assert_eq!(fair.pick().map(|(id, _)| id), Some(1));
    }

    #[test]
    fn tells_when_a_queued_thread_comes_before_the_running_one() {
        let mut fair = Fair::new();
        // No thread runs yet.
        assert!(!fair.enqueue(1, Entity::new(16)));
        let (running, _) = fair.pick().unwrap();
        fair.charge(1_000);
        // One of the same weight gets the same request from a later
        // virtual time, so a later virtual deadline.
        assert!(!fair.enqueue(2, Entity::new(16)));
        // A heavier one gets an earlier one.
        assert!(fair.enqueue(3, Entity::new(31)));
        // One that stopped ahead of its share is not eligible.
        let mut ahead = Entity::new(31);
        ahead.ran = true;
        ahead.lag = -1_000_000 << SHIFT;
        assert!(!fair.enqueue(4, ahead));
        // The running thread itself is queued only when it stops.
        assert!(!fair.enqueue(running, Entity::new(31)));
    }

    #[test]
    fn picks_a_thread_alone_again_when_it_yields() {
        let mut fair = Fair::new();
        fair.enqueue(1, Entity::new(16));
        for _ in 0..100 {
            let (id, _) = fair.pick().unwrap();
            assert_eq!(id, 1);
            fair.charge(1_000);
            fair.requeue(id);
        }
    }

    #[test]
    fn lets_a_queued_thread_run_when_the_running_one_yields() {
        let mut fair = Fair::new();
        fair.enqueue(1, Entity::new(16));
        let (first, _) = fair.pick().unwrap();
        fair.charge(1_000);
        fair.enqueue(2, Entity::new(16));
        // A yield after a short run, far from the end of the slice.
        fair.charge(1_000);
        fair.requeue(first);
        assert_eq!(fair.pick().map(|(id, _)| id), Some(2));
    }

    /// Threads that each run briefly and yield, as when they wait for one
    /// another, take turns within a few picks, whatever their run times,
    /// and their lags stay bounded.
    #[test]
    fn hands_the_processor_round_when_threads_keep_yielding() {
        for (n, priorities) in [&[16, 16][..], &[16, 16, 16], &[10, 16, 20]]
            .into_iter()
            .enumerate()
        {
            let mut fair = Fair::new();
            for (id, &p) in priorities.iter().enumerate() {
                fair.enqueue(id as u32, Entity::new(p));
            }

            let mut last = None;
            let mut repeats = 0;
            for step in 0..10_000i64 {
                let (id, _) = fair.pick().unwrap();
                if last == Some(id) {
                    repeats += 1;
                    assert!(repeats < 8, "mix {n}: thread {id} kept the processor");
                } else {
                    repeats = 0;
                }
                last = Some(id);
                // Runs of 1 µs to 20 µs that vary from turn to turn.
                fair.charge(1_000 + (step * 7_919) % 19_000);
                fair.requeue(id);
                check_lags(&fair, 0..priorities.len() as u32);
            }
        }
    }
}
