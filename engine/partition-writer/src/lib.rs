//! The one writer of a partition's directory (LLP 1172.026.006 §9, patch 4).
//!
//! A writer holds the partition's one writable store handle and runs one unit at a time:
//! [`Writer::post`] takes work into one slot of its kind (open, edit, read) and
//! [`Writer::step`] runs one edit attempt, one read, one open or one maintenance slice, and returns, with the capability and reply of the work it
//! answered, if any, for the host to deliver. It has no thread, channel or clock; [`Worker`]
//! runs it on its own thread.
//!
//! A launch is a new writer: the store gives it the next epoch and its handle in one call,
//! [`StoreDirectory::open_next`], under one exclusive lease. A reopen inside one launch, after a host failure fenced the handle, drops the old
//! handle first, opens at the same epoch and opens the origin again if it was open; on a
//! store that holds the origin neither writes anything.
#![forbid(unsafe_code)]

use exact_collection::Engine;
use exact_collection_api::origin::{OriginInterim, StoreWhy};
use exact_collection_api::Descriptor;
use exact_collection_door::{
    CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply, OriginPort,
    OriginRefusal,
};
use exact_store_api::{Epoch, Refusal, Store, StoreDirectory};
use std::fmt;
use std::path::{Path, PathBuf};

mod worker;
pub use worker::{Report, Start, Worker};

/// Work posted to the partition's writer. An origin collection's is the only kind so far;
/// another kind is a new variant, so a host matches it with a wildcard arm.
///
/// ```compile_fail,E0004
/// fn post(work: exact_partition_writer::Posted<()>) {
///     match work {
///         exact_partition_writer::Posted::Origin(_) => {}
///     }
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Posted<C> {
    Origin(CollectionWork<C>),
}

/// The answer to one posted piece of work, for the host to deliver with its capability.
///
/// ```compile_fail,E0004
/// fn deliver(answer: exact_partition_writer::Answer<()>) {
///     match answer {
///         exact_partition_writer::Answer::Origin { .. } => {}
///     }
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Answer<C> {
    Origin {
        capability: C,
        reply: CollectionReply,
    },
}

/// The partition's collections: its catalog and the origin's full names. A partition that
/// holds no origin would name its sources here instead, and its writer would serve the
/// plain partition port, with a kind of posted work and answer of its own.
#[derive(Clone, Copy)]
pub struct Partition<'a> {
    pub schema: &'a Descriptor<'a>,
    pub app_id: &'a str,
    pub name: &'a str,
}

/// Why the writer refused to launch, reopen or take a post.
///
/// ```compile_fail,E0004
/// fn remedy(why: exact_partition_writer::Refused) {
///     use exact_partition_writer::Refused::*;
///     match why {
///         Store(_) | Partition(_) | Origin(_) | ReadLimit(_) | Full | Ended => {}
///     }
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Refused {
    /// The store refused the open: busy, superseded, damaged, failed, or at its last epoch.
    Store(Refusal),
    /// The catalog does not select the origin by its names.
    Partition(OriginRefusal),
    /// The reopened handle refused the origin's open, which had succeeded before.
    Origin(OriginRefusal),
    /// A read asks for more rows than a presented run holds.
    ReadLimit(usize),
    /// An open or an edit is posted and not yet answered; post the next after its answer.
    /// The door releases the next edit only after the last one's answer is delivered and
    /// opens once, so it never meets this.
    Full,
    /// The worker takes no work: its launch has not succeeded, or it stopped.
    Ended,
}

/// The most rows one read returns: a presented run holds up to 256 (LLP 1172.026.006 §5).
pub const READ_LIMIT: usize = 256;

/// The most steps that each run one maintenance slice between an edit its store refused
/// busy and the edit's one retry.
pub const SLICES: usize = 16;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(why) => fmt::Display::fmt(why, f),
            Self::Partition(why) | Self::Origin(why) => fmt::Display::fmt(why, f),
            Self::ReadLimit(n) => {
                write!(f, "a read asks for {n} rows; ask for {READ_LIMIT} at most")
            }
            Self::Full => f.write_str("one of this kind is unanswered; post after its answer"),
            Self::Ended => f.write_str("the writer is not running; post after its launch"),
        }
    }
}

