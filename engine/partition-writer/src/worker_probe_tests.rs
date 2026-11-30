//! What the worker's checks read of its inbox and the mutations they make there: when the
//! thread waits for a post, when the worker is being dropped, a seed, and admission
//! opened early.

use super::{State, Worker};
use crate::session_tests::BOUND;
use crate::tests::Seed;

impl<C> Worker<C> {
    /// A wait, within [`BOUND`], until the worker is being dropped; true if it was.
    pub(crate) fn stopping(&self) -> impl Fn() -> bool + Send + 'static
    where
        C: Send + 'static,
    {
        let inbox = self.inbox.clone();
        move || {
            let state = inbox.lock();
            let wait = |s: &mut State<C>| !s.stop;
            let waited = inbox.changed.wait_timeout_while(state, BOUND, wait);
            !waited.unwrap().1.timed_out()
        }
    }

    /// Wait until the thread waits for a post after `answers` answers; false after
    /// [`BOUND`], a bound that only ends a test that would otherwise hang.
    pub(crate) fn parked_after(&self, answers: usize) -> bool {
        let state = self.inbox.lock();
        let wait = |s: &mut State<C>| !s.parks.contains(&answers);
        let waited = self.inbox.changed.wait_timeout_while(state, BOUND, wait);
        !waited.unwrap().1.timed_out()
    }

    /// Arm a seed of the worker's own decisions: the join and blocking with slices owed.
    pub(crate) fn seed(&self, seed: Seed) {
        self.inbox.lock().seed = seed;
    }

    /// Whether another thread holds the inbox's lock, asked from wherever it is called.
    pub(crate) fn locked(&self) -> impl Fn() -> bool + Send + Sync + 'static
    where
        C: Send + 'static,
    {
        let inbox = self.inbox.clone();
        move || inbox.state.try_lock().is_err()
    }

    /// How many times the thread rested between idle slices.
    pub(crate) fn rests(&self) -> usize {
        self.inbox.lock().rests
    }

    /// The worker's thread.
    pub(crate) fn thread_id(&self) -> std::thread::ThreadId {
        self.thread
            .as_ref()
            .expect("a running worker")
            .thread()
            .id()
    }

    /// Wait until the thread has ended; false after [`BOUND`].
    pub(crate) fn ended_within(&self, bound: std::time::Duration) -> bool {
        let thread = self.thread.as_ref().expect("a started worker");
        let until = std::time::Instant::now() + bound;
        while !thread.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        thread.is_finished()
    }

    /// The seed of early admission: posts are taken before the launch has succeeded.
    pub(crate) fn admit(&self) {
        self.inbox.lock().admitting = true;
    }
}
