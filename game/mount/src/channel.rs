//! The producer reserves world occupancy before publication. Focus loss and unmount
//! have reserved mailbox slots. Window ends have their own crossing.
use crate::{windows::Windows, NoticeWake, WindowId, WindowWait};
use exact_game_host::{
    HostTime, Level, Occupancy, Refusal, ViewFacts, WallTime, MAX_INPUTS, MAX_POST_BYTES,
};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};

pub(super) const NORMAL: usize = 2 * MAX_INPUTS;
const STARTING: u8 = 0;
const READY: u8 = 1;
const ENDED: u8 = 2;

#[derive(Debug)]
pub enum Posted<E> {
    Device {
        at: HostTime,
        event: E,
    },
    Focus {
        at: HostTime,
        wall: WallTime,
        focused: bool,
    },
    Post {
        at: HostTime,
        text: Box<str>,
    },
}
impl<E> Posted<E> {
    pub(crate) fn charge(&self) -> (HostTime, usize) {
        match self {
            Self::Device { at, .. } | Self::Focus { at, .. } => (*at, 0),
            Self::Post { at, text } => (*at, text.len()),
        }
    }
}

/// Typed reason a [`Handle`] refused to enqueue an input or window (LLP 1225.004 D1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsentKind {
    /// Bounded queue or byte budget is temporarily full; retry after a tick.
    Capacity,
    /// Mount is not yet ready to accept input; retry once ready.
    NotReady,
    /// Mount has ended or disconnected; stop retrying.
    Closed,
    /// Caller supplied an invalid argument (e.g. invalid view facts or window id).
    Invalid,
}

/// A contact reserves its terminal transition when its opening sample is accepted.
#[cfg(exact_game_two_contacts)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactEdge {
    Begin,
    Sample,
    End,
}

#[cfg(exact_game_two_contacts)]
#[derive(Clone, Copy, Default)]
struct ContactSlots {
    held: u8,
    hidden: bool,
    suspended: bool,
}

#[cfg(exact_game_two_contacts)]
impl ContactSlots {
    fn available(self) -> bool {
        !self.hidden && !self.suspended
    }

    fn release_slots(self) -> usize {
        self.held.count_ones() as usize
    }

    fn after<E>(mut self, notice: &Notice<E>) -> Self {
        match notice {
            Notice::Visibility(shown, _) => self.hidden = !shown,
            Notice::Active(active, _) => self.suspended = !active,
            Notice::Input(Posted::Focus { focused: false, .. }) => self.held = 0,
            _ => return self,
        }
        if !self.available() {
            self.held = 0;
        }
        self
    }
}

/// The caller still owns a value whose post was refused.
#[derive(Debug)]
pub struct Unsent<T> {
    pub value: T,
    pub why: Refusal,
    pub kind: UnsentKind,
}

type SizeSlot = Arc<Mutex<Option<ViewFacts>>>;
pub(crate) enum Notice<E> {
    Input(Posted<E>),
    Size(WindowId, SizeSlot),
    Visibility(bool, WallTime),
    Active(bool, WallTime),
    Pressure(Level, Level),
    Detach(WallTime, bool),
}

#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) records: crate::record::Records,
    wake: NoticeWake,
    stage: AtomicU8,
    pending: AtomicUsize,
    entries: AtomicUsize,
    bytes: AtomicUsize,
}
impl Shared {
    pub(crate) fn ended(&self) -> bool {
        self.stage.load(SeqCst) == ENDED
    }
    pub(crate) fn end(&self) {
        self.stage.store(ENDED, SeqCst);
    }
    pub(crate) fn init(&self, occupancy: Occupancy) -> bool {
        self.entries.store(occupancy.entries, SeqCst);
        self.bytes.store(occupancy.post_bytes, SeqCst);
        self.stage
            .compare_exchange(STARTING, READY, SeqCst, SeqCst)
            .is_ok()
    }
    pub(crate) fn consumed(&self, entries: usize, bytes: usize) {
        self.entries.fetch_sub(entries, SeqCst);
        self.bytes.fetch_sub(bytes, SeqCst);
    }
}

