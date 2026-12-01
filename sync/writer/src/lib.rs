//! A partition's one writer for Notes (LLP 1203.000 §3.3, §3.6 and §6.1).
//!
//! Give a path to one store directory implementation for its lifetime. A host
//! reaches the directory at this writer's epoch only through this writer. If a
//! second handle commits at the same epoch while a call is kept, it can change
//! that call's answer because the store treats both handles as the same writer.
//! Launch with a fresh candidate installation, read the loaded window and post
//! certification before posting writes or exchanging bytes. Call [Writer::step]
//! on the owning thread and deliver each returned reply with its capability. Each
//! step attempts one post or runs one maintenance slice. While [Writer::active]
//! is true, keep stepping even after [Writer::owed] clears: the next step retries
//! the post. Read the session between steps. An empty step tends the store.
//! Dropping the writer discards its active and queued work and its held capability.
//!
//! The host carries [Writer::request] bytes to the server and posts its reply as
//! [Work::Install]. The host paces [Writer::recover] after a failed or unsettled call
//! and stops recovering this launch when [Writer::retired] is true. An unsettled
//! write, dismissal, edit or install keeps its capability until recovery can deliver
//! a definite reply. A certification whose commit loses its answer reports that
//! failure at once, keeps no capability, and leaves certification to a later round.
//! If a slice for an active call fences the engine, that call answers with a definite
//! failure after one recovery round, even if recovery retires the writer. A held
//! call still awaiting settlement at retirement has an unknown outcome.

#![forbid(unsafe_code)]

mod grant;
mod handle;

use exact_collection::Engine;
use exact_collection_api::{Collection, Descriptor, DescriptorError, Holding, Scalar};
use exact_store_api::{Epoch, Refusal, StoreDirectory};
use exact_sync_api::{
    Availability, CallError, Dismissed, Edit, Edited, Failure, Handle, Installation, Installed,
    Intent, Limits, Poll, Session, Settlement, Start, Stopped, ViewRow, Write, Written,
};
use exact_sync_client::{notes, ReferenceClient};
use exact_sync_device::{Binding, Error, Table};
use std::{collections::VecDeque, fmt, path::Path, sync::Arc};

use grant::{fences, Grant, SessionPort};

const BUSY_COMMIT_SLICE_LIMIT: usize = 28;

/// The Notes source and its resident notes and device-only drafts tables.
#[derive(Clone, Copy)]
pub struct Partition<'a> {
    /// The catalog for this binding, kept for reopening.
    pub catalog: &'a Descriptor<'a>,
    /// The source and the two tables in the catalog.
    pub binding: Binding,
    /// The server incarnation this store belongs to once certified.
    pub incarnation: u64,
    /// The host's fresh candidate. A stored installation takes precedence.
    pub installation: Installation,
    /// The session's limits, identical across launches of an existing store.
    pub limits: Limits,
}

/// Why launch could not take the directory or build its engine.
///
/// ```compile_fail,E0004
/// use exact_sync_writer::Refused;
/// fn classify(refused: Refused) {
///     match refused {
///         Refused::Store(_) | Refused::Catalog(_) | Refused::Binding => (),
///     }
/// }
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The directory refused the exclusive open.
    Store(Refusal),
    /// The catalog could not open as a collection engine.
    Catalog(DescriptorError),
    /// The catalog and binding do not describe one Notes source and its drafts.
    Binding,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Catalog(error) => error.fmt(f),
            Self::Binding => f.write_str("bind one Notes source and its device-only drafts table"),
        }
    }
}

impl std::error::Error for Refused {}

/// One call for the session, with all inputs owned by the queue.
///
/// ```compile_fail,E0004
/// use exact_sync_writer::Work;
/// fn classify(work: Work) {
///     match work {
///         Work::Certify | Work::Write { .. } | Work::Dismiss { .. }
///         | Work::Edit(_) | Work::Install(_) => (),
///     }
/// }
/// ```
#[non_exhaustive]
#[derive(Debug)]
pub enum Work {
    /// Certify the image loaded at launch before serving writes or exchanging replies.
    Certify,
    /// Save the intent and its device-only edits in one batch.
    Write { intent: Intent, edits: Vec<Edit> },
    /// Dismiss a kept refusal in the same batch as the supplied edits.
    Dismiss { handle: Handle, edits: Vec<Edit> },
    /// Apply unconditional device-only edits in one batch.
    Edit(Vec<Edit>),
    /// Install the reply bytes carried back by the host.
    Install(Vec<u8>),
}

