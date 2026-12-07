//! The runner's collection door for a synced Notes partition (LLP 1203.000 §6.1).
//!
//! Step active calls and pace recovery rounds while `Door::recovery_owed` is true.
//! After a recovery answer, keep stepping until a step returns none. Work behind
//! the held call had no wake of its own. The host keeps any edit returned by
//! `post` and posts it again after the slot opens.
//! After a committed edit or when the exchange timer fires, send `request`
//! if available and queue the reply with `install`. Keep one request in flight.
//!
//! A busy reopen cannot distinguish a live successor from a short wait. The
//! host bounds that wait and calls `retire` when it expires or at shutdown. It
//! steps the retired door to drain answers, then drops it to release the lease.

#![forbid(unsafe_code)]

mod refusals;
pub mod served;

use exact_collection_api::{Collection, Cut, Identity, Invalid, Located, Presented, Row, Value};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, OriginHead, OriginRefusal, OriginWindow, ReplaceRefusal, Write as TurnWrite,
};
use exact_store_api::{Epoch, Refusal, StoreDirectory};
use exact_sync_api::{
    Availability, CallError, Dismissed, Failure, Handle, Installed, Intent, Poll, Start, Stopped,
    ViewRow, Write, Written,
};
use exact_sync_device::{Error, Table};
use exact_sync_writer::{Answer, Held, Partition, Posted, Refused, Reply, Work, Writer};
use std::{collections::VecDeque, path::Path, sync::Arc};

/// The app's declaration of the Notes collection and its two-text-field row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppCollection<'a> {
    pub app_id: &'a str,
    pub name: &'a str,
    /// The shape identifier in the app plan.
    pub shape: u32,
    /// The shape version in the app plan.
    pub version: u32,
}

/// The synced partition's side of the collection door.
pub struct Door<'a, D: StoreDirectory, C> {
    writer: Writer<'a, D, Token>,
    notes: &'a Collection<'a>,
    table: Table,
    app: AppCollection<'a>,
    queue: VecDeque<Queued<C>>,
    in_flight: Option<InFlight<C>>,
    edit_outstanding: bool,
    opened: bool,
    retired_by_host: bool,
    head: OriginHead,
}

enum Queued<C> {
    Collection(CollectionWork<C>),
    Install(Vec<u8>),
    Dismiss(Handle),
}

enum InFlight<C> {
    Open(C),
    Edit {
        capability: C,
        op: OperationId,
        read_passed: bool,
    },
    Install,
    Dismiss,
}

enum Token {
    Open,
    Edit,
    Install,
    Dismiss,
}

/// One answer for the runner or the host.
#[derive(Debug)]
#[non_exhaustive]
pub enum Stepped<C> {
    /// The runner's answer, for the host to deliver with its capability.
    Collection {
        capability: C,
        reply: CollectionReply,
    },
    /// The answer to the host's install.
    Installed(Installed<Error>),
    /// The answer to the host's dismissal.
    Dismissed(Dismissed<Error>),
}

impl<'a, D: StoreDirectory, C> Door<'a, D, C> {
    /// Take the directory as the partition's one writer. The writer's launch
    /// refuses a notes table not ordered ascending by its one text key.
    pub fn launch(
        directory: D,
        path: &Path,
        mut partition: Partition<'a>,
        app: AppCollection<'a>,
    ) -> Result<Self, Refused> {
        let table = partition.binding.notes;
        if collection_id(app.app_id, app.name) != Ok(table.collection) {
            return Err(Refused::Binding);
        }
        let notes = partition
            .catalog
            .collection(table.collection)
            .map_err(|_| Refused::Binding)?;
        partition.notes_name = app.name;
        Ok(Self {
            writer: Writer::launch(directory, path, partition)?,
            notes,
            table,
            app,
            queue: VecDeque::new(),
            in_flight: None,
            edit_outstanding: false,
            opened: false,
            retired_by_host: false,
            head: OriginHead::default(),
        })
    }

    /// Queue the runner's work. Return a second edit unchanged while an edit
    /// is queued or awaiting its answer.
    pub fn post(&mut self, work: CollectionWork<C>) -> Result<(), CollectionWork<C>> {
        if matches!(work.op, CollectionOp::Edit(_)) {
            if self.edit_outstanding {
                return Err(work);
            }
            self.edit_outstanding = true;
        }
        self.queue.push_back(Queued::Collection(work));
        Ok(())
    }

