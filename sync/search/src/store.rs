//! A model port for the store laws of LLP 1203.000 §3.6.
//!
//! An applied batch changes the synced form and device-only rows together. A failed
//! batch leaves both untouched. A strict batch that returns makes itself and every
//! earlier batch durable. A power cut retains the durable prefix and any leading
//! part of the subsequent batches. A load can report durability only when every
//! batch it sees is durable. The new store reports false.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use exact_sync_api::{Batch, Commit, Fork, Inadmissible, Limits, Port, Rows, Stored};

use crate::print::Shared;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Fate {
    #[default]
    Returned,
    AppliedLost,
    NotAppliedLost,
    Failed,
    Busy,
}

pub const FATES: [Fate; 4] = [
    Fate::Returned,
    Fate::AppliedLost,
    Fate::NotAppliedLost,
    Fate::Failed,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFailure {
    Injected,
    Superseded,
    InvalidBatch(Inadmissible),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Contents {
    pub stored: Stored,
    pub device_only: Rows,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct History {
    pub(crate) base: Shared<Contents>,
    pub(crate) tail: Vec<Shared<Contents>>,
}

impl History {
    fn current(&self) -> &Contents {
        self.tail.last().unwrap_or(&self.base)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub serial: u64,
    pub strict: bool,
    pub fate: Fate,
    pub refused: bool,
}

impl Attempt {
    pub fn applied(self) -> bool {
        !self.refused && matches!(self.fate, Fate::Returned | Fate::AppliedLost)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Load {
    pub durable: bool,
    pub last: u64,
    pub frontier: u64,
    pub position: u64,
}

#[derive(Clone, Debug)]
pub struct ModelPort {
    pub(crate) history: Shared<History>,
    driver: Driver,
    pub(crate) attempt: Option<Attempt>,
    pub(crate) loads: u64,
    pub(crate) loaded: Option<Load>,
    limits: Limits,
    device_edit_bytes: usize,
    superseded: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Driver(Rc<Controls>);

#[derive(Debug, Default)]
struct Controls {
    fate: Cell<Fate>,
    receive_fork: Cell<bool>,
    fork: RefCell<Option<Driver>>,
}

impl Driver {
    pub(crate) fn choose(&self, fate: Fate) {
        self.0.fate.set(fate);
    }

    pub(crate) fn fork_owner<T>(&self, fork: impl FnOnce() -> T) -> (T, Self) {
        self.0.receive_fork.set(true);
        let owner = fork();
        let driver = self.0.fork.take().expect("the owner forked its port");
        (owner, driver)
    }
}

impl Fork for ModelPort {
    fn fork(&self) -> Self {
        let driver = Driver::default();
        driver.choose(self.driver.0.fate.get());
        if self.driver.0.receive_fork.take() {
            self.driver.0.fork.replace(Some(driver.clone()));
        }
        Self {
            driver,
            ..self.clone()
        }
    }
}

impl Default for ModelPort {
    fn default() -> Self {
        Self::new(crate::world::LIMITS, usize::MAX)
    }
}

impl ModelPort {
    /// Uses the owner's form limits and a total key-and-value byte bound per device-only batch.
    pub fn new(limits: Limits, device_edit_bytes: usize) -> Self {
        Self {
            history: Shared::new(History {
                base: Shared::new(Contents::default()),
                tail: Vec::new(),
            }),
            driver: Driver::default(),
            attempt: None,
            loads: 0,
            loaded: None,
            limits,
            device_edit_bytes,
            superseded: false,
        }
    }

    /// Gives a second opener the current store. Its committed history survives
    /// after it leaves, and this port can no longer reopen that history.
    pub fn handoff(&mut self, drive: impl FnOnce(Self) -> Self) {
        let next = drive(Self {
            driver: Driver::default(),
            attempt: None,
            loads: 0,
            loaded: None,
            superseded: false,
            ..self.clone()
        });
        assert!(next.attempt.is_some_and(Attempt::applied));
        self.history = next.history;
        self.superseded = true;
    }

    /// The image arrives on a separate store and becomes durable when that store certifies.
    pub(crate) fn copy_image(&self) -> Self {
        let mut port = Self::new(self.limits, self.device_edit_bytes);
        port.history
            .edit()
            .tail
            .push(Shared::new(self.contents().clone()));
        port
    }

    pub fn contents(&self) -> &Contents {
        self.history.current()
    }

    pub fn durable(&self) -> bool {
        self.history.tail.is_empty() && self.history.base.stored.head.is_some()
    }

    /// Persist every batch currently held, without making a client commit.
    pub fn flush(&mut self) -> bool {
        let Some(latest) = self.history.tail.last().cloned() else {
            return false;
        };
        let mut history = self.history.edit();
        history.base = latest;
        history.tail.clear();
        true
    }

    pub(crate) fn driver(&self) -> Driver {
        self.driver.clone()
    }

    pub fn choose_fate(&self, fate: Fate) {
        self.driver.choose(fate);
    }

    pub fn cut_points(&self) -> usize {
        self.history.tail.len() + 1
    }

    /// Keep exactly this many batches after the durable prefix.
    pub fn power_cut(&mut self, keep: usize) -> bool {
        if keep >= self.cut_points() {
            return false;
        }
        if keep < self.history.tail.len() {
            self.history.edit().tail.truncate(keep);
        }
        true
    }
}

impl Port for ModelPort {
    type Error = StoreFailure;

    fn load(&mut self) -> Result<(Stored, bool), StoreFailure> {
        self.loads += 1;
        if self.superseded {
            return Err(StoreFailure::Superseded);
        }
        let stored = self.contents().stored.clone();
        let durable = self.durable();
        self.loaded = Some(Load {
            durable,
            last: stored.last_saved(),
            frontier: stored.frontier(),
            position: stored.position,
        });
        Ok((stored, durable))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<StoreFailure> {
        let fate = self.driver.0.fate.take();
        let admission = self.contents().stored.admit(batch, self.limits);
        let refused = admission.is_ok()
            && batch
                .device_only
                .iter()
                .try_fold(self.device_edit_bytes, |left, edit| {
                    left.checked_sub(edit.key.len())?
                        .checked_sub(edit.value.as_ref().map_or(0, Vec::len))
                })
                .is_none();
        self.attempt = Some(Attempt {
            serial: self.attempt.map_or(1, |previous| previous.serial + 1),
            strict: batch.strict,
            fate: if admission.is_ok() {
                fate
            } else {
                Fate::Failed
            },
            refused,
        });
        if let Err(error) = admission {
            return Commit::Failed(StoreFailure::InvalidBatch(error));
        }
        if refused {
            return Commit::Refused;
        }
        match fate {
            Fate::Failed => Commit::Failed(StoreFailure::Injected),
            Fate::Busy => Commit::Busy,
            Fate::NotAppliedLost => Commit::Unknown,
            Fate::Returned | Fate::AppliedLost => {
                let stored = self.contents().stored.apply(batch);
                let mut device_only = self.contents().device_only.clone();
                for edit in &batch.device_only {
                    match &edit.value {
                        Some(value) => device_only.insert(edit.key.clone(), value.clone()),
                        None => device_only.remove(&edit.key),
                    };
                }
                let after = Shared::new(Contents {
                    stored,
                    device_only,
                });
                let mut history = self.history.edit();
                if batch.strict && fate == Fate::Returned {
                    history.base = after;
                    history.tail.clear();
                } else {
                    history.tail.push(after);
                }
                if fate == Fate::Returned {
                    Commit::Applied
                } else {
                    Commit::Unknown
                }
            }
        }
    }
}