/// A call queued with the host's capability for delivering its answer.
#[derive(Debug)]
pub struct Posted<C> {
    pub capability: C,
    pub work: Work,
}

/// The session's answer to the corresponding call.
///
/// ```compile_fail,E0004
/// use exact_sync_writer::Reply;
/// fn classify(reply: Reply) {
///     match reply {
///         Reply::Certified(_) | Reply::Written(_) | Reply::Dismissed(_)
///         | Reply::Edited(_) | Reply::Installed(_) => (),
///     }
/// }
/// ```
#[non_exhaustive]
#[derive(Debug)]
pub enum Reply {
    Certified(Availability<Error>),
    Written(Written<Error>),
    Dismissed(Dismissed<Error>),
    Edited(Edited<Error>),
    Installed(Installed<Error>),
}

/// One answer, with the capability from the post that produced it.
///
/// ```compile_fail,E0638
/// use exact_sync_writer::Answer;
/// fn split(answer: Answer<()>) {
///     let Answer { capability, reply } = answer;
/// }
/// ```
#[non_exhaustive]
#[derive(Debug)]
pub struct Answer<C> {
    pub capability: C,
    pub reply: Reply,
}

/// A call whose commit outcome is still unknown.
///
/// ```compile_fail,E0004
/// use exact_sync_writer::Held;
/// fn classify(held: Held) {
///     match held {
///         Held::Write { .. } | Held::Dismiss | Held::Edit | Held::Install => (),
///     }
/// }
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Held {
    /// The issued handle includes the installation and write number. The key is
    /// present for an add, even if the add makes no row.
    Write {
        handle: Handle,
        key: Option<Vec<u8>>,
    },
    Dismiss,
    Edit,
    Install,
}

impl Reply {
    fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Certified(Availability::Busy)
                | Self::Written(Written::Busy)
                | Self::Dismissed(Dismissed::Busy)
                | Self::Edited(Edited::Busy)
                | Self::Installed(Installed::Busy)
        )
    }

    fn after_failed_slice(self, error: exact_collection_api::Refusal) -> Self {
        let error = Error::Collection(error);
        if matches!(self, Self::Certified(_)) {
            return Self::Certified(Availability::Failed(Arc::new(Failure::Certify(
                CallError::Store(error),
            ))));
        }
        let failure = Failure::Commit(CallError::Store(error));
        match self {
            Self::Written(_) => Self::Written(Written::StoreFailed(failure)),
            Self::Dismissed(_) => Self::Dismissed(Dismissed::StoreFailed(failure)),
            Self::Edited(_) => Self::Edited(Edited::StoreFailed(failure)),
            Self::Installed(_) => Self::Installed(Installed::StoreFailed(failure)),
            Self::Certified(_) => unreachable!("certification has its own failure type"),
        }
    }
}

struct Active<C> {
    post: Posted<C>,
    busy: Reply,
    slices: usize,
}

/// Holds one directory lease and drives a Notes session. Both directory opens must
/// grant exclusive handles. Use the same path for the lifetime of the writer.
pub struct Writer<'a, D: StoreDirectory, C> {
    epoch: Epoch,
    session: Session<ReferenceClient, SessionPort<'a, D>>,
    grant: Grant<'a, D>,
    posted: VecDeque<Posted<C>>,
    active: Option<Active<C>>,
    held: Option<(C, Held)>,
}

impl<'a, D: StoreDirectory, C> Writer<'a, D, C> {
    /// Take the directory at its next epoch and load the session. A refused
    /// directory open preserves every row and may have raised the recorded epoch.
    /// An earlier writer that finds the raised epoch at its next reopen retires.
    /// An open may leave a lease file or fold a stopped writer's log. After a
    /// successful open, the engine may initialize the layout. The session load
    /// commits nothing.
    /// Read [Self::availability] for the session load's outcome.
    pub fn launch(directory: D, path: &Path, partition: Partition<'a>) -> Result<Self, Refused> {
        partition.validate()?;
        let (handle, epoch) = directory.open_next(path).map_err(Refused::Store)?;
        let engine =
            Engine::new_with_local_collections(partition.catalog, handle::Handle::new(handle))
                .map_err(Refused::Catalog)?;
        let grant = Grant::new(directory, path, epoch, partition, engine);
        let port = grant.port(partition);
        let session = Session::open(
            port,
            partition.incarnation,
            partition.installation,
            partition.limits,
        );
        Ok(Self {
            epoch,
            session,
            grant,
            posted: VecDeque::new(),
            active: None,
            held: None,
        })
    }