    /// Queue the host's dismissal of a kept refusal. Its answer is `Stepped::Dismissed`.
    pub fn dismiss(&mut self, handle: Handle) {
        self.queue.push_back(Queued::Dismiss(handle));
    }

    /// Queue the host's own install of a server's reply.
    pub fn install(&mut self, reply: Vec<u8>) {
        self.queue.push_back(Queued::Install(reply));
    }

    /// Run one queued operation or one writer step. A held call blocks the
    /// queue. One oldest read can pass an active edit before its retry.
    pub fn step(&mut self) -> Option<Stepped<C>> {
        if self.retired() {
            return self.retire_in_flight().or_else(|| self.retire_next());
        }
        if self.in_flight.is_some() && !self.admit_read_during_retry() {
            let answer = self.writer.step();
            return self.finish(answer);
        }
        match self.queue.pop_front() {
            Some(Queued::Collection(work)) => self.run_collection(work),
            Some(Queued::Install(reply)) => self.start(InFlight::Install, Work::Install(reply)),
            Some(Queued::Dismiss(handle)) if self.opened => self.start(
                InFlight::Dismiss,
                Work::Dismiss {
                    handle,
                    edits: vec![],
                },
            ),
            Some(Queued::Dismiss(_)) => {
                let state = match self.availability() {
                    // Recovery may certify the writer before the runner opens the door.
                    Availability::Ready => Availability::Opened,
                    state => state,
                };
                Some(Stepped::Dismissed(Dismissed::Unavailable(state)))
            }
            None => {
                self.writer.step();
                None
            }
        }
    }

    /// Run one recovery round and return the held call's answer if it settles
    /// or the writer retires. An active call waits for `step`.
    /// A busy reopen cannot distinguish a live successor from a short wait.
    /// The host bounds the wait and calls `retire` when it expires.
    pub fn recover(&mut self) -> Option<Stepped<C>> {
        if self.retired_by_host {
            return None;
        }
        let answer = self.writer.recover();
        self.finish(answer)
    }

    /// Give the directory up for good. The door then answers as one whose writer was
    /// superseded and never calls the store again.
    pub fn retire(&mut self) {
        if !self.retired() {
            self.retired_by_host = true;
        }
    }

    /// Whether a definitely unsaved call is waiting for slices or its retry.
    pub fn active(&self) -> bool {
        !self.retired_by_host && self.writer.active()
    }

    /// Whether a call has entered the writer and still needs an answer.
    pub fn call_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Whether the next step would run a newly queued read.
    pub fn would_run_read(&self) -> bool {
        self.queue.is_empty()
            && (!self.call_in_flight() || (!self.retired() && self.read_can_pass_retry()))
    }

    /// Whether the host should run another recovery round, including certification
    /// after a reopen of a door the runner has already opened.
    pub fn recovery_owed(&self) -> bool {
        if self.retired() {
            return false;
        }
        let state = self.availability();
        matches!(state, Availability::Unsettled | Availability::Failed(_))
            || (self.opened && state != Availability::Ready)
            || self.held().is_some()
    }

    /// The writer's call whose outcome is unknown, including after retirement.
    pub fn held(&self) -> Option<Held> {
        self.writer.held()
    }

    /// The head the next reply would carry.
    pub fn head(&self) -> OriginHead {
        self.head
    }

    /// The writer's next request bytes, if ready and exchanging.
    pub fn request(&self) -> Option<Vec<u8>> {
        if self.retired_by_host {
            return None;
        }
        self.writer.request()
    }

    /// Whether an idle writer step would run a maintenance slice.
    pub fn owed(&self) -> bool {
        !self.retired_by_host && self.writer.owed()
    }

    /// The writer's latest idle maintenance refusal.
    pub fn tending(&self) -> Option<Refusal> {
        if self.retired_by_host {
            return None;
        }
        self.writer.tending()
    }

    /// The session's revision for this launch.
    pub fn revision(&self) -> u64 {
        self.writer.revision()
    }

    /// The directory epoch held by this launch.
    pub fn epoch(&self) -> Epoch {
        self.writer.epoch()
    }

    /// The session's availability.
    pub fn availability(&self) -> Availability<Error> {
        let state = self.writer.availability();
        if self.retired_by_host && state != Availability::Unsettled {
            return Availability::Failed(Arc::new(Self::retirement_failure()));
        }
        state
    }

