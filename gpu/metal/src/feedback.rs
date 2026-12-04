//! A drawable can answer before commit, out of order, or after its slot was retired.
use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Three command buffers in flight and one late drawable.
pub(super) const LIMIT: usize = 4;
/// How long a presented handler is waited for, in nanoseconds.
const HANDLER_WAIT: u64 = 2_000_000_000;

struct Entry {
    key: u64,
    submission: Option<(SubmissionId, u32)>,
    /// When a poll answers for a handler that has not run, on the display's clock.
    expires: u64,
    answer: Option<Presentation>,
}
struct Slots {
    next: u64,
    entries: VecDeque<Entry>,
    evictions: u64,
    /// The frame executor's interrupt, whose wake a presented handler tells of
    /// its answer.
    ready: Option<Arc<ffi::Interrupt>>,
}
impl Default for Slots {
    fn default() -> Self {
        Self {
            next: 0,
            entries: VecDeque::with_capacity(LIMIT + 1),
            evictions: 0,
            ready: None,
        }
    }
}

/// The display's clock now, in nanoseconds: the one update targets and
/// presented times are read on (`CACurrentMediaTime`).
pub(super) fn now() -> u64 {
    nanos(ffi::media_time()).unwrap_or(0)
}
/// Seconds on the display's clock as its nanoseconds; none for a time that is
/// negative or no number.
pub(super) fn nanos(seconds: f64) -> Option<u64> {
    let time = Duration::try_from_secs_f64(seconds).ok()?;
    u64::try_from(time.as_nanos()).ok()
}
type Shared = Arc<Mutex<Slots>>;

/// During encoding one provisional slot can receive a callback. A failed
/// encode drops it. Only commit gives it a submission id.
pub(super) struct Ticket {
    shared: Shared,
    key: u64,
    committed: bool,
}
impl Ticket {
    pub fn callback(&self) -> impl Fn(Option<f64>) + Send + Sync + 'static {
        let slots = Arc::downgrade(&self.shared);
        let key = self.key;
        move |seconds| {
            let Some(shared) = slots.upgrade() else {
                return;
            };
            let mut slots = shared.lock().unwrap_or_else(|e| e.into_inner());
            let Some(index) = slots
                .entries
                .iter()
                .position(|p| p.key == key && p.answer.is_none())
            else {
                return;
            };
            let mut entry = slots.entries.remove(index).unwrap();
            entry.answer = Some(match seconds.and_then(nanos) {
                Some(at) if at > 0 => Presentation::Presented { at },
                _ if seconds.is_none() => Presentation::NotReported,
                _ => Presentation::PresentSkipped,
            });
            // A picture answered before its commit is the commit's own reply:
            // only one committed is a poll's, of its submission's generation.
            let committed = entry.submission;
            // Ready entries follow callback order. Unanswered entries retain submission order.
            slots.entries.push_back(entry);
            let ready = slots.ready.clone();
            drop(slots);
            if let (Some(ready), Some((_, generation))) = (ready, committed) {
                ready.replied(generation);
            }
        }
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut slots = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .entries
            .retain(|p| p.key != self.key || p.submission.is_some());
    }
}

#[derive(Default)]
pub(super) struct Feedback(Option<Shared>);
impl Feedback {
    pub fn ticket(&mut self) -> Ticket {
        let shared = self.0.get_or_insert_default().clone();
        let mut slots = shared.lock().unwrap_or_else(|e| e.into_inner());
        let key = slots.next;
        slots.next = key.checked_add(1).expect("presentation sequence exhausted");
        slots.entries.push_back(Entry {
            key,
            submission: None,
            expires: now().saturating_add(HANDLER_WAIT),
            answer: None,
        });
        drop(slots);
        Ticket {
            shared,
            key,
            committed: false,
        }
    }
    pub fn commit(
        &mut self,
        id: SubmissionId,
        generation: u32,
        mut ticket: Ticket,
        replies: &mut Vec<Reply>,
    ) {
        let mut slots = ticket.shared.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .entries
            .iter_mut()
            .find(|p| p.key == ticket.key)
            .expect("encoding slot")
            .submission = Some((id, generation));
        ticket.committed = true;
        slots.collect(replies, false);
    }
    pub fn collect(&mut self, replies: &mut Vec<Reply>, closing: bool) {
        if let Some(shared) = &self.0 {
            shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .collect(replies, closing);
        }
    }
    /// Has each presented handler say that a poll has its answer.
    pub fn announce(&mut self, ready: Arc<ffi::Interrupt>) {
        let shared = self.0.get_or_insert_default();
        shared.lock().unwrap_or_else(|e| e.into_inner()).ready = Some(ready);
    }
    /// When a poll answers the presentation of `id` whatever its handler
    /// does, on the display's clock: the one instant `collect` reads too.
    /// None once its answer is queued or was given.
    pub fn expires(&self, id: SubmissionId) -> Option<u64> {
        let slots = self.0.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .entries
            .iter()
            .find(|p| p.answer.is_none() && p.submission.is_some_and(|(of, _)| of == id))
            .map(|p| p.expires)
    }
    pub fn evicted(&self) -> u64 {
        self.0
            .as_ref()
            .map_or(0, |s| s.lock().unwrap_or_else(|e| e.into_inner()).evictions)
    }
    #[cfg(test)]
    pub fn capacity(&self) -> usize {
        self.0.as_ref().unwrap().lock().unwrap().entries.capacity()
    }
}
impl Slots {
    fn collect(&mut self, replies: &mut Vec<Reply>, closing: bool) {
        self.entries.retain(|p| {
            if let (Some((submission, generation)), Some(outcome)) = (p.submission, &p.answer) {
                replies.push(Reply {
                    submission,
                    generation,
                    body: ReplyBody::Presentation(outcome.clone()),
                });
                false
            } else {
                true
            }
        });
        while let Some(p) = self.entries.front() {
            let full = self.entries.len() > LIMIT;
            if !closing && !full && now() < p.expires {
                break;
            }
            let (submission, generation) = p.submission.expect("committed picture");
            replies.push(Reply {
                submission,
                generation,
                body: ReplyBody::Presentation(Presentation::PresentSkipped),
            });
            self.evictions += u64::from(full);
            self.entries.pop_front();
        }
    }
}
