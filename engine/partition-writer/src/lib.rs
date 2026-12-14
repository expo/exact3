//! The one writer of a partition's directory (LLP 1172.026.006 §9, patch 4).
//!
//! A writer holds the partition's one writable store handle and runs one unit at a time:
//! [`Writer::post`] takes work into one slot of its kind (open, edit, read) and
//! [`Writer::step`] runs one edit attempt, one read, one open or one maintenance slice, and returns, with the capability and reply of the work it
//! answered, if any, for the host to deliver. It has no thread, channel or clock; [`Worker`]
//! runs it on its own thread.
//!
//! A launch is a new writer: the store gives it the next epoch and its handle under
//! one exclusive lease, after checking admission. A reopen
//! inside one launch, after a host failure fenced the handle, drops the old
//! handle first, opens at the same epoch and opens the origin again if it was open; on a
//! store that holds the origin neither writes anything.
#![forbid(unsafe_code)]

use exact_collection::{Engine, PreparedOpen};
pub use exact_collection::{OriginLinks, ProjectedOrigin};
use exact_collection_api::origin::{check_catalog, StoreWhy};
use exact_collection_api::{CollectionId, Descriptor, SourceId};
use exact_collection_door::{
    CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply, OriginPort,
    OriginRefusal, ReplaceRefusal,
};
use exact_store_api::{Epoch, OpenDecision, Refusal, Store, StoreDirectory, StoreRead};
use std::fmt;
use std::path::{Path, PathBuf};

pub mod paged;
mod served;
mod worker;
pub use worker::{
    Report, Run, Serve, Served as ServedStep, ServedReport, ServedWork, SlotKind, Start, Worker,
};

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

/// The partition's collections: its catalog and the collection's full names. A catalog that
/// names a source serving the collection makes it a served partition: its writer opens the
/// store's source port, answers an open and a read from the source's head, and commits a
/// replace; it takes no edit.
#[derive(Clone, Copy)]
pub struct Partition<'a> {
    pub schema: &'a Descriptor<'a>,
    pub app_id: &'a str,
    pub name: &'a str,
    /// The durable entries selected for a projected origin order.
    pub origin_links: OriginLinks,
}

/// Why the writer refused to launch, reopen or take a post.
///
/// ```compile_fail,E0004
/// fn remedy(why: exact_partition_writer::Refused) {
///     use exact_partition_writer::Refused::*;
///     match why {
///         Store(_) | Partition(_) | Origin(_) | ReadLimit(_) | Full | Ended | MigrationRequired | SourceMigrationRequired(_) | NotServed => {}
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
    /// The reopened handle refused the origin's open, which had succeeded before; or a
    /// fenced writer was closed, with no handle to close.
    Origin(OriginRefusal),
    /// A read asks for more rows than a presented run holds.
    ReadLimit(usize),
    /// Work of this kind is unanswered. Post the next after its answer.
    Full,
    /// The worker takes no work: its launch has not succeeded, or it stopped.
    Ended,
    MigrationRequired,
    SourceMigrationRequired(SourceId),
    NotServed,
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
            Self::MigrationRequired => f.write_str(
                "migrate the collection before changing its declaration or switching between \
                 flat and paged writes",
            ),
            Self::SourceMigrationRequired(id) => {
                write!(f, "migrate source {id} before changing its paged ownership")
            }
            Self::NotServed => f.write_str("select a collection served by a source"),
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
    /// A served collection's posted read or replace met a store that refused it for now
    /// (busy, or a failed handle, which it dropped): the work stays posted and runs again
    /// at the next step. A host steps again after a rest.
    Waiting,
    /// Nothing is posted and the engine owes no slice, or refused one: wait for the next
    /// post.
    Idle,
}

/// Work the writer did not take, given back with the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct PostRefused<W> {
    pub why: Refused,
    pub work: W,
}