    /// The session's cause of failure or paused recovery.
    pub fn failure(&self) -> Option<Failure<Error>> {
        if self.retired_by_host {
            return Some(Self::retirement_failure());
        }
        self.writer.failure()
    }

    /// Whether the door permanently gave up its epoch or the writer lost it.
    pub fn retired(&self) -> bool {
        self.retired_by_host || self.writer.retired()
    }

    /// The session's reason for stopping exchanges.
    pub fn stopped(&self) -> Stopped {
        self.writer.stopped()
    }

    /// Pending writes and kept refusals in write number order.
    pub fn writes(&self) -> Option<Vec<Write>> {
        if self.retired_by_host {
            return None;
        }
        self.writer.writes()
    }

    /// The number of saved writes awaiting a verdict.
    pub fn waiting(&self) -> Option<u64> {
        if self.retired_by_host {
            return None;
        }
        self.writer.waiting()
    }

    /// The writer's current status for a saved write handle.
    pub fn poll(&self, handle: Handle) -> Option<Result<Poll, CallError<Error>>> {
        if self.retired_by_host {
            return None;
        }
        self.writer.poll(handle)
    }

    fn retirement_failure() -> Failure<Error> {
        Failure::Load(Error::Collection(
            exact_collection_api::Refusal::LostAuthority,
        ))
    }

    fn read_can_pass_retry(&self) -> bool {
        self.active()
            && matches!(
                self.in_flight,
                Some(InFlight::Edit {
                    read_passed: false,
                    ..
                })
            )
    }

    fn admit_read_during_retry(&mut self) -> bool {
        if !self.read_can_pass_retry()
            || !matches!(
                self.queue.front(),
                Some(Queued::Collection(CollectionWork {
                    op: CollectionOp::Read { .. },
                    ..
                }))
            )
        {
            return false;
        }
        let Some(InFlight::Edit { read_passed, .. }) = &mut self.in_flight else {
            unreachable!("only a retrying edit can let a read pass");
        };
        *read_passed = true;
        true
    }

    fn run_collection(&mut self, work: CollectionWork<C>) -> Option<Stepped<C>> {
        let CollectionWork { capability, op } = work;
        match op {
            CollectionOp::Open { app_id, name } => {
                if app_id != self.app.app_id || name != self.app.name {
                    return Some(collection_answer(
                        capability,
                        CollectionReply::Opened(Err(OriginRefusal::Descriptor)),
                    ));
                }
                if self.opened {
                    return Some(collection_answer(
                        capability,
                        CollectionReply::Opened(self.check_open().map(|()| self.head)),
                    ));
                }
                self.start(InFlight::Open(capability), Work::Certify)
            }
            CollectionOp::Edit(edit) => {
                let op = edit.op;
                match self.check_open().and_then(|()| self.intent(edit)) {
                    Ok(intent) => self.start(
                        InFlight::Edit {
                            capability,
                            op,
                            read_passed: false,
                        },
                        Work::Write {
                            intent,
                            edits: vec![],
                        },
                    ),
                    Err(why) => Some(self.answer_edit(capability, EditReply::Refused { op, why })),
                }
            }
            CollectionOp::Read { from, limit } => Some(collection_answer(
                capability,
                CollectionReply::Read(self.read(&from, limit)),
            )),
            // A synced group's rows are its server's; no source replaces them.
            CollectionOp::Replace { .. } => Some(collection_answer(
                capability,
                CollectionReply::Replaced(Err(ReplaceRefusal::NotServed)),
            )),
            CollectionOp::CommitPage(_) => Some(collection_answer(
                capability,
                CollectionReply::Paged(Box::new(Err(exact_collection_door::PageRefused::Replace(
                    ReplaceRefusal::NotServed,
                )))),
            )),
        }
    }

    fn start(&mut self, call: InFlight<C>, work: Work) -> Option<Stepped<C>> {
        let capability = match call {
            InFlight::Open(_) => Token::Open,
            InFlight::Edit { .. } => Token::Edit,
            InFlight::Install => Token::Install,
            InFlight::Dismiss => Token::Dismiss,
        };
        self.in_flight = Some(call);
        self.writer.post(Posted { capability, work });
        let answer = self.writer.step();
        self.finish(answer)
    }

