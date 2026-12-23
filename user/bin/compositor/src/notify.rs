//! A notice that tasks of the one thread wait for.

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::task::{Poll, Waker};

/// Completes the wait of `changed` after the next `notify`, or at once
/// when one came since the last wait.
#[derive(Default)]
pub struct Notify {
    waiters: RefCell<Vec<Waker>>,
    pending: Cell<bool>,
}

impl Notify {
    pub async fn changed(&self) {
        poll_fn(|cx| {
            if self.pending.replace(false) {
                return Poll::Ready(());
            }
            let mut waiters = self.waiters.borrow_mut();

            // A task that polls again before a notice keeps one waker.
            if !waiters.iter().any(|w| w.will_wake(cx.waker())) {
                waiters.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await
    }

    pub fn notify(&self) {
        self.pending.set(true);
        for waker in self.waiters.take() {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Wake};

    /// A task that counts how often it is woken.
    #[derive(Default)]
    struct Task {
        woken: AtomicUsize,
    }

    impl Wake for Task {
        fn wake(self: Arc<Self>) {
            self.woken.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn poll_once(notify: &Notify, task: &Arc<Task>) -> Poll<()> {
        let waker = Waker::from(task.clone());
        let mut cx = Context::from_waker(&waker);
        pin!(notify.changed()).as_mut().poll(&mut cx)
    }

    #[test]
    fn a_notice_before_the_wait_completes_it_once() {
        let notify = Notify::default();
        let task = Arc::new(Task::default());

        notify.notify();
        notify.notify();

        assert_eq!(poll_once(&notify, &task), Poll::Ready(()));
        assert_eq!(poll_once(&notify, &task), Poll::Pending);
    }

    #[test]
    fn a_notice_wakes_the_task_that_waits() {
        let notify = Notify::default();
        let task = Arc::new(Task::default());

        assert_eq!(poll_once(&notify, &task), Poll::Pending);
        assert_eq!(task.woken.load(Ordering::SeqCst), 0);

        notify.notify();

        assert_eq!(task.woken.load(Ordering::SeqCst), 1);
        assert_eq!(poll_once(&notify, &task), Poll::Ready(()));
    }

    #[test]
    fn a_task_that_polls_again_is_woken_once() {
        let notify = Notify::default();
        let task = Arc::new(Task::default());

        for _ in 0..3 {
            assert_eq!(poll_once(&notify, &task), Poll::Pending);
        }
        notify.notify();

        assert_eq!(task.woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn every_task_that_waits_is_woken() {
        let notify = Notify::default();
        let first = Arc::new(Task::default());
        let second = Arc::new(Task::default());

        assert_eq!(poll_once(&notify, &first), Poll::Pending);
        assert_eq!(poll_once(&notify, &second), Poll::Pending);
        notify.notify();

        assert_eq!(first.woken.load(Ordering::SeqCst), 1);
        assert_eq!(second.woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_notice_is_not_kept_for_the_next_one() {
        let notify = Notify::default();
        let task = Arc::new(Task::default());

        notify.notify();
        assert_eq!(poll_once(&notify, &task), Poll::Ready(()));

        assert_eq!(poll_once(&notify, &task), Poll::Pending);
        notify.notify();
        assert_eq!(task.woken.load(Ordering::SeqCst), 1);
    }
}