pub struct Handle<E, W> {
    tx: Option<mpsc::SyncSender<Notice<E>>>,
    shared: Arc<Shared>,
    size: Option<(WindowId, SizeSlot)>,
    windows: Arc<Mutex<Windows<W>>>,
    // A window callback remembers how many ordinary notices preceded it.
    published: u64,
    #[cfg(exact_game_two_contacts)]
    contacts: ContactSlots,
    focused: bool,
    front: usize,
}
pub struct Notices<E, W> {
    rx: Option<mpsc::Receiver<Notice<E>>>,
    pub(crate) taken: u64,
    pub(crate) windows: Arc<Mutex<Windows<W>>>,
    pub(crate) shared: Arc<Shared>,
}

/// Create both endpoints before the frame thread starts. Input opens at readiness.
pub fn channel<E, W>() -> (Handle<E, W>, Notices<E, W>) {
    endpoints(Shared::default())
}

/// Also signal an executor-owned wait primitive on every post. The signal must
/// latch until observed and return immediately, including before the first update.
pub fn channel_with_wake<E, W>(
    interrupt: impl Fn() + Send + Sync + 'static,
) -> (Handle<E, W>, Notices<E, W>) {
    endpoints(Shared {
        wake: NoticeWake::with_signal(interrupt),
        ..Shared::default()
    })
}

fn endpoints<E, W>(shared: Shared) -> (Handle<E, W>, Notices<E, W>) {
    let (tx, rx) = mpsc::sync_channel(NORMAL + 2);
    let shared = Arc::new(shared);
    let windows = Arc::new(Mutex::new(Windows::default()));
    (
        Handle {
            tx: Some(tx),
            shared: shared.clone(),
            size: None,
            windows: windows.clone(),
            published: 0,
            #[cfg(exact_game_two_contacts)]
            contacts: ContactSlots::default(),
            focused: true,
            front: 1,
        },
        Notices {
            rx: Some(rx),
            taken: 0,
            windows,
            shared,
        },
    )
}
impl<E, W> Notices<E, W> {
    pub(crate) fn bind(&self) {
        self.shared.wake.bind();
    }
    /// Arms the receiver's wake before the frame thread checks for work or waits.
    pub fn wake(&self) -> NoticeWake {
        self.shared.wake.arm()
    }
    pub(crate) fn feedback(&self) -> bool {
        self.shared.wake.take_feedback()
    }
    pub(crate) fn pending(&self) -> usize {
        self.shared.pending.load(SeqCst)
    }
    pub(crate) fn retire(&mut self) {
        self.rx.take();
    }
    pub(crate) fn recv(&mut self) -> Result<Notice<E>, mpsc::TryRecvError> {
        let n = self.rx.as_ref().unwrap().try_recv()?;
        self.shared.pending.fetch_sub(1, SeqCst);
        self.taken += 1;
        Ok(n)
    }
}
impl<E, W> Drop for Handle<E, W> {
    fn drop(&mut self) {
        self.shared.end();
        self.tx.take();
        self.shared.wake.signal();
    }
}
impl<E, W> Handle<E, W> {
    /// Take the newest whole record, leaving its slot empty for the next wake.
    pub fn take_record(&mut self) -> Option<crate::Snapshot> {
        self.shared.records.take(&mut self.front)
    }
    fn send(&mut self, n: Notice<E>, reserved: bool) -> Result<(), Unsent<Notice<E>>> {
        let refused = |value, kind: UnsentKind, reason: &str| Unsent {
            value,
            why: Refusal(reason.into()),
            kind,
        };
        let Some(tx) = &self.tx else {
            return Err(refused(
                n,
                UnsentKind::Closed,
                "mount ended; open another mount",
            ));
        };
        let limit = NORMAL;
        #[cfg(exact_game_two_contacts)]
        let contacts = self.contacts.after(&n);
        // Hiding or interrupting the world ends its contacts. That notice can
        // use the space reserved for their ends, even when the mailbox is full.
        #[cfg(exact_game_two_contacts)]
        let limit = limit - contacts.release_slots();
        if !reserved && self.shared.pending.load(SeqCst) >= limit {
            return Err(refused(
                n,
                UnsentKind::Capacity,
                "notice queue full; retry after the frame thread takes notices",
            ));
        }
        self.shared.pending.fetch_add(1, SeqCst);
        match tx.try_send(n) {
            Ok(()) => {
                #[cfg(exact_game_two_contacts)]
                {
                    self.contacts = contacts;
                }
                self.published += 1;
                self.shared.wake.signal();
                Ok(())
            }
            Err(e) => {
                self.shared.pending.fetch_sub(1, SeqCst);
                Err(match e {
                    mpsc::TrySendError::Disconnected(n) => {
                        refused(n, UnsentKind::Closed, "mount ended; open another mount")
                    }
                    mpsc::TrySendError::Full(n) => refused(
                        n,
                        UnsentKind::Capacity,
                        "notice queue full; retry after the frame thread takes notices",
                    ),
                })
            }
        }
    }
    /// Reserve a terminal event at down, across device samples and other producers.
    /// The caller retains ownership of any transition that fails to enter the queue.
    #[cfg(exact_game_two_contacts)]
    pub fn contact_input(
        &mut self,
        at: HostTime,
        event: E,
        slot: u8,
        edge: ContactEdge,
    ) -> Result<(), Unsent<Posted<E>>> {
        let value = Posted::Device { at, event };
        if slot > 1 || !self.focused || !self.contacts.available() {
            return Err(Unsent {
                value,
                kind: UnsentKind::Invalid,
                why: Refusal(
                    "send a contact in slot 0 or 1 while the world is visible, active and focused"
                        .into(),
                ),
            });
        }
        let bit = 1u8 << slot;
        let held = self.contacts.held & bit != 0;
        if held == (edge == ContactEdge::Begin) {
            return Err(Unsent {
                value,
                kind: UnsentKind::Invalid,
                why: Refusal("a held input starts once and ends in its own slot".into()),
            });
        }
        let before = self.contacts.held;
        match edge {
            ContactEdge::Begin => self.contacts.held |= bit,
            ContactEdge::End => self.contacts.held &= !bit,
            ContactEdge::Sample => {}
        }
        let result = self.input(value);
        if result.is_err() {
            self.contacts.held = before;
        }
        result
    }