/// What one step did.
#[derive(Debug, PartialEq)]
pub enum Step<C> {
    /// It answered one posted piece of work.
    Answered(Answer<C>),
    /// It ran a unit of the posted edit that answers nothing yet: a slice, or an attempt
    /// the store refused busy. Step again.
    Ran,
    /// With nothing posted, it ran one slice and the engine owes more. Step again.
    Owed,
    /// Nothing is posted and the engine owes no slice, or refused one: wait for the next
    /// post.
    Idle,
}

/// Work the writer did not take, given back with the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct NotPosted<C> {
    pub why: Refused,
    pub work: Posted<C>,
}

/// The posted edit until it is answered.
struct Pending<C> {
    capability: C,
    edit: Edit,
    /// After the store refused it busy: the slices still allowed before its retry.
    tending: Option<usize>,
    /// Whether a read ran ahead of it since its last unit.
    passed: bool,
}

/// The partition's one writer. `D` must hold the directory's lease exclusively.
pub struct Writer<'a, D: StoreDirectory, C> {
    directory: D,
    path: PathBuf,
    epoch: Epoch,
    partition: Partition<'a>,
    /// None while fenced: the handle was dropped after a host failure.
    engine: Option<Engine<'a, D::Handle>>,
    /// Posted work, one slot a kind: the open and the read until they run, the edit
    /// until it is answered.
    open: Option<CollectionWork<C>>,
    read: Option<CollectionWork<C>>,
    edit: Option<Pending<C>>,
    /// Whether a posted open of the origin succeeded. It can name only the partition's
    /// origin, so a reopen opens that one again.
    opened: bool,
    #[cfg(test)]
    seed: tests::Seed,
}

impl<'a, D: StoreDirectory, C> Writer<'a, D, C> {
    /// Take the directory as a new writer. Its epoch is above every epoch an earlier launch
    /// took and every epoch any open recorded since the store was created or last destroyed;
    /// a new store's is 1. A destroy starts the epochs again, so it ends this writer first.
    /// A catalog that does not select the origin is refused before the directory is
    /// touched, and the path is made absolute, so a reopen opens the same directory
    /// whatever the working directory is by then.
    pub fn launch(directory: D, path: &Path, partition: Partition<'a>) -> Result<Self, Refused> {
        let Partition {
            schema,
            app_id,
            name,
        } = partition;
        OriginInterim::admit(schema, app_id, name).map_err(Refused::Partition)?;
        let refused = |e: std::io::Error| Refused::Store(Refusal::HostFailure(e.to_string()));
        let path = std::path::absolute(path).map_err(refused)?;
        let (handle, epoch) = directory.open_next(&path).map_err(Refused::Store)?;
        let mut writer = Self {
            directory,
            path,
            epoch,
            partition,
            engine: None,
            open: None,
            read: None,
            edit: None,
            opened: false,
            #[cfg(test)]
            seed: tests::Seed::None,
        };
        writer.engine = Some(writer.origin(handle)?);
        Ok(writer)
    }

    /// This writer's epoch.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// Whether the handle was dropped after a host failure; [`Writer::reopen`] takes it again.
    pub fn fenced(&self) -> bool {
        self.engine.is_none()
    }

    /// Drop the handle, open the directory again at this writer's epoch and, if the origin
    /// was open, open it again. A store that a later writer took refuses it as superseded
    /// and is left as it was; any refusal leaves the writer fenced.
    pub fn reopen(&mut self) -> Result<(), Refused> {
        self.engine = None;
        let handle = self.directory.open(&self.path, self.epoch);
        let mut engine = self.origin(handle.map_err(Refused::Store)?)?;
        if self.opened {
            let Partition { app_id, name, .. } = self.partition;
            OriginPort::open(&mut engine, app_id, name).map_err(Refused::Origin)?;
        }
        self.engine = Some(engine);
        Ok(())
    }

