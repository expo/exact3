//! The one writer of a partition's directory (LLP 1172.026.006 §9, patch 4).
//!
//! A writer holds the partition's one writable store handle and runs one posted piece of
//! work at a time: [`Writer::post`] queues it and [`Writer::step`] runs the oldest and
//! returns its capability and reply for the host to deliver. It has no thread, channel or
//! clock; a native carrier's thread calls `step`.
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
    CollectionOp, CollectionReply, CollectionWork, EditDelivery, EditReply, OriginPort,
    OriginRefusal,
};
use exact_store_api::{Epoch, Refusal, StoreDirectory};
use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};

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
///         Store(_) | Partition(_) | Origin(_) | EditOutstanding => {}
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
    /// An edit is posted and has not yet run. The writer holds one posted edit until
    /// `step` runs it; it does not learn when the host delivers the answer. The door
    /// releases the next edit only after that delivery, and an edit's expected head
    /// refuses one posted out of order.
    EditOutstanding,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(why) => fmt::Display::fmt(why, f),
            Self::Partition(why) | Self::Origin(why) => fmt::Display::fmt(why, f),
            Self::EditOutstanding => f.write_str("an edit is posted; post the next once it is run"),
        }
    }
}

/// Work the writer did not queue, given back with the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct NotPosted<C> {
    pub why: Refused,
    pub work: Posted<C>,
}

/// A mutation of the writer, which only the tests construct.
#[cfg(not(test))]
#[derive(Default)]
struct Seed;
#[cfg(test)]
use tests::Seed;

/// The partition's one writer. `D` must hold the directory's lease exclusively.
pub struct Writer<'a, D: StoreDirectory, C> {
    directory: D,
    path: PathBuf,
    epoch: Epoch,
    partition: Partition<'a>,
    /// None while fenced: the handle was dropped after a host failure.
    engine: Option<Engine<'a, D::Handle>>,
    posted: VecDeque<Posted<C>>,
    /// Whether a posted open of the origin succeeded. It can name only the partition's
    /// origin, so a reopen opens that one again.
    opened: bool,
    #[cfg(test)]
    seed: Seed,
}

impl<'a, D: StoreDirectory, C> Writer<'a, D, C> {
    /// Take the directory as a new writer. Its epoch is above every epoch an earlier launch
    /// took and every epoch any open recorded since the store was created or last destroyed;
    /// a new store's is 1. A destroy starts the epochs again, so it ends this writer first.
    pub fn launch(directory: D, path: &Path, partition: Partition<'a>) -> Result<Self, Refused> {
        Self::seeded(directory, path, partition, Default::default())
    }

    fn seeded(
        directory: D,
        path: &Path,
        partition: Partition<'a>,
        seed: Seed,
    ) -> Result<Self, Refused> {
        #[cfg(not(test))]
        let Seed = seed;
        // A catalog that does not select the origin is refused before the directory is touched.
        #[cfg(test)]
        let unchecked = seed == Seed::Unchecked;
        #[cfg(not(test))]
        let unchecked = false;
        if !unchecked {
            let Partition {
                schema,
                app_id,
                name,
            } = partition;
            OriginInterim::admit(schema, app_id, name).map_err(Refused::Partition)?;
        }
        let (handle, epoch) = directory.open_next(path).map_err(Refused::Store)?;
        let mut writer = Self {
            directory,
            path: path.to_owned(),
            epoch,
            partition,
            engine: None,
            posted: VecDeque::new(),
            opened: false,
            #[cfg(test)]
            seed,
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

    /// Queue `work` behind what is posted. A second edit while one is posted and not yet
    /// run is refused, and given back.
    pub fn post(&mut self, work: Posted<C>) -> Result<(), NotPosted<C>> {
        let edit = |Posted::Origin(work): &Posted<C>| matches!(work.op, CollectionOp::Edit(_));
        if edit(&work) && self.posted.iter().any(edit) {
            let why = Refused::EditOutstanding;
            return Err(NotPosted { why, work });
        }
        self.posted.push_back(work);
        Ok(())
    }

    /// Run the oldest posted work and return its answer. With nothing posted, run one slice
    /// of the store's owed maintenance and return none; its result answers no work. An
    /// answer that carries the store's host failure drops the handle before it returns.
    pub fn step(&mut self) -> Option<Answer<C>> {
        let Some(Posted::Origin(CollectionWork { capability, op })) = self.posted.pop_front()
        else {
            self.maintain();
            return None;
        };
        let reply = match (self.engine.as_mut(), op) {
            (Some(port), CollectionOp::Open { app_id, name }) => {
                let opened = OriginPort::open(port, &app_id, &name);
                self.opened |= opened.is_ok();
                CollectionReply::Opened(opened)
            }
            (Some(port), CollectionOp::Edit(edit)) => {
                CollectionReply::Edited(OriginPort::edit(port, edit))
            }
            (Some(port), CollectionOp::Read { from, limit }) => {
                CollectionReply::Read(OriginPort::read(port, &from, false, limit))
            }
            (None, op) => fenced(op),
        };
        #[cfg(test)]
        let reply = tests::seeded_reply(self.seed, self.engine.as_mut(), reply);
        if host_failed(&reply) {
            // Fence the handle: drop it, releasing the lease.
            self.engine = None;
        }
        Some(Answer::Origin { capability, reply })
    }

    /// The engine knows its debt: a slice is owed after each commit and stays owed after
    /// a refused slice. With nothing owed this calls no store method.
    fn maintain(&mut self) {
        use exact_collection_api::Refusal::{HostFailure, LostAuthority};
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        if let Err(HostFailure | LostAuthority) = engine.maintain() {
            self.engine = None;
        }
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
