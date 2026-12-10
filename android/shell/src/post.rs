//! Main-thread to frame-thread text command inbox and surface record callback
//! for embedded Contract HUD hosting on Android (LLP 1221.000 D4.3, LLP 1225.004 D1).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Maximum queued + in-flight commands held by [`PostInbox`].
pub const MAX_POSTS: usize = 128;
/// Maximum UTF-8 byte length of a single text command.
pub const MAX_POST_BYTES: usize = 64 * 1024;

/// Callback invoked on the frame thread whenever a newer HUD JSON record is ready.
pub type RecordSink = Arc<dyn Fn(&str) + Send + Sync>;

/// Callback shaping one UTF-8 line at `size_px` (`bold`) into packed `"EXSL"` bytes.
pub type ShapeLineFn = Arc<dyn Fn(&str, f32, bool) -> Option<Vec<u8>> + Send + Sync>;

/// Callback rasterizing one `(face_index, gid, size_px)` glyph into packed `"EXOG"` bytes.
pub type RasterizeGlyphFn = Arc<dyn Fn(u32, u16, f32) -> Option<Vec<u8>> + Send + Sync>;

/// Session-scoped Android OS text shaping & glyph rasterization callbacks (`P12`: owned per
/// `ExactWorldSurface`, zero process-wide state).
#[derive(Clone)]
pub struct OsTextCallbacks {
    pub shape_line: ShapeLineFn,
    pub rasterize_glyph: RasterizeGlyphFn,
}

/// Maximum pending haptic cues buffered before Android drains them over JNI (`LLP 1226.002 D3`).
pub const MAX_PENDING_HAPTICS: usize = 32;

/// One cross-host haptic cue matching `exact_game_host::WorldHaptic`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HapticCue {
    pub kind: u8,
    pub intensity: f32,
    pub sharpness: f32,
}

#[derive(Default)]
struct HapticState {
    queue: VecDeque<HapticCue>,
    on_available: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Bounded FIFO haptic queue between the frame thread and `ExactWorldSurface` (`LLP 1226.002 D3`).
#[derive(Clone, Default)]
pub struct HapticInbox(Arc<Mutex<HapticState>>);

impl HapticInbox {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_notify(notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self(Arc::new(Mutex::new(HapticState {
            queue: VecDeque::new(),
            on_available: Some(notify),
        })))
    }

    /// Enqueues cues in FIFO order up to [`MAX_PENDING_HAPTICS`], waking Android once if nonempty.
    pub fn push_batch(&self, cues: &[HapticCue]) -> usize {
        if cues.is_empty() {
            return 0;
        }
        let notify = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let mut pushed = 0usize;
            for &cue in cues {
                if state.queue.len() >= MAX_PENDING_HAPTICS {
                    break;
                }
                state.queue.push_back(cue);
                pushed += 1;
            }
            if pushed == 0 {
                return 0;
            }
            (pushed, state.on_available.clone())
        };
        if let Some(cb) = notify.1 {
            cb();
        }
        notify.0
    }

