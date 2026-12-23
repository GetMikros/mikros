//! The answer to a call that is sent: a future that any executor can poll
//! and that a thread can wait on with a time limit (MIKSPEC-0109.R1).

use crate::error::Error;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

#[derive(Default)]
struct State {
    result: Option<Result<(), Error>>,
    waker: Option<Waker>,
}

#[derive(Default)]
struct Slot {
    state: Mutex<State>,
    done: Condvar,
}

/// The answer, which completes when the call is answered.
pub struct Reply(Arc<Slot>);

/// The way to give the answer. Dropping it without an answer completes the
/// reply with `UNAVAILABLE`, as a channel that closes does.
pub struct ReplyTx(Option<Arc<Slot>>);

impl Reply {
    /// A reply that is answered already.
    pub fn ready(result: Result<(), Error>) -> Reply {
        let (tx, reply) = Reply::pending();
        tx.send(result);
        reply
    }

    pub fn pending() -> (ReplyTx, Reply) {
        let slot = Arc::new(Slot::default());
        (ReplyTx(Some(slot.clone())), Reply(slot))
    }

    /// Waits for the answer for `limit`, which fails with `UNAVAILABLE`
    /// when it takes longer, whether or not the change was applied.
    pub fn wait_timeout(self, limit: Duration) -> Result<(), Error> {
        let state = self.0.state.lock().expect("a reply's state");
        let (mut state, _) = self
            .0
            .done
            .wait_timeout_while(state, limit, |s| s.result.is_none())
            .expect("a reply's state");
        state.result.take().unwrap_or(Err(Error::Unavailable))
    }
}

impl Future for Reply {
    type Output = Result<(), Error>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.state.lock().expect("a reply's state");
        match state.result.take() {
            Some(result) => Poll::Ready(result),
            None => {
                state.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl ReplyTx {
    pub fn send(mut self, result: Result<(), Error>) {
        if let Some(slot) = self.0.take() {
            complete(&slot, result);
        }
    }
}

impl Drop for ReplyTx {
    fn drop(&mut self) {
        if let Some(slot) = self.0.take() {
            complete(&slot, Err(Error::Unavailable));
        }
    }
}

fn complete(slot: &Slot, result: Result<(), Error>) {
    let waker = {
        let mut state = slot.state.lock().expect("a reply's state");
        state.result = Some(result);
        state.waker.take()
    };
    slot.done.notify_all();
    if let Some(waker) = waker {
        waker.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::Wake;

    struct Flag(Mutex<bool>);

    impl Wake for Flag {
        fn wake(self: Arc<Self>) {
            *self.0.lock().unwrap() = true;
        }
    }

    fn poll_once(reply: &mut Reply, flag: &Arc<Flag>) -> Poll<Result<(), Error>> {
        let waker = Waker::from(flag.clone());
        Pin::new(reply).poll(&mut Context::from_waker(&waker))
    }

    #[test]
    fn an_answer_completes_the_future_and_wakes_it() {
        let flag = Arc::new(Flag(Mutex::new(false)));
        let (tx, mut reply) = Reply::pending();
        assert_eq!(poll_once(&mut reply, &flag), Poll::Pending);

        tx.send(Err(Error::NotAllowed));
        assert!(*flag.0.lock().unwrap());
        assert_eq!(
            poll_once(&mut reply, &flag),
            Poll::Ready(Err(Error::NotAllowed))
        );
    }

    #[test]
    fn a_ready_reply_completes_at_once() {
        let flag = Arc::new(Flag(Mutex::new(false)));
        assert_eq!(
            poll_once(&mut Reply::ready(Ok(())), &flag),
            Poll::Ready(Ok(()))
        );
    }

    #[test]
    fn a_dropped_sender_fails_with_unavailable() {
        let (tx, reply) = Reply::pending();
        drop(tx);
        assert_eq!(
            reply.wait_timeout(Duration::from_secs(1)),
            Err(Error::Unavailable)
        );
    }

    #[test]
    fn waiting_gives_the_answer_from_another_thread_or_times_out() {
        let (tx, reply) = Reply::pending();
        let thread = std::thread::spawn(move || tx.send(Ok(())));
        assert_eq!(reply.wait_timeout(Duration::from_secs(5)), Ok(()));
        thread.join().unwrap();

        let (_tx, slow) = Reply::pending();
        assert_eq!(
            slow.wait_timeout(Duration::from_millis(20)),
            Err(Error::Unavailable)
        );
    }
}