    /// Queue one call behind all waiting calls, with its original capability.
    pub fn post(&mut self, work: Posted<C>) {
        self.posted.push_back(work);
    }

    /// Attempt one post or tend the store once. A first busy answer keeps the
    /// post active. Each subsequent step runs one owed slice, up to 28, and
    /// later retries the post once. A refused slice ends the active call.
    /// An unknown outcome keeps its capability for [Self::recover].
    /// A slice that fences the engine runs one recovery round in that step.
    pub fn step(&mut self) -> Option<Answer<C>> {
        if self.held.is_some() {
            return None;
        }
        if let Some(active) = self.active.take() {
            return self.step_active(active);
        }
        let Some(post) = self.posted.pop_front() else {
            if self.grant.maintain().as_ref().is_err_and(fences) {
                self.session.recover_after_fence();
            }
            return None;
        };
        self.attempt(post, false)
    }

    fn step_active(&mut self, mut active: Active<C>) -> Option<Answer<C>> {
        if !self.owed() {
            return self.attempt(active.post, true);
        }
        active.slices += 1;
        let reply = match self.grant.maintain() {
            Ok(more) if !more || active.slices < BUSY_COMMIT_SLICE_LIMIT => {
                self.active = Some(active);
                return None;
            }
            Err(error) if fences(&error) => {
                if matches!(active.busy, Reply::Certified(_)) {
                    // Recover the lease without committing the refused certification.
                    self.session.reload_after_fence();
                } else {
                    self.session.recover_after_fence();
                }
                active.busy.after_failed_slice(error)
            }
            Ok(_) | Err(_) => active.busy,
        };
        Some(Answer {
            capability: active.post.capability,
            reply,
        })
    }

    fn attempt(&mut self, post: Posted<C>, retry: bool) -> Option<Answer<C>> {
        let mut unknown = None;
        let reply = match &post.work {
            Work::Certify => Reply::Certified(self.session.certify()),
            Work::Write { intent, edits } => {
                let written = self.session.write(intent, edits);
                unknown = self.grant.take_unknown_write();
                Reply::Written(written)
            }
            Work::Dismiss { handle, edits } => {
                Reply::Dismissed(self.session.dismiss(*handle, edits))
            }
            Work::Edit(edits) => Reply::Edited(self.session.edit(edits)),
            Work::Install(bytes) => Reply::Installed(self.session.install(bytes)),
        };
        if !retry && reply.is_busy() {
            self.active = Some(Active {
                post,
                busy: reply,
                slices: 0,
            });
            return None;
        }
        let held = match &reply {
            Reply::Written(Written::Unsettled { number }) => {
                let handle = unknown.expect("an unsettled write issued a handle");
                debug_assert_eq!(*number, handle.number);
                let Work::Write { intent, .. } = &post.work else {
                    unreachable!("a write reply belongs to a write");
                };
                let (_, key) =
                    notes::encode_saved(intent).expect("an unsettled write passed the codec");
                Held::Write { handle, key }
            }
            Reply::Dismissed(Dismissed::Unsettled) => Held::Dismiss,
            Reply::Edited(Edited::Unsettled) => Held::Edit,
            Reply::Installed(Installed::Unsettled) => Held::Install,
            _ => {
                return Some(Answer {
                    capability: post.capability,
                    reply,
                })
            }
        };
        self.held = Some((post.capability, held));
        None
    }

    /// Run one recovery round at this launch's epoch. Return a settled call with
    /// its original capability. Read [Self::availability] and [Self::failure]
    /// for the round's state. A busy reopen can be retried. A superseded writer
    /// stays retired and keeps any unsettled call until it is dropped. Recovery
    /// leaves an active call to `step`. If a recovery commit was busy, each round
    /// tends at most one owed slice before a later round can retry.
    pub fn recover(&mut self) -> Option<Answer<C>> {
        if self.retired() || self.active() {
            return None;
        }
        let availability = if self.session.recovery_busy() && self.owed() {
            if !self.grant.maintain().as_ref().is_err_and(fences) {
                return None;
            }
            self.session.recover_after_fence()
        } else {
            self.session.recover()
        };
        if availability != Availability::Ready {
            return None;
        }
        let (capability, held) = self.held.take()?;
        let reply = match (held, self.session.settled()) {
            (Held::Write { handle, .. }, Some(Settlement::Write(answer))) => {
                if let Written::Saved { handle: saved, .. } = answer {
                    debug_assert_eq!(handle, *saved);
                }
                Reply::Written(answer.clone())
            }
            (Held::Dismiss, Some(Settlement::Dismiss(answer))) => Reply::Dismissed(answer.clone()),
            (Held::Edit, Some(Settlement::Edit(answer))) => Reply::Edited(answer.clone()),
            (Held::Install, None) => Reply::Installed(Installed::Reopened),
            _ => unreachable!("a ready session settled the held call"),
        };
        Some(Answer { capability, reply })
    }