    /// Drains up to `limit` queued cues in FIFO order into `out`, returning the count written.
    pub fn drain_into(&self, out: &mut Vec<HapticCue>, limit: usize) -> usize {
        out.clear();
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let n = state.queue.len().min(limit);
        for _ in 0..n {
            if let Some(cue) = state.queue.pop_front() {
                out.push(cue);
            }
        }
        out.len()
    }

    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Typed enqueue outcome returned across JNI to Kotlin (`ExactWorldSurface`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum PostStatus {
    /// Command was enqueued (within `MAX_POSTS` and `MAX_POST_BYTES`).
    Accepted = 0,
    /// Queued + in-flight commands are at `MAX_POSTS`; retry on next wake.
    Full = 1,
    /// Command exceeds `MAX_POST_BYTES` (or null/invalid); reject without retrying.
    Oversized = 2,
    /// Inbox is permanently closed (world ended or destroyed); stop retrying.
    Closed = 3,
}

#[derive(Default)]
struct State {
    queue: VecDeque<(u64, Box<str>)>,
    in_flight: usize,
    closed: bool,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Bounded transactional FIFO inbox carrying Contract `postMessage` text
/// commands from the Android UI/owner thread to the Vulkan frame thread.
///
/// Capacity invariant: `queue.len() + in_flight <= MAX_POSTS` at all times,
/// even while the frame thread holds an in-flight batch and concurrently
/// running producers attempt to enqueue additional commands.
#[derive(Clone, Default)]
pub struct PostInbox {
    state: Arc<Mutex<State>>,
}

impl PostInbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a timestamped text message and wake the frame thread if bound.
    /// Invokes `wake` strictly after releasing the inbox mutex.
    pub fn try_push(&self, at_ns: u64, text: Box<str>) -> PostStatus {
        let wake = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.closed {
                return PostStatus::Closed;
            }
            if text.len() > MAX_POST_BYTES {
                return PostStatus::Oversized;
            }
            if guard.queue.len() + guard.in_flight >= MAX_POSTS {
                return PostStatus::Full;
            }
            guard.queue.push_back((at_ns, text));
            guard.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
        PostStatus::Accepted
    }

    /// Convenience boolean wrapper around [`Self::try_push`].
    pub fn push(&self, at_ns: u64, text: Box<str>) -> bool {
        self.try_push(at_ns, text) == PostStatus::Accepted
    }

    /// Permanently closes the inbox so future pushes return [`PostStatus::Closed`].
    pub fn close(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        guard.queue.clear();
        guard.wake = None;
    }

    /// Register the frame-thread wake callback; immediately wakes if messages are waiting.
    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        let has_pending = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.closed {
                return;
            }
            guard.wake = Some(wake.clone());
            !guard.queue.is_empty()
        };
        if has_pending {
            wake();
        }
    }

    /// Takes all queued messages in FIFO order while reserving their capacity
    /// as `in_flight` until [`Self::finish_batch`] commits or returns them.
    pub fn take_batch(&self, out: &mut Vec<(u64, Box<str>)>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        debug_assert_eq!(
            guard.in_flight, 0,
            "finish_batch must complete before next take_batch"
        );
        let taken = guard.queue.len();
        out.extend(guard.queue.drain(..));
        guard.in_flight += taken;
    }

    /// Finishes an in-flight batch taken by [`Self::take_batch`], prepending any
    /// unsent tail in original FIFO order while keeping `queue.len() <= MAX_POSTS`.
    /// When `rearm_wake` is true and pending items remain, invokes `wake` after
    /// dropping the mutex.
    pub fn finish_batch(&self, unsent: Vec<(u64, Box<str>)>, rearm_wake: bool) {
        let wake = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.in_flight = 0;
            if !guard.closed && !unsent.is_empty() {
                for item in unsent.into_iter().rev() {
                    guard.queue.push_front(item);
                }
            }
            debug_assert!(guard.queue.len() <= MAX_POSTS);
            if rearm_wake && !guard.closed && !guard.queue.is_empty() {
                guard.wake.clone()
            } else {
                None
            }
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    /// Total occupied slots (`queued + in_flight`).
    pub fn occupied(&self) -> usize {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.queue.len() + guard.in_flight
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn post_inbox_queues_wakes_and_drains_fifo() {
        let inbox = PostInbox::new();
        assert_eq!(inbox.try_push(10, "act".into()), PostStatus::Accepted);
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        inbox.set_wake(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(inbox.try_push(20, "water".into()), PostStatus::Accepted);
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        let mut out = Vec::new();
        inbox.take_batch(&mut out);
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].0, &*out[0].1), (10, "act"));
        assert_eq!((out[1].0, &*out[1].1), (20, "water"));
        inbox.finish_batch(Vec::new(), false);
        assert_eq!(inbox.occupied(), 0);
    }