    fn finish(&mut self, answer: Option<Answer<Token>>) -> Option<Stepped<C>> {
        let Some(answer) = answer else {
            return if self.retired() {
                self.retire_in_flight()
            } else {
                None
            };
        };
        let call = self
            .in_flight
            .take()
            .expect("the writer answers one call in flight");
        Some(match (call, answer.capability, answer.reply) {
            (InFlight::Open(capability), Token::Open, Reply::Certified(availability)) => {
                let result = refusals::availability(&availability).map(|()| {
                    self.opened = true;
                    self.head
                });
                collection_answer(capability, CollectionReply::Opened(result))
            }
            (InFlight::Edit { capability, op, .. }, Token::Edit, Reply::Written(written)) => {
                let reply = match written {
                    Written::Saved { .. } => {
                        self.head.seq += 1;
                        self.head.last_op = Some(op);
                        EditReply::Committed {
                            op,
                            head: self.head,
                        }
                    }
                    other => EditReply::Refused {
                        op,
                        why: refusals::write(&other),
                    },
                };
                self.answer_edit(capability, reply)
            }
            (InFlight::Install, Token::Install, Reply::Installed(installed)) => {
                Stepped::Installed(installed)
            }
            (InFlight::Dismiss, Token::Dismiss, Reply::Dismissed(dismissed)) => {
                Stepped::Dismissed(dismissed)
            }
            _ => unreachable!("the writer answered a different call"),
        })
    }

    fn answer_edit(&mut self, capability: C, reply: EditReply) -> Stepped<C> {
        self.edit_outstanding = false;
        collection_answer(
            capability,
            CollectionReply::Edited(EditDelivery::Answer(reply)),
        )
    }

    // Writer retirement answers an active call in the same step. Host retirement
    // can also leave an active call in hand, whose save was definitely refused.
    // Edits, installs and dismissals can be held with an unknown outcome.
    fn retire_in_flight(&mut self) -> Option<Stepped<C>> {
        let call = self.in_flight.take()?;
        let held = self.held().is_some();
        let why = OriginRefusal::RecoveryRequired;
        Some(match call {
            InFlight::Edit { capability, op, .. } if held => {
                self.edit_outstanding = false;
                collection_answer(
                    capability,
                    CollectionReply::Edited(EditDelivery::Reconcile { op }),
                )
            }
            InFlight::Edit { capability, op, .. } => {
                self.answer_edit(capability, EditReply::Refused { op, why })
            }
            InFlight::Install if held => Stepped::Installed(Installed::Unsettled),
            InFlight::Install => Stepped::Installed(Installed::Unavailable(self.availability())),
            InFlight::Open(capability) => {
                collection_answer(capability, CollectionReply::Opened(Err(why)))
            }
            InFlight::Dismiss if held => Stepped::Dismissed(Dismissed::Unsettled),
            InFlight::Dismiss => Stepped::Dismissed(Dismissed::Unavailable(self.availability())),
        })
    }

    fn retire_next(&mut self) -> Option<Stepped<C>> {
        let why = OriginRefusal::RecoveryRequired;
        Some(match self.queue.pop_front()? {
            Queued::Collection(CollectionWork { capability, op }) => match op {
                CollectionOp::Open { .. } => {
                    collection_answer(capability, CollectionReply::Opened(Err(why)))
                }
                CollectionOp::Edit(edit) => {
                    self.answer_edit(capability, EditReply::Refused { op: edit.op, why })
                }
                CollectionOp::Read { .. } => {
                    collection_answer(capability, CollectionReply::Read(Err(why)))
                }
                CollectionOp::Replace { .. } => {
                    let why = ReplaceRefusal::Port(why);
                    collection_answer(capability, CollectionReply::Replaced(Err(why)))
                }
                CollectionOp::CommitPage(_) => {
                    let why =
                        exact_collection_door::PageRefused::Replace(ReplaceRefusal::Port(why));
                    collection_answer(capability, CollectionReply::Paged(Box::new(Err(why))))
                }
            },
            Queued::Install(_) => Stepped::Installed(Installed::Unavailable(self.availability())),
            Queued::Dismiss(_) => Stepped::Dismissed(Dismissed::Unavailable(self.availability())),
        })
    }

    fn check_open(&self) -> Result<(), OriginRefusal> {
        if !self.opened {
            return Err(OriginRefusal::NotOpen);
        }
        if self.availability() != Availability::Ready {
            return Err(OriginRefusal::RecoveryRequired);
        }
        Ok(())
    }