    /// Reserve world occupancy and marked text bytes. Focus loss also has a crossing slot.
    pub fn input(&mut self, value: Posted<E>) -> Result<(), Unsent<Posted<E>>> {
        let (_, bytes) = value.charge();
        let s = &self.shared;
        let loss = matches!(value, Posted::Focus { focused: false, .. });
        if loss && !self.focused {
            return Ok(());
        }
        let stage = s.stage.load(SeqCst);
        let limit = MAX_INPUTS;
        #[cfg(exact_game_two_contacts)]
        let limit = limit - self.contacts.release_slots();
        let why = if s.ended() || self.tx.is_none() {
            Some((UnsentKind::Closed, "mount ended; open another mount"))
        } else if stage != READY {
            Some((
                UnsentKind::NotReady,
                "wait for a ready mount before posting input",
            ))
        } else if s.entries.load(SeqCst) >= if loss { MAX_INPUTS + 1 } else { limit } {
            Some((UnsentKind::Capacity, "input queue full; retry after a tick"))
        } else if bytes > MAX_POST_BYTES.saturating_sub(s.bytes.load(SeqCst)) {
            Some((
                UnsentKind::Capacity,
                "post bytes full; shorten or retry after a tick",
            ))
        } else {
            None
        };
        if let Some((kind, why)) = why {
            return Err(Unsent {
                value,
                why: Refusal(why.into()),
                kind,
            });
        }
        s.entries.fetch_add(1, SeqCst);
        s.bytes.fetch_add(bytes, SeqCst);
        let focus = match &value {
            Posted::Focus { focused, .. } => Some(*focused),
            _ => None,
        };
        self.send(Notice::Input(value), loss).map_err(|e| {
            self.shared.consumed(1, bytes);
            let Notice::Input(value) = e.value else {
                unreachable!()
            };
            Unsent {
                value,
                why: e.why,
                kind: e.kind,
            }
        })?;
        if let Some(focus) = focus {
            self.focused = focus;
        }
        Ok(())
    }
    pub fn focus(&mut self, at: HostTime, wall: WallTime, focused: bool) -> Result<(), Refusal> {
        self.input(Posted::Focus { at, wall, focused })
            .map_err(|e| e.why)
    }
    pub fn size(&mut self, id: WindowId, facts: ViewFacts) -> Result<(), Refusal> {
        facts.pixels()?;
        if let Some((_, slot)) = self.size.as_ref().filter(|(owner, _)| *owner == id) {
            if let Ok(mut value) = slot.try_lock() {
                if value.is_some() {
                    *value = Some(facts);
                    return Ok(());
                }
            }
        }
        let slot = Arc::new(Mutex::new(Some(facts)));
        self.send(Notice::Size(id, slot.clone()), false)
            .map_err(|e| e.why)?;
        self.size = Some((id, slot));
        Ok(())
    }
    pub fn visible(&mut self, shown: bool, at: WallTime) -> Result<(), Refusal> {
        self.send(Notice::Visibility(shown, at), false)
            .map_err(|e| e.why)
    }
    pub fn stop(&mut self, at: WallTime) -> Result<(), Refusal> {
        self.send(Notice::Active(false, at), false)
            .map_err(|e| e.why)
    }
    pub fn start(&mut self, at: WallTime) -> Result<(), Refusal> {
        self.send(Notice::Active(true, at), false)
            .map_err(|e| e.why)
    }
    pub fn pressure(&mut self, memory: Level, thermal: Level) -> Result<(), Refusal> {
        self.send(Notice::Pressure(memory, thermal), false)
            .map_err(|e| e.why)
    }
    pub fn window(
        &mut self,
        id: WindowId,
        window: W,
        facts: ViewFacts,
        at: WallTime,
    ) -> Result<(), Unsent<W>> {
        if self.shared.ended() {
            return Err(Unsent {
                value: window,
                why: Refusal("open another mount before posting a window".into()),
                kind: UnsentKind::Closed,
            });
        }
        if let Err(why) = facts.pixels() {
            return Err(Unsent {
                value: window,
                why,
                kind: UnsentKind::Invalid,
            });
        }
        crate::lock(&self.windows).offer(id, window, facts, at, self.published)?;
        self.shared.wake.signal();
        Ok(())
    }
    /// Publish a sticky end. The returned completion owns everything its waiter needs.
    pub fn end_window(&self, id: WindowId, at: WallTime) -> Result<WindowWait, Refusal> {
        let wait = crate::lock(&self.windows).request(id, at, self.published)?;
        self.shared.wake.signal();
        Ok(wait)
    }
    /// Post the terminal notice after all preceding input and optionally keep a save.
    pub fn unmount(&mut self, at: WallTime, save: bool) -> Result<(), Refusal> {
        self.send(Notice::Detach(at, save), true)
            .map_err(|e| e.why)?;
        self.shared.end();
        self.tx.take();
        Ok(())
    }
}