    fn origin(&self, handle: D::Handle) -> Result<Engine<'a, D::Handle>, Refused> {
        let Partition {
            schema,
            app_id,
            name,
        } = self.partition;
        Engine::new_origin(schema, handle, app_id, name).map_err(Refused::Partition)
    }

    /// Take `work` into its kind's slot. An open or an edit while one of its kind is
    /// unanswered, and a read of more than [`READ_LIMIT`] rows, are given back. A read
    /// posted while one waits takes its place, and the replaced read's answer is
    /// returned: refused [`StoreWhy::RetryWhenAvailable`], as a read the store could not
    /// run. That is sound because the door reads by demand: a demand supersedes every
    /// earlier read, and the door retires a superseded read's answer whatever it says.
    pub fn post(&mut self, work: Posted<C>) -> Result<Option<Answer<C>>, NotPosted<C>> {
        let admitted = admissible(&work);
        #[cfg(test)]
        let admitted = self.seed.admissible(admitted);
        if let Err(why) = admitted {
            return Err(NotPosted { why, work });
        }
        let Posted::Origin(work) = work;
        match work.op {
            CollectionOp::Read { .. } => return Ok(self.read.replace(work).map(retired)),
            CollectionOp::Open { .. } if self.open.is_none() => self.open = Some(work),
            CollectionOp::Edit(edit) if self.edit.is_none() => {
                self.edit = Some(Pending {
                    capability: work.capability,
                    edit,
                    tending: None,
                    passed: false,
                })
            }
            op => {
                let work = Posted::Origin(CollectionWork { op, ..work });
                let why = Refused::Full;
                return Err(NotPosted { why, work });
            }
        }
        Ok(None)
    }

    /// Run one unit. A waiting open goes first, and a waiting read unless a read has
    /// already passed the posted edit since that edit's last unit; then the edit's next
    /// unit runs; with neither, one slice the engine owes. So a read waits for at most one
    /// unit, where an edit attempt (head get, staging gather, strict commit: one call of
    /// the collection engine) or a slice is a unit, and an edit for at most one read
    /// before each of its units; the door opens once, before any edit. A read's window is
    /// at the head before the edit.
    ///
    /// An edit its store refused busy stays posted: while the engine owes a slice, each
    /// following step runs one, at most [`SLICES`], a refused one counted; the step after
    /// runs the edit once more, and that answer is final. The store's contract makes the
    /// retry safe: a refusal other than a host failure leaves the batch absent
    /// (`Store::commit`). A slice that fences the handle answers the edit recovery
    /// required. No step returns [`Step::Ran`] or [`Step::Owed`] without a store call.
    ///
    /// An answer that carries the store's host failure drops the handle before it returns.
    pub fn step(&mut self) -> Step<C> {
        let passed = self.edit.as_ref().is_some_and(|edit| edit.passed);
        #[cfg(test)]
        let passed = self.seed.passed(passed, self.edit.is_some());
        if let Some(work) = self.open.take() {
            return self.run(work);
        }
        if let Some(work) = self.read.take_if(|_| !passed) {
            if let Some(edit) = self.edit.as_mut() {
                edit.passed = true;
            }
            return self.run(work);
        }
        match self.edit.take() {
            Some(pending) => self.attempt(pending),
            None => self.maintain(),
        }
    }

    fn run(&mut self, CollectionWork { capability, op }: CollectionWork<C>) -> Step<C> {
        let reply = match (self.engine.as_mut(), op) {
            (Some(port), CollectionOp::Open { app_id, name }) => {
                let opened = OriginPort::open(port, &app_id, &name);
                self.opened |= opened.is_ok();
                CollectionReply::Opened(opened)
            }
            (Some(port), CollectionOp::Read { from, limit }) => {
                CollectionReply::Read(OriginPort::read(port, &from, false, limit))
            }
            (_, op) => fenced(op),
        };
        self.answer(capability, reply)
    }

    /// One unit of the posted edit: its first attempt, a slice while one is owed and
    /// allowed after the store refused it busy, or its retry.
    fn attempt(&mut self, mut pending: Pending<C>) -> Step<C> {
        pending.passed = false;
        let Some(engine) = self.engine.as_mut() else {
            let reply = fenced(CollectionOp::Edit(pending.edit));
            return self.answer(pending.capability, reply);
        };
        let reply = match pending.tending {
            Some(left) if left > 0 && engine.maintenance_owed() => {
                let Some(_more) = slice(engine) else {
                    self.engine = None;
                    let reply = fenced(CollectionOp::Edit(pending.edit));
                    return self.answer(pending.capability, reply);
                };
                let left = left - 1;
                #[cfg(test)]
                let left = self.seed.spent(left, _more);
                pending.tending = Some(left);
                self.edit = Some(pending);
                return Step::Ran;
            }
            Some(_) => OriginPort::edit(engine, pending.edit),
            None => {
                let retry = true;
                #[cfg(test)]
                let retry = retry && self.seed != tests::Seed::NoRetry;
                let again = retry.then(|| pending.edit.clone());
                let busy = OriginRefusal::Store(StoreWhy::RetryWhenAvailable);
                match (OriginPort::edit(engine, pending.edit), again) {
                    (EditDelivery::Answer(EditReply::Refused { why, .. }), Some(edit))
                        if why == busy =>
                    {
                        pending.edit = edit;
                        pending.tending = Some(SLICES);
                        self.edit = Some(pending);
                        return Step::Ran;
                    }
                    (delivery, _) => delivery,
                }
            }
        };
        self.answer(pending.capability, CollectionReply::Edited(reply))
    }

    /// With nothing posted, one slice the engine owes; none owed runs no store call.
    fn maintain(&mut self) -> Step<C> {
        let Some(engine) = self.engine.as_mut() else {
            return Step::Idle;
        };
        match slice(engine) {
            Some(true) => Step::Owed,
            Some(false) => Step::Idle,
            None => {
                self.engine = None;
                Step::Idle
            }
        }
    }

    fn answer(&mut self, capability: C, reply: CollectionReply) -> Step<C> {
        if host_failed(&reply) {
            // Fence the handle: drop it, releasing the lease.
            self.engine = None;
        }
        Step::Answered(Answer::Origin { capability, reply })
    }
}