pub type NotPosted<C> = PostRefused<Posted<C>>;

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
    /// A served collection's posted replace, until it is answered, and whether the
    /// collection was open when it was posted.
    replace: Option<(CollectionWork<C>, bool)>,
    /// Whether the last posted open succeeded. An origin's can name only the partition's
    /// origin, so a reopen opens that one again.
    opened: bool,
    /// The source serving the partition's collection, when it is served, not an origin.
    served: Option<served::Part>,
    /// Times the launch computed the collection's id to find a source serving it.
    #[cfg(test)]
    pub(crate) served_lookups: usize,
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
        let (selection, _lookups) = select(partition)?;
        let path = absolute_path(path)?;
        // Keep the native handle out of intermediate results in debug builds.
        let opened = open_next_checked(&directory, &path, |store| match selection {
            Selection::Served(_) => {
                let mut prepared =
                    PreparedOpen::flat(partition.schema, store).map_err(served::open_error)?;
                let decision = prepared
                    .take_layout()
                    .map_or(OpenDecision::Accept, OpenDecision::Commit);
                Ok((Some(prepared), decision))
            }
            Selection::Origin(id) => {
                let layout = store
                    .read(&exact_collection::layout::layout_key(id))
                    .map_err(Refused::Store)?;
                if layout.is_some_and(|bytes| !bytes.is_empty()) {
                    return Err(Refused::MigrationRequired);
                }
                Ok((None, OpenDecision::Accept))
            }
        });
        let (handle, epoch, prepared) = match opened {
            Ok(opened) => opened,
            Err(why) => return Err(why),
        };
        let mut writer = Self {
            directory,
            path,
            epoch,
            partition,
            engine: None,
            open: None,
            read: None,
            edit: None,
            replace: None,
            opened: false,
            served: match selection {
                Selection::Served(served) => Some(served::Part::new(served)),
                Selection::Origin(_) => None,
            },
            #[cfg(test)]
            served_lookups: _lookups.0,
            #[cfg(test)]
            seed: tests::Seed::None,
        };
        writer.engine = Some(writer.origin(handle, prepared)?);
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
        let handle = match self.directory.open(&self.path, self.epoch) {
            Ok(handle) => handle,
            Err(why) => return Err(Refused::Store(why)),
        };
        let mut engine = match self.origin(handle, None) {
            Ok(engine) => engine,
            Err(why) => return Err(why),
        };
        if self.opened && self.served.is_none() {
            let Partition { app_id, name, .. } = self.partition;
            OriginPort::open(&mut engine, app_id, name).map_err(Refused::Origin)?;
        }
        self.engine = Some(engine);
        Ok(())
    }

    /// The orderly end of this writer: the store's close on its handle, which leaves the
    /// store clean for the next launch. The handle is released whatever the close
    /// answers; a refusal is the store's. A fenced writer holds no handle to close: the
    /// handle a host failure dropped was not closed, so it answers as every fenced unit
    /// does, [`OriginRefusal::RecoveryRequired`].
    pub fn close(mut self) -> Result<(), Refused> {
        let Some(engine) = self.engine.take() else {
            return Err(Refused::Origin(OriginRefusal::RecoveryRequired));
        };
        let directory = &self.directory;
        directory.close(engine.into_store()).map_err(Refused::Store)
    }

    /// Posted work not yet answered.
    pub(crate) fn unanswered(&self) -> usize {
        let (open, read) = (self.open.is_some(), self.read.is_some());
        let (edit, replace) = (self.edit.is_some(), self.replace.is_some());
        let held = [open, read, edit, replace];
        held.into_iter().filter(|h| *h).count()
    }

    /// The partition's engine on `handle`: the origin port, or a served collection's
    /// source port.
    fn origin(
        &self,
        handle: D::Handle,
        prepared: Option<PreparedOpen<'a>>,
    ) -> Result<Engine<'a, D::Handle>, Refused> {
        let Partition {
            schema,
            app_id,
            name,
            origin_links,
        } = self.partition;
        match self.served {
            Some(_) => {
                let prepared = match prepared {
                    Some(prepared) => prepared,
                    None => PreparedOpen::flat(schema, &handle).map_err(served::open_error)?,
                };
                prepared.attach(handle).map_err(served::open_error)
            }
            None => Engine::new_origin_selected(schema, handle, app_id, name, origin_links)
                .map_err(Refused::Partition),
        }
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
        let free = match work.op.kind().into() {
            SlotKind::Read => true,
            SlotKind::Open => self.open.is_none(),
            SlotKind::Edit => self.edit.is_none() && self.replace.is_none(),
            _ => unreachable!("a collection operation has a collection slot"),
        };
        // A unit given back leaves the count of the one in its slot as it was.
        #[cfg(test)]
        if !free && self.seed == tests::Seed::CountedBeforeFull {
            if let Some(part) = self.served.as_mut() {
                part.posted(&work.op);
            }
        }
        if !free {
            return Err(NotPosted {
                why: Refused::Full,
                work: Posted::Origin(work),
            });
        }
        if let Some(part) = self.served.as_mut() {
            part.posted(&work.op);
        }
        match work.op {
            CollectionOp::Read { .. } => return Ok(self.read.replace(work).map(retired)),
            CollectionOp::Open { .. } => self.open = Some(work),
            // A replace posted behind an open waits for that open's answer and is admitted
            // on it.
            CollectionOp::Replace { .. } => {
                let behind = self.open.is_some();
                #[cfg(test)]
                let behind = behind && self.seed != tests::Seed::AheadOfTheOpen;
                self.replace = Some((work, self.opened || behind))
            }
            CollectionOp::CommitPage(_) => unreachable!("refused at admission"),
            CollectionOp::Edit(edit) => {
                self.edit = Some(Pending {
                    capability: work.capability,
                    edit,
                    tending: None,
                    passed: false,
                })
            }
        }
        Ok(None)
    }

    /// Run one unit. A waiting open goes first, and a waiting read unless a read has
    /// already passed the posted edit since that edit's last unit; then a waiting replace
    /// (a served partition holds no edit); then the edit's next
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
        if let Some((work, opened)) = self.replace.take() {
            return self.run_served(work, opened);
        }
        match self.edit.take() {
            Some(pending) => self.attempt(pending),
            None => self.maintain(),
        }
    }

    fn run(&mut self, work: CollectionWork<C>) -> Step<C> {
        if self.served.is_some() {
            return self.run_served(work, true);
        }
        let CollectionWork { capability, op } = work;
        let reply = match (self.engine.as_mut(), op) {
            (Some(port), CollectionOp::Open { app_id, name }) => {
                let opened = OriginPort::open(port, &app_id, &name);
                self.opened |= opened.is_ok();
                CollectionReply::Opened(opened)
            }
            (Some(port), CollectionOp::Read { from, limit }) => {
                CollectionReply::Read(OriginPort::read(port, &from, false, limit))
            }
            (Some(_), CollectionOp::Replace { .. }) => {
                CollectionReply::Replaced(Err(ReplaceRefusal::NotServed))
            }
            (_, op) => fenced(op),
        };
        self.answer(capability, reply)
    }

    /// A served collection's open, read or replace (`opened`: whether the collection was
    /// open when it was posted); it takes no edit. A read or a replace the store refused
    /// for now goes back to its slot, unanswered.
    fn run_served(&mut self, work: CollectionWork<C>, opened: bool) -> Step<C> {
        let CollectionWork { capability, mut op } = work;
        let unit = self.served_unit(&mut op, opened);
        #[cfg(test)]
        if let Some(part) = self.served.as_mut() {
            part.waited = matches!(unit, served::Unit::Later { .. });
        }
        let part = self.served.as_mut().expect("a served unit");
        match unit {
            served::Unit::Done(reply) => {
                part.fresh(&op);
                self.served_answer(capability, reply)
            }
            served::Unit::Tended => {
                self.replace = Some((CollectionWork { capability, op }, opened));
                Step::Ran
            }
            served::Unit::Later { dropped } => {
                if let Some(reply) = part.gives_up(&op, dropped) {
                    self.engine = self.engine.take().filter(|_| !dropped);
                    return self.served_answer(capability, reply);
                }
                if dropped {
                    self.engine = None;
                }
                // Back to its own kind's slot, which this step emptied: a unit parked for
                // its retry never takes the place of another posted unit.
                let work = CollectionWork { capability, op };
                match work.op {
                    #[cfg(test)]
                    CollectionOp::Open { .. } if self.seed == tests::Seed::ParkedInReplace => {
                        self.replace = Some((work, opened))
                    }
                    CollectionOp::Open { .. } => self.open = Some(work),
                    CollectionOp::Read { .. } => self.read = Some(work),
                    _ => self.replace = Some((work, opened)),
                }
                Step::Waiting
            }
        }
    }

    /// A served unit's answer. The open flag is the last open's answer; a replace's answer,
    /// whatever it is, ends the record of an attempt whose outcome was unknown.
    fn served_answer(&mut self, capability: C, reply: CollectionReply) -> Step<C> {
        #[cfg(test)]
        let keeps = self.seed == tests::Seed::KeepsUnknown;
        #[cfg(not(test))]
        let keeps = false;
        let part = self.served.as_mut().expect("a served answer");
        if matches!(reply, CollectionReply::Replaced(_)) && !keeps {
            part.unknown = None;
        }
        if let CollectionReply::Opened(opened) = &reply {
            #[cfg(test)]
            let sticks = self.opened && self.seed == tests::Seed::OpenedSticks;
            #[cfg(not(test))]
            let sticks = false;
            self.opened = opened.is_ok() || sticks;
        }
        self.answer(capability, reply)
    }

    fn served_unit(
        &mut self,
        op: &mut CollectionOp,
        opened: bool,
    ) -> served::Unit<CollectionReply> {
        use served::Unit::{Done, Later};
        let replace = matches!(op, CollectionOp::Replace { .. });
        #[cfg(test)]
        let opened = opened || self.seed == tests::Seed::OpenedSticks;
        if let CollectionOp::Edit(edit) = op {
            let why = OriginRefusal::SourceAssigned;
            let refused = EditReply::Refused { op: edit.op, why };
            return Done(CollectionReply::Edited(EditDelivery::Answer(refused)));
        }
        // Another writer took the directory: this writer answers every unit so, at once.
        let superseded = OriginRefusal::Store(StoreWhy::OpenAsCurrentWriter);
        #[cfg(test)]
        let once = self.served.as_ref().map(|part| part.seed) == Some(tests::Seed::SupersededOnce);
        #[cfg(not(test))]
        let once = false;
        if let Some(part) = self.served.as_mut().filter(|part| part.superseded && !once) {
            return Done(part.settled(op, superseded));
        }
        // A replace not admitted is refused by name, after the head has said whether an
        // earlier attempt whose outcome was unknown landed.
        let admitted = opened && self.opened;
        let unknown = (self.served.as_ref()).is_some_and(|part| part.unknown.is_some());
        #[cfg(test)]
        let unknown = unknown && self.seed != tests::Seed::KeepsUnknown;
        if replace && !admitted && !unknown {
            return Done(CollectionReply::Replaced(Err(ReplaceRefusal::NotOpened)));
        }
        // A handle a failure dropped is taken again first. A store another writer took
        // answers the unit at once, by name. While a replace's outcome is unknown it waits
        // for the store whatever else the reopen answers; otherwise a reopen the store
        // refuses for now waits, and another refusal is the answer.
        if self.engine.is_none() {
            let unknown = self
                .served
                .as_ref()
                .is_some_and(|part| part.unknown.is_some());
            match self.reopen() {
                Ok(()) => {}
                #[cfg(test)]
                Err(_)
                    if unknown
                        && self.served.as_ref().unwrap().seed == tests::Seed::SettleUnknown =>
                {
                    let why = OriginRefusal::Store(StoreWhy::ReopenStore);
                    return Done(CollectionReply::Replaced(Err(ReplaceRefusal::Port(why))));
                }
                #[cfg(test)]
                Err(Refused::Store(Refusal::Superseded { .. }))
                    if unknown && self.seed == tests::Seed::SupersededWaits =>
                {
                    return Later { dropped: true }
                }
                Err(Refused::Store(Refusal::Superseded { .. })) => {
                    let part = self.served.as_mut().expect("served");
                    part.superseded = true;
                    return Done(part.settled(op, superseded));
                }
                Err(why) if unknown || passes(&why) => return Later { dropped: true },
                Err(_) => return Done(fenced(op.clone())),
            }
        }
        let (Some(engine), Some(part)) = (self.engine.as_mut(), self.served.as_mut()) else {
            return Done(fenced(op.clone()));
        };
        match op {
            CollectionOp::Open { app_id, name } => {
                let Partition {
                    app_id: ours,
                    name: our_name,
                    ..
                } = self.partition;
                if (app_id.as_str(), name.as_str()) != (ours, our_name) {
                    return Done(CollectionReply::Opened(Err(OriginRefusal::Descriptor)));
                }
                match part.served.head(engine) {
                    Ok(head) => Done(CollectionReply::Opened(Ok(head))),
                    #[cfg(test)]
                    Err(why) if part.seed == tests::Seed::AnswerFailedOpen => {
                        Done(CollectionReply::Opened(Err(served::port(why))))
                    }
                    Err(why) if served::passing(&why) => served::later(&why),
                    Err(why) => Done(CollectionReply::Opened(Err(served::port(why)))),
                }
            }
            // A served read starts at the low cut; the runner asks no other.
            CollectionOp::Read { from, .. } if *from != exact_collection_api::Cut::Low => {
                let why = OriginRefusal::InvalidWindow(exact_collection_api::Invalid::Span);
                Done(CollectionReply::Read(Err(why)))
            }
            CollectionOp::Read { limit, .. } => {
                #[cfg(test)]
                if part.waited && part.seed == tests::Seed::DoubleAttempt {
                    let _ = part.served.read(engine, *limit);
                }
                match part.served.read(engine, *limit) {
                    Ok(window) => Done(CollectionReply::Read(Ok(window))),
                    #[cfg(test)]
                    Err(why) if part.seed == tests::Seed::AnswerFailedRead => {
                        Done(CollectionReply::Read(Err(served::port(why))))
                    }
                    Err(why) if served::passing(&why) => served::later(&why),
                    Err(why) => Done(CollectionReply::Read(Err(served::port(why)))),
                }
            }
            // After a busy commit, the slices the engine owes run first, one a step.
            CollectionOp::Replace { .. } if part.tending > 0 && engine.maintenance_owed() => {
                part.tending -= 1;
                match slice(engine) {
                    Some(_) => served::Unit::Tended,
                    None => Later { dropped: true },
                }
            }
            CollectionOp::Replace { rows } => {
                part.tending = 0;
                match part.replace(engine, rows, admitted) {
                    Done(replaced) => Done(CollectionReply::Replaced(replaced)),
                    Later { dropped } => Later { dropped },
                    served::Unit::Tended => served::Unit::Tended,
                }
            }
            CollectionOp::Edit(_) | CollectionOp::CommitPage(_) => unreachable!("answered above"),
        }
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

    // LLP 1172.026.006 §6. Reconcile on the writer thread before the runner
    // spends the original capability. Never post the points a second time.
    fn settled_step(&mut self) -> Step<C> {
        let posted = self
            .edit
            .as_ref()
            .map(|p| (p.edit.expected_head, p.edit.op));
        let mut step = self.step();
        let Step::Answered(Answer::Origin {
            reply: CollectionReply::Edited(delivery),
            ..
        }) = &mut step
        else {
            return step;
        };
        let Some((before, op)) = posted else {
            return step;
        };
        if *delivery != (EditDelivery::Reconcile { op }) {
            return step;
        }

        // A lost confirmation gets one more fresh handle and the same pair.
        // Any unresolved outcome keeps the handle fenced and the edit pending.
        for _ in 0..2 {
            if self.reopen().is_err() {
                break;
            }
            let Some(engine) = self.engine.as_mut() else {
                break;
            };
            let Ok(head) = OriginPort::head(engine) else {
                break;
            };
            if head == before {
                *delivery = EditDelivery::Answer(EditReply::Refused {
                    op,
                    why: OriginRefusal::Store(StoreWhy::RetryWhenAvailable),
                });
                return step;
            }
            if head.last_op != Some(op) || before.seq.checked_add(1) != Some(head.seq) {
                break;
            }
            match engine.confirm_origin(head) {
                Ok(()) => {
                    *delivery = EditDelivery::Answer(EditReply::Committed { op, head });
                    return step;
                }
                Err(OriginRefusal::Store(StoreWhy::ReopenStore)) => continue,
                Err(_) => break,
            }
        }
        self.engine = None;
        step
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
    Answer::Origin {
        capability,
        reply: replaced_read(),
    }
}

/// The collection reply for a waiting read superseded by a newer demand.
pub fn replaced_read() -> CollectionReply {
    CollectionReply::Read(Err(OriginRefusal::Store(StoreWhy::RetryWhenAvailable)))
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
    SlotKind::collection(&work.op).map(|_| ())
}

/// Whether `reply` carries the store's host failure: a commit's lost result, or the
/// reopen remedy on an open, a read or an edit refused before its commit.
fn host_failed(reply: &CollectionReply) -> bool {
    let why = match reply {
        CollectionReply::Edited(EditDelivery::Reconcile { .. }) => return true,
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { why, .. })) => why,
        CollectionReply::Opened(Err(why)) | CollectionReply::Read(Err(why)) => why,
        CollectionReply::Replaced(Err(ReplaceRefusal::Port(why))) => why,
        CollectionReply::Replaced(Err(ReplaceRefusal::Store(why))) => {
            return matches!(why, exact_collection_api::Refusal::HostFailure)
        }
        _ => return false,
    };
    *why == OriginRefusal::Store(StoreWhy::ReopenStore)
}