    #[test]
    fn transactional_batch_holds_capacity_bound_fifo_timestamps_and_rearms_outside_lock() {
        let inbox = PostInbox::new();
        let wake_inbox = inbox.clone();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_c = wakes.clone();
        inbox.set_wake(Arc::new(move || {
            let _ = wake_inbox.occupied();
            wakes_c.fetch_add(1, Ordering::SeqCst);
        }));

        for i in 0..MAX_POSTS {
            assert_eq!(
                inbox.try_push(1000 + i as u64, format!("cmd-{i}").into_boxed_str()),
                PostStatus::Accepted
            );
        }
        assert_eq!(inbox.try_push(9999, "overflow".into()), PostStatus::Full);
        assert_eq!(inbox.occupied(), MAX_POSTS);

        let mut batch = Vec::new();
        inbox.take_batch(&mut batch);
        assert_eq!(batch.len(), MAX_POSTS);
        assert_eq!(inbox.occupied(), MAX_POSTS);
        assert_eq!(
            inbox.try_push(9999, "during-flight".into()),
            PostStatus::Full
        );

        let unsent = batch.split_off(40);
        let wakes_before = wakes.load(Ordering::SeqCst);
        inbox.finish_batch(unsent, true);
        assert_eq!(wakes.load(Ordering::SeqCst), wakes_before + 1);
        assert_eq!(inbox.occupied(), MAX_POSTS - 40);

        for i in 0..40 {
            assert_eq!(
                inbox.try_push(2000 + i as u64, format!("new-{i}").into_boxed_str()),
                PostStatus::Accepted
            );
        }
        assert_eq!(inbox.occupied(), MAX_POSTS);
        assert_eq!(inbox.try_push(3000, "extra".into()), PostStatus::Full);

        let mut next = Vec::new();
        inbox.take_batch(&mut next);
        assert_eq!(next.len(), MAX_POSTS);
        for i in 0..(MAX_POSTS - 40) {
            assert_eq!(next[i].0, 1000 + (40 + i) as u64);
            assert_eq!(&*next[i].1, format!("cmd-{}", 40 + i));
        }
        for i in 0..40 {
            assert_eq!(next[MAX_POSTS - 40 + i].0, 2000 + i as u64);
            assert_eq!(&*next[MAX_POSTS - 40 + i].1, format!("new-{i}"));
        }
        inbox.finish_batch(Vec::new(), false);
        assert_eq!(inbox.occupied(), 0);
    }

    #[test]
    fn oversized_and_closed_statuses_are_distinct() {
        let inbox = PostInbox::new();
        let huge = "x".repeat(MAX_POST_BYTES + 1).into_boxed_str();
        assert_eq!(inbox.try_push(1, huge), PostStatus::Oversized);
        assert_eq!(inbox.try_push(2, "ok".into()), PostStatus::Accepted);

        inbox.close();
        assert_eq!(inbox.try_push(3, "after-close".into()), PostStatus::Closed);
        assert_eq!(inbox.occupied(), 0);
    }

    /// Regression (LLP 1239): only the `close(...)` lifecycle adapter (`nativeDestroy`)
    /// may close `activity.posts`; `stamp(...)` (`nativeStart`/`nativeResume`/`nativeWindowFocus`)
    /// must never close `activity.posts` on startup or focus changes.
    #[test]
    fn android_stamp_adapter_never_closes_post_inbox() {
        let src = include_str!("android.rs");
        let stamp_start = src
            .find("($name:ident, stamp(")
            .expect("stamp macro arm in android.rs");
        let close_start = src
            .find("($name:ident, close(")
            .expect("close macro arm in android.rs");
        assert!(stamp_start < close_start);
        let stamp_arm = &src[stamp_start..close_start];
        assert!(
            !stamp_arm.contains("posts.close()"),
            "stamp(...) lifecycle arm must not close PostInbox; only close(...) / nativeDestroy may"
        );
        let close_end = src[close_start..]
            .find("($name:ident, event(")
            .map(|rel| close_start + rel)
            .unwrap_or(src.len());
        let close_arm = &src[close_start..close_end];
        assert!(
            close_arm.contains("posts.close()"),
            "close(...) / nativeDestroy arm must close PostInbox"
        );
    }
}