/// The answer to a read a newer one replaced before it ran.
fn retired<C>(CollectionWork { capability, .. }: CollectionWork<C>) -> Answer<C> {
    let why = OriginRefusal::Store(StoreWhy::RetryWhenAvailable);
    let reply = CollectionReply::Read(Err(why));
    Answer::Origin { capability, reply }
}

/// One slice the engine owes: whether more is owed, false also when the engine refused
/// it (it stays owed), and none when the handle failed or lost its authority, which
/// fences it.
fn slice<S: Store>(engine: &mut Engine<'_, S>) -> Option<bool> {
    use exact_collection_api::Refusal::{HostFailure, LostAuthority};
    match engine.maintain() {
        Ok(more) => Some(more),
        Err(HostFailure | LostAuthority) => None,
        Err(_) => Some(false),
    }
}

/// Why `work` cannot be posted to any writer.
fn admissible<C>(Posted::Origin(work): &Posted<C>) -> Result<(), Refused> {
    match work.op {
        CollectionOp::Read { limit, .. } if limit > READ_LIMIT => Err(Refused::ReadLimit(limit)),
        _ => Ok(()),
    }
}

/// Whether `reply` carries the store's host failure: a commit's lost result, or the
/// reopen remedy on an open, a read or an edit refused before its commit.
fn host_failed(reply: &CollectionReply) -> bool {
    let why = match reply {
        CollectionReply::Edited(EditDelivery::Reconcile { .. }) => return true,
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { why, .. })) => why,
        CollectionReply::Opened(Err(why)) | CollectionReply::Read(Err(why)) => why,
        _ => return false,
    };
    *why == OriginRefusal::Store(StoreWhy::ReopenStore)
}

/// A fenced writer's answer: the port is not open until the writer reopens.
fn fenced(op: CollectionOp) -> CollectionReply {
    let why = OriginRefusal::RecoveryRequired;
    match op {
        CollectionOp::Open { .. } => CollectionReply::Opened(Err(why)),
        CollectionOp::Edit(edit) => {
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
                op: edit.op,
                why,
            }))
        }
        CollectionOp::Read { .. } => CollectionReply::Read(Err(why)),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cost_tests;

#[cfg(test)]
mod seeds_tests;

#[cfg(test)]
mod repairs_tests;

#[cfg(test)]
mod session_tests;

#[cfg(test)]
mod worker_tests;

#[cfg(test)]
mod law_tests;