enum Selection {
    Origin(CollectionId),
    Served(served::Served),
}

fn select(partition: Partition<'_>) -> Result<(Selection, served::Lookups), Refused> {
    let Partition {
        schema,
        app_id,
        name,
        origin_links,
    } = partition;
    // The origin's admission computes the collection's id; only a collection it
    // refuses because a source is assigned to it looks for that source.
    let mut lookups = served::Lookups::default();
    let selection = match check_catalog(schema, app_id, name, origin_links.is_some()) {
        Ok(collection) => Selection::Origin(collection.id),
        Err(OriginRefusal::SourceAssigned) => {
            let served = served::Served::of(schema, app_id, name, &mut lookups);
            Selection::Served(served.ok_or(Refused::Partition(OriginRefusal::SourceAssigned))?)
        }
        Err(why) => return Err(Refused::Partition(why)),
    };
    Ok((selection, lookups))
}

fn absolute_path(path: &Path) -> Result<PathBuf, Refused> {
    std::path::absolute(path).map_err(|why| Refused::Store(Refusal::HostFailure(why.to_string())))
}

fn open_next_checked<D: StoreDirectory, T>(
    directory: &D,
    path: &Path,
    mut prepare: impl FnMut(&dyn StoreRead) -> Result<(T, OpenDecision), Refused>,
) -> Result<(D::Handle, Epoch, T), Refused> {
    let mut admission = None;
    let opened = directory
        .open_next_when(path, &mut |store| match prepare(store) {
            Ok((prepared, decision)) => {
                admission = Some(Ok(prepared));
                decision
            }
            Err(why) => {
                admission = Some(Err(why));
                OpenDecision::Reject
            }
        })
        .map_err(Refused::Store)?;
    if let Some((handle, epoch)) = opened {
        if let Some(Ok(prepared)) = admission {
            return Ok((handle, epoch, prepared));
        }
    } else if let Some(Err(why)) = admission {
        return Err(why);
    }
    Err(Refused::Store(Refusal::CannotRecover(
        "use a store directory that honors the launch admission result".into(),
    )))
}

/// Whether a reopen refused with `why` can succeed later: the store was busy or failed.
fn passes(why: &Refused) -> bool {
    use OriginRefusal::{RecoveryRequired, Store};
    match why {
        Refused::Store(why) => matches!(why, Refusal::Busy | Refusal::HostFailure(_)),
        Refused::Origin(why) => matches!(
            why,
            Store(StoreWhy::RetryWhenAvailable | StoreWhy::ReopenStore) | RecoveryRequired
        ),
        _ => false,
    }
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
        CollectionOp::Replace { .. } => CollectionReply::Replaced(Err(ReplaceRefusal::Port(why))),
        CollectionOp::CommitPage(_) => CollectionReply::Paged(Box::new(Err(
            exact_collection_door::PageRefused::Replace(ReplaceRefusal::Port(why)),
        ))),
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
mod worker_order_tests;

#[cfg(test)]
mod law_tests;

#[cfg(test)]
mod served_tests;

#[cfg(test)]
mod served_outcome_tests;

#[cfg(test)]
mod served_settles_tests;

#[cfg(test)]
mod served_faults_tests;

#[cfg(test)]
mod served_lost_tests;

#[cfg(test)]
mod close_tests;

#[cfg(test)]
mod served_refusals_tests;