    /// Whether a definitely unsaved call is waiting for slices or its retry.
    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    /// The call whose outcome is still unknown, including after retirement.
    pub fn held(&self) -> Option<Held> {
        self.held.as_ref().map(|(_, call)| call.clone())
    }

    /// Whether the live engine owes maintenance.
    pub fn owed(&self) -> bool {
        self.grant.owed()
    }

    /// The latest slice's refusal, cleared by a successful slice or when
    /// the engine drops. While present, wait at the host's pace before the
    /// next [Self::step]. If the refusal is full, free space.
    pub fn tending(&self) -> Option<Refusal> {
        self.grant.tending()
    }

    /// The whole folded view of the loaded or certified in-memory holding.
    pub fn window(&self) -> Option<Vec<ViewRow>> {
        self.session.window()
    }

    /// A slice of the loaded or certified view, available when no call is held.
    pub fn read(&self, start: Start<'_>, limit: usize) -> Option<Vec<ViewRow>> {
        self.session.read(start, limit)
    }

    /// The certified session's pending writes and kept refusals in number order.
    pub fn writes(&self) -> Option<Vec<Write>> {
        self.session.writes()
    }

    /// The certified session's count of saved writes awaiting an installed verdict.
    pub fn waiting(&self) -> Option<u64> {
        self.session.waiting()
    }

    /// The session's status for a write handle, if the session has an owner.
    pub fn poll(&self, handle: Handle) -> Option<Result<Poll, CallError<Error>>> {
        self.session.poll(handle)
    }

    /// The session's next request bytes, if certified and still exchanging.
    pub fn request(&self) -> Option<Vec<u8>> {
        self.session.request()
    }

    /// The session's availability. Failure and unsettled work prevent app calls.
    pub fn availability(&self) -> Availability<Error> {
        self.session.availability()
    }

    /// The session's cause of failure or paused recovery, even when availability
    /// reports an unsettled call.
    pub fn failure(&self) -> Option<Failure<Error>> {
        self.session.failure().cloned()
    }

    /// Whether the grant has permanently lost this launch's epoch. Once true,
    /// it stays true. Stop scheduling recovery for this writer.
    pub fn retired(&self) -> bool {
        self.grant.retired()
    }

    /// The session's reason for stopping exchanges.
    pub fn stopped(&self) -> Stopped {
        self.session.stopped()
    }

    /// The session's revision for this launch.
    pub fn revision(&self) -> u64 {
        self.session.revision()
    }

    /// The directory epoch held by this launch, including while fenced.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }
}

impl Partition<'_> {
    fn validate(self) -> Result<(), Refused> {
        let Binding {
            source,
            notes,
            drafts,
        } = self.binding;
        let [owner] = self.catalog.sources else {
            return Err(Refused::Binding);
        };
        if owner.id != source
            || owner.collections != [notes.collection]
            || notes.collection == drafts.collection
            || self.catalog.collections.len() != 2
        {
            return Err(Refused::Binding);
        }
        let note_table = self
            .catalog
            .collection(notes.collection)
            .map_err(|_| Refused::Binding)?;
        let draft_table = self
            .catalog
            .collection(drafts.collection)
            .map_err(|_| Refused::Binding)?;
        if !fits_table(note_table, notes, &[Scalar::Text; 3])
            || note_table
                .fields
                .iter()
                .map(|field| field.number)
                .ne([1, 2, 3])
            || !fits_table(draft_table, drafts, &[Scalar::Bytes; 2])
            || note_table.prefix_len != 0
            || !matches!(note_table.order, [order] if !order.descending && note_table.primary == [order.field])
        {
            return Err(Refused::Binding);
        }
        self.catalog
            .validate_with_local_collections()
            .map_err(Refused::Catalog)
    }
}

fn fits_table(collection: &Collection<'_>, table: Table, scalars: &[Scalar]) -> bool {
    collection.shape == table.shape
        && collection.version == table.version
        && collection.holding == Holding::Resident
        && collection.fields.len() == scalars.len()
        && collection
            .fields
            .first()
            .is_some_and(|key| collection.primary == [key.number])
        && collection
            .fields
            .iter()
            .zip(scalars)
            .all(|(field, scalar)| field.scalar == *scalar && !field.nullable)
}