impl<E, W> Drop for Notices<E, W> {
    fn drop(&mut self) {
        // Construction may have been cancelled before a mount owned these windows.
        self.shared.end();
        crate::lock(&self.windows).seal(WallTime(0));
        loop {
            let action = crate::lock(&self.windows).take_end();
            let Some((id, _, _, window)) = action else {
                break;
            };
            crate::lock(&self.windows).complete(id);
            drop(window);
        }
    }
}

#[cfg(test)]
mod poison_tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn poisoned_windows_mutex_retires_cleanly_without_double_panic() {
        let (handle, notices) = channel::<(), ()>();
        let poisoned = Arc::clone(&notices.windows);
        let _ = catch_unwind(AssertUnwindSafe(move || {
            let _guard = poisoned.lock().unwrap();
            panic!("seeded lock holder panic");
        }));
        assert!(notices.windows.is_poisoned());
        // Dropping Notices and calling Handle::end_window must recover via into_inner
        // instead of double-panicking during unwind teardown (LLP 1221.000 D3.3).
        drop(notices);
        let wait = handle
            .end_window(WindowId::INITIAL, WallTime(0))
            .expect("sealed window end returns already-completed wait");
        assert_eq!(
            wait.wait(std::time::Duration::from_millis(10)),
            crate::WindowEnd::Completed
        );
        drop(handle);
    }
}
