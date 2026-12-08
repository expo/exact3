//! Window ownership and its completion travel beside the ordinary mailbox.
use crate::{Refusal, Unsent, UnsentKind, ViewFacts, WallTime};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WindowId(pub u64);
impl WindowId {
    /// The launch window. Each accepted arrival uses the next number.
    pub const INITIAL: Self = Self(1);
}

#[derive(Debug, PartialEq, Eq)]
pub enum WindowEnd {
    Completed,
    /// The holder logs the first miss immediately, even if the frame thread never returns.
    TimedOut {
        first: bool,
    },
}

/// A holder may wait independently of the posting handle, including after a timeout.
pub struct WindowWait {
    pub id: WindowId,
    completion: Arc<Completion>,
}
impl WindowWait {
    pub fn wait(&self, bound: Duration) -> WindowEnd {
        self.wait_with(bound, |changed, state, duration| {
            changed
                .wait_timeout_while(state, duration, |s| !s.done)
                .unwrap_or_else(|e| e.into_inner())
                .0
        })
    }

    fn wait_with<'a>(
        &'a self,
        bound: Duration,
        wait: impl FnOnce(&Condvar, MutexGuard<'a, EndState>, Duration) -> MutexGuard<'a, EndState>,
    ) -> WindowEnd {
        let state = crate::lock(&self.completion.state);
        let mut state = wait(
            &self.completion.changed,
            state,
            bound.min(Duration::from_secs(1)),
        );
        if state.done {
            WindowEnd::Completed
        } else {
            WindowEnd::TimedOut {
                first: !std::mem::replace(&mut state.missed, true),
            }
        }
    }
}
#[derive(Default)]
struct EndState {
    done: bool,
    missed: bool,
}
#[derive(Default)]
struct Completion {
    state: Mutex<EndState>,
    changed: Condvar,
}
struct Slot<W> {
    id: WindowId,
    arrival: Option<(W, ViewFacts, WallTime, u64)>,
    end: Option<(WallTime, u64)>,
    completion: Arc<Completion>,
}
impl<W> Slot<W> {
    fn new(id: WindowId, arrival: Option<(W, ViewFacts, WallTime, u64)>) -> Self {
        Self {
            id,
            arrival,
            end: None,
            completion: Arc::default(),
        }
    }
}
pub(crate) struct Windows<W> {
    slots: VecDeque<Slot<W>>,
    completed: u64,
    sealed: bool,
}
impl<W> Default for Windows<W> {
    fn default() -> Self {
        Self {
            slots: VecDeque::from([Slot::new(WindowId::INITIAL, None)]),
            completed: 0,
            sealed: false,
        }
    }
}
impl<W> Windows<W> {
    pub fn launch(&mut self, window: W, facts: ViewFacts, at: WallTime) {
        self.slots.front_mut().unwrap().arrival = Some((window, facts, at, 0));
    }
    pub fn offer(
        &mut self,
        id: WindowId,
        window: W,
        facts: ViewFacts,
        at: WallTime,
        after: u64,
    ) -> Result<(), Unsent<W>> {
        let last = self.slots.back().map_or(self.completed, |s| s.id.0);
        let why = if self.sealed {
            Some((
                UnsentKind::Closed,
                "open another mount before posting a window",
            ))
        } else if last.checked_add(1) != Some(id.0) {
            Some((UnsentKind::Invalid, "use the next window identity"))
        } else if self.slots.len() >= super::channel::NORMAL {
            Some((
                UnsentKind::Capacity,
                "retry the window after outstanding windows are released",
            ))
        } else {
            None
        };
        if let Some((kind, why)) = why {
            return Err(Unsent {
                value: window,
                why: Refusal(why.into()),
                kind,
            });
        }
        if let Some(old) = self.slots.back_mut() {
            old.end.get_or_insert((at, after));
        }
        self.slots
            .push_back(Slot::new(id, Some((window, facts, at, after))));
        Ok(())
    }
    pub fn request(
        &mut self,
        id: WindowId,
        at: WallTime,
        after: u64,
    ) -> Result<WindowWait, Refusal> {
        let completion = if id.0 > 0 && id.0 <= self.completed {
            Arc::new(Completion {
                state: Mutex::new(EndState {
                    done: true,
                    missed: false,
                }),
                ..Completion::default()
            })
        } else {
            let s = self
                .slots
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or_else(|| Refusal("name a window posted to this mount".into()))?;
            s.end.get_or_insert((at, after));
            s.completion.clone()
        };
        Ok(WindowWait { id, completion })
    }
    pub fn pending(&self) -> bool {
        self.slots
            .front()
            .is_some_and(|s| s.arrival.is_some() || s.end.is_some())
    }
    pub fn take_end(&mut self) -> Option<(WindowId, WallTime, u64, Option<W>)> {
        let s = self.slots.front_mut()?;
        let (at, after) = s.end?;
        Some((s.id, at, after, s.arrival.take().map(|a| a.0)))
    }
    pub fn take_arrival(&mut self, through: u64) -> Option<(WindowId, W, ViewFacts, WallTime)> {
        let s = self.slots.front_mut()?;
        let (_, _, _, after) = s.arrival.as_ref()?;
        if s.end.is_some() || *after > through {
            return None;
        }
        s.arrival.take().map(|(w, f, at, _)| (s.id, w, f, at))
    }
    pub fn complete(&mut self, id: WindowId) -> bool {
        let s = self.slots.pop_front().unwrap();
        assert_eq!(s.id, id);
        self.completed = id.0;
        let mut state = crate::lock(&s.completion.state);
        state.done = true;
        s.completion.changed.notify_all();
        state.missed
    }
    pub fn seal(&mut self, at: WallTime) {
        self.sealed = true;
        for s in &mut self.slots {
            s.end.get_or_insert((at, 0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_holder_passes_at_most_one_second_to_its_wait() {
        let mut windows = Windows::<()>::default();
        let end = windows.request(WindowId::INITIAL, WallTime(0), 0).unwrap();
        for (request, expected) in [(250, 250), (1000, 1000), (600_000, 1000)] {
            end.wait_with(Duration::from_millis(request), |_, state, bound| {
                assert_eq!(bound, Duration::from_millis(expected));
                state
            });
        }
    }
}