    fn intent(&self, edit: Edit) -> Result<Intent, OriginRefusal> {
        if edit.collection != self.table.collection {
            return Err(OriginRefusal::NotOpen);
        }
        let size = edit.writes.len();
        let Ok([write]) = <[_; 1]>::try_from(edit.writes) else {
            return Err(OriginRefusal::EditSize(size));
        };
        let intent = match write {
            TurnWrite::Add(row) => {
                let (key, title) = self.texts(row)?;
                Intent::Add { key, title }
            }
            TurnWrite::Put(row) => {
                let (key, title) = self.texts(row)?;
                Intent::Replace { key, title }
            }
            // Version 1's replace is a set of the title alone (LLP 1203.001 §3). The binding
            // holds no other set.
            TurnWrite::Set { mut key, fields } => match <[_; 1]>::try_from(fields) {
                Ok([(number, title)]) if number == self.notes.fields[1].number => {
                    key.push(title);
                    let (shape, version) = (self.app.shape, self.app.version);
                    let (key, title) = self.texts(Row {
                        shape,
                        version,
                        fields: key,
                    })?;
                    Intent::Replace { key, title }
                }
                _ => return Err(refusals::invalid_write(Invalid::Projection)),
            },
            TurnWrite::Remove(key) => {
                let Ok([key]) = <[_; 1]>::try_from(key) else {
                    return Err(refusals::invalid_write(Invalid::Projection));
                };
                self.notes.fields[0]
                    .check(&key)
                    .map_err(refusals::invalid_write)?;
                let Value::Text(key) = key else {
                    unreachable!("the binding has a text key");
                };
                Intent::Remove {
                    key: key.into_bytes(),
                }
            }
        };
        Ok(intent)
    }

    fn read(&self, from: &Cut, limit: usize) -> Result<OriginWindow, OriginRefusal> {
        self.check_open()?;
        self.notes
            .cut_key(&[], from)
            .map_err(OriginRefusal::InvalidWindow)?;
        let mut window = OriginWindow {
            head: self.head,
            rows: Vec::new(),
        };
        if limit == 0 || matches!(from, Cut::High) {
            return Ok(window);
        }
        let start = match from {
            Cut::Low => Start::Low,
            Cut::Before(position) | Cut::After(position) => {
                let ([Value::Text(order)], [Value::Text(key)]) =
                    (position.order.as_slice(), position.key.as_slice())
                else {
                    unreachable!("the validated cut has one text in each component");
                };
                let after = order < key || (order == key && matches!(from, Cut::After(_)));
                if after {
                    Start::After(order.as_bytes())
                } else {
                    Start::At(order.as_bytes())
                }
            }
            Cut::High => unreachable!("high has no forward rows"),
        };
        window.rows = self
            .writer
            .read(start, limit)
            .ok_or(OriginRefusal::Damaged)?
            .into_iter()
            .map(|row| self.present(row))
            .collect::<Result<_, _>>()?;
        Ok(window)
    }

    fn present(&self, view: ViewRow) -> Result<Presented, OriginRefusal> {
        let damaged = || OriginRefusal::Damaged;
        let row = self
            .table
            .note_row(&view.key, &view.row)
            .ok_or_else(damaged)?;
        let position = self.notes.position(&row).map_err(|_| damaged())?;
        let identity = Identity {
            collection: self.table.collection,
            key: position.key.clone(),
        };
        let [key, title, _body] = <[_; 3]>::try_from(row.fields).map_err(|_| damaged())?;
        Ok(Presented {
            at: Located { identity, position },
            row: Row {
                shape: self.app.shape,
                version: self.app.version,
                fields: vec![key, title],
            },
        })
    }

    fn texts(&self, row: Row) -> Result<(Vec<u8>, Vec<u8>), OriginRefusal> {
        if (row.shape, row.version) != (self.app.shape, self.app.version) {
            return Err(refusals::invalid_write(Invalid::Shape));
        }
        let Ok([key, title]) = <[_; 2]>::try_from(row.fields) else {
            return Err(refusals::invalid_write(Invalid::Projection));
        };
        for (field, value) in self.notes.fields.iter().zip([&key, &title]) {
            field.check(value).map_err(refusals::invalid_write)?;
        }
        let (Value::Text(key), Value::Text(title)) = (key, title) else {
            unreachable!("the binding has a text key and title");
        };
        Ok((key.into_bytes(), title.into_bytes()))
    }
}

fn collection_answer<C>(capability: C, reply: CollectionReply) -> Stepped<C> {
    Stepped::Collection { capability, reply }
}
