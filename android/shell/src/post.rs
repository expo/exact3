//! Main-thread to frame-thread text command inbox and surface record callback
//! for embedded Contract HUD hosting on Android (LLP 1221.000 D4.3).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const MAX_POSTS: usize = 128;
const MAX_POST_BYTES: usize = 64 * 1024;

/// Callback invoked on the frame thread whenever a newer HUD JSON record is ready.
pub type RecordSink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
struct State {
    queue: VecDeque<(u64, Box<str>)>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Bounded FIFO inbox carrying Contract `postMessage` text commands from the
/// Android UI/owner thread to the Vulkan frame thread.
#[derive(Clone, Default)]
pub struct PostInbox {
    state: Arc<Mutex<State>>,
}

impl PostInbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a timestamped text message and wake the frame thread if bound.
    /// Returns `false` if the message exceeds bounds or the queue is full.
    pub fn push(&self, at_ns: u64, text: Box<str>) -> bool {
        if text.len() > MAX_POST_BYTES {
            return false;
        }
        let wake = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.queue.len() >= MAX_POSTS {
                return false;
            }
            guard.queue.push_back((at_ns, text));
            guard.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
        true
    }

    /// Re-insert an unsent message at the front so ordering is preserved.
    pub fn push_front(&self, at_ns: u64, text: Box<str>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.queue.push_front((at_ns, text));
    }

    /// Register the frame-thread wake callback; immediately wakes if messages are waiting.
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        let has_pending = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.wake = Some(wake.clone());
            !guard.queue.is_empty()
        };
        if has_pending {
            wake();
        }
    }

    /// Drain all queued messages in FIFO order into `out`.
    pub fn drain(&self, out: &mut Vec<(u64, Box<str>)>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        out.extend(guard.queue.drain(..));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn post_inbox_queues_wakes_and_drains_fifo() {
        let inbox = PostInbox::new();
        assert!(inbox.push(10, "act".into()));
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        inbox.set_wake(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(inbox.push(20, "water".into()));
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        let mut out = Vec::new();
        inbox.drain(&mut out);
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].0, &*out[0].1), (10, "act"));
        assert_eq!((out[1].0, &*out[1].1), (20, "water"));
    }

    #[test]
    fn seeded_oversized_or_full_inbox_is_refused() {
        let inbox = PostInbox::new();
        let big = "x".repeat(MAX_POST_BYTES + 1).into_boxed_str();
        assert!(!inbox.push(1, big));
        for i in 0..MAX_POSTS {
            assert!(inbox.push(i as u64, "ok".into()));
        }
        assert!(!inbox.push(999, "overflow".into()));
    }
}
