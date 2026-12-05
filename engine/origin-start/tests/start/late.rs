//! An edit whose commit lands as the end stops waiting for it: the store holds the row, and
//! the writer's answer, still on its way, reaches no one. The end cannot tell it from an
//! edit that did not land, and counts it unsaved; the next start opens at the head that
//! commit made. A host's door answers posts but cannot keep the writer's own answers from
//! the start's queue, so the hold is the store's: its commit returns once the door closes
//! the writer.

use super::support::*;
use exact_collection_api::origin::OriginHead;
use exact_collection_api::{Row, Value as Field};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, OperationId, Write,
};
use exact_engine_api::Verdict;
use exact_origin_start::{Collection, Door, Launched, Progress, Started, Writer};
use exact_partition_writer::{NotPosted, Posted, Refused};
use exact_plan::collection::{Admission, CollectionPlan};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A collection that opens again once started, then puts one row in one edit.
struct OneEdit {
    launched: Launched,
    reopened: bool,
    /// The heads its opens answered after the start.
    heads: Vec<OriginHead>,
    /// The edit, built on the open's answer, until it is released.
    edit: Option<Edit>,
    released: bool,
    answered: bool,
}

impl OneEdit {
    fn work(op: CollectionOp) -> CollectionWork<()> {
        CollectionWork { capability: (), op }
    }

    fn edit(&self, head: OriginHead) -> Edit {
        let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
        let (app_id, name) = (&plan.plan().app_id, &plan.declaration().name);
        let row = Row {
            shape: exact_core_origin::shape_id(&plan).unwrap(),
            version: 1,
            fields: vec![
                Field::Text("late".into()),
                Field::Text("a late note".into()),
            ],
        };
        let epoch = self.launched.epoch;
        Edit {
            collection: collection_id(app_id, name).unwrap(),
            op: OperationId { epoch, counter: 1 },
            expected_head: head,
            writes: vec![Write::Put(row)],
        }
    }
}

impl Collection for OneEdit {
    type Capability = ();
    fn opening(&mut self) -> Option<CollectionWork<()>> {
        let (app_id, name) = (self.launched.app_id.clone(), native_name());
        Some(Self::work(CollectionOp::Open { app_id, name }))
    }
    fn take_collection_work(&mut self) -> Vec<CollectionWork<()>> {
        if !std::mem::replace(&mut self.reopened, true) {
            return self.opening().into_iter().collect();
        }
        let edit = self
            .edit
            .take()
            .map(|edit| Self::work(CollectionOp::Edit(edit)));
        self.released |= edit.is_some();
        edit.into_iter().collect()
    }
    fn deliver_collection(&mut self, _: &(), reply: CollectionReply) -> Verdict {
        match reply {
            CollectionReply::Opened(Ok(head)) => {
                self.heads.push(head);
                self.edit = Some(self.edit(head));
            }
            CollectionReply::Edited(_) => self.answered = true,
            other => panic!("the double posts an open and an edit: {other:?}"),
        }
        Verdict::Accepted
    }
    fn close_served(&mut self) {}
    fn unsaved(&self) -> usize {
        usize::from(self.released && !self.answered)
    }
    fn unconfirmed(&self) -> usize {
        0
    }
    fn rollbacks_owed(&self) -> usize {
        0
    }
    fn unstored_replies(&self) -> usize {
        0
    }
    fn unshown_refusals(&self) -> usize {
        0
    }
}

fn native_name() -> String {
    let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
    plan.declaration().name.clone()
}

/// The writer behind a door whose close first lets a held commit return.
struct Releasing {
    writer: Writer<()>,
    gate: Arc<Gate>,
}

impl Door<()> for Releasing {
    fn post(&self, work: Posted<()>) -> Result<(), Box<NotPosted<()>>> {
        self.writer.post(work)
    }
    fn pumped(&self) {
        self.writer.pumped()
    }
    fn close(&self) -> Result<usize, Refused> {
        self.gate.release();
        self.writer.close()
    }
}

/// The double started over `path`'s directory, with the store's calls in `log`, `ready`
/// called once it is, then opened again: the head that open answered.
fn reopened(
    path: &Path,
    log: &Log,
    plan: Plan,
    ready: impl FnOnce(),
) -> (Started<OneEdit>, OriginHead) {
    let signal = Arc::new(Signal::default());
    let catalog = exact_core_origin::descriptor;
    let open = |launched, _| {
        Ok(OneEdit {
            launched,
            reopened: false,
            heads: Vec::new(),
            edit: None,
            released: false,
            answered: false,
        })
    };
    let starting = exact_origin_start::start(
        exact_core_origin::CollectionLinks::FLAT,
        envelope(),
        path.to_owned(),
        factory(log, plan),
        catalog,
        BOUND,
        waker(&signal),
        open,
    );
    let starting = starting.unwrap_or_else(|why| panic!("{}", why.message()));
    let Progress::Ready(mut started) = drive(starting, &signal).0 else {
        panic!("the double's start is ready");
    };
    ready();
    started.post_released();
    let since = Instant::now();
    while started.engine.heads.is_empty() {
        assert!(since.elapsed() < BOUND, "the open is answered");
        std::thread::sleep(Duration::from_millis(1));
        started.pump();
    }
    let head = started.engine.heads[0];
    (started, head)
}

#[test]
fn an_edit_committed_as_the_end_stops_is_counted_and_the_next_start_reads_it() {
    let (_dir, path) = directory();
    let (log, gate) = (Log::default(), Arc::new(Gate::default()));
    let plan = Plan::default();
    // The first open commits the collection's creation: the hold begins after the start.
    let hold = plan.hold_commit.clone();
    let held = gate.clone();
    let arm = move || *hold.lock().unwrap() = Some(held);
    let (started, before) = reopened(&path, &log, plan, arm);
    let op = OperationId {
        epoch: started.engine.launched.epoch,
        counter: 1,
    };
    assert!(
        started.engine.released,
        "the open's answer released the edit"
    );
    let mut started = started.with_door(|writer| Releasing { writer, gate });
    // The row is in the store; the commit holds the writer until the door closes it.
    log.until("committed");
    let wait = Duration::from_millis(100);
    let ended = started.end(wait);
    let counts = (ended.unsaved, ended.refused, ended.unconfirmed);
    assert_eq!(counts, (1, 0, 0), "{ended:?}");
    assert_eq!(
        (ended.waited, &ended.store_close),
        (wait, &None),
        "{ended:?}"
    );
    assert!(!started.engine.answered, "the answer came after the end");
    drop(started);
    let (mut again, after) = reopened(&path, &Log::default(), Plan::default(), || {});
    assert_eq!((before.last_op, after.last_op), (None, Some(op)));
    assert_eq!(again.end(BOUND).store_close, None);
}
