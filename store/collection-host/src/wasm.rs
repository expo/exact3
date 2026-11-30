macro_rules! session_export {
    (store_only $function:item) => {};
    (local $function:item) => {
        $function
    };
    (shared $function:item) => {
        #[no_mangle]
        $function
    };
}

include!("../../web-host/src/session.rs");

use crate::{
    queue::{Applied, Kind, Queue, Request, Step},
    source::{
        self, Commit, Source, SourceStore, APPLY, BEGIN_PAGE, CANCEL_PAGE, COVERAGE, LOOKUP, RESUME,
    },
    view::{ViewPort, CLOSE_VIEW, MOVE_VIEW, OPEN_VIEW, RETURN_CREDIT},
};
use exact_store_api::{Batch, Range, Space};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const BARRIER: u8 = 3;

#[derive(Default)]
struct Reply {
    result: Option<Result<Option<Vec<u8>>, Refusal>>,
    preparation: Option<Refusal>,
}

impl Reply {
    fn new(result: Result<Option<Vec<u8>>, Refusal>) -> Self {
        Self {
            result: Some(result),
            preparation: None,
        }
    }

    fn source(result: source::Answer) -> Self {
        Self::collection(result.map(Some))
    }

    fn collection(result: Result<Option<Vec<u8>>, &'static str>) -> Self {
        Self::new(result.map_err(|reason| Refusal::HostFailure(reason.into())))
    }
}

struct Backend {
    raw: Carrier,
    source: Option<Source<Carrier>>,
    grant: u64,
    view: ViewPort,
    receipt: Option<Reply>,
    uncertain: bool,
    reclaim_due: bool,
    preparation: Option<Refusal>,
}

impl Backend {
    fn poll_view(&mut self) {
        if let Some(source) = &mut self.source {
            self.receipt = self
                .view
                .take(source.engine())
                .transpose()
                .map(Reply::source);
        }
    }

    fn record_step(&mut self) {
        let result = std::mem::replace(&mut self.raw.0.session.borrow_mut().served, Ok(false));
        if let Err(error) = result {
            self.preparation = Some(error);
            self.raw.0.refresh.set(true);
        }
    }

    fn finish(&mut self, mut reply: Reply) -> Reply {
        if matches!(reply.result, Some(Ok(_))) {
            reply.preparation = self.preparation.take();
        }
        reply
    }
}

#[derive(Clone)]
struct Carrier(Rc<Shared>);

struct Shared {
    session: RefCell<Session>,
    refresh: Cell<bool>,
    commit: Cell<Commit>,
}

impl SourceStore for Carrier {
    fn take_commit(&self) -> Commit {
        self.0.commit.take()
    }
}

impl Store for Carrier {
    fn opened_durable(&self) -> bool {
        self.0
            .session
            .borrow()
            .store()
            .is_ok_and(Store::opened_durable)
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.0.session.borrow().store()?.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.0.session.borrow().store()?.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.0.session.borrow().store()?.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let priced = source::batch_price(batch, &self.0.commit)?;
        let mut session = self.0.session.borrow_mut();
        let store = session.store.as_mut().ok_or_else(closed)?;
        let outcome = store.commit(batch, durability);
        let pace = store.written();
        let size = session.pool.held();
        match outcome {
            Ok(()) => {
                self.0.commit.set(Commit::Accepted(priced.packet));
                session.debt.charge(pace, size, priced.packet);
                session.serve(true, |_| Ok(()));
            }
            Err(Refusal::Busy) => {
                let share = share(batch, &session.options);
                session.debt.refuse(pace, size, share);
            }
            Err(_) => {}
        }
        if outcome.is_err() {
            self.0.refresh.set(true);
        }
        outcome
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        Ok(false)
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.0.session.borrow().store()?.space()
    }
}

impl crate::queue::Store for Backend {
    type Reply = Reply;

    fn read(&mut self, request: &[u8]) -> Reply {
        let response = match (&mut self.source, request.split_first()) {
            (Some(source), Some((&op, bytes))) => match op {
                COVERAGE => source.coverage(bytes).map(Some),
                BEGIN_PAGE => source.begin_page(self.grant, bytes).map(Some),
                CANCEL_PAGE => source.cancel_page(self.grant, bytes).map(|()| None),
                OPEN_VIEW | MOVE_VIEW | CLOSE_VIEW | RETURN_CREDIT => {
                    self.view.read(source.engine(), self.grant, op, bytes)
                }
                _ => source.read(op, bytes).map(Some),
            },
            _ => Err("open the collection store first"),
        };
        if response.is_ok() && matches!(request[0], BEGIN_PAGE | CANCEL_PAGE) {
            self.poll_view();
        }
        self.finish(Reply::collection(response))
    }

    fn barrier(&mut self, _: &[u8]) -> Result<Reply, Reply> {
        let result = self.raw.commit(&Batch::default(), Durability::Strict);
        self.raw.take_commit();
        let busy = result == Err(Refusal::Busy);
        self.record_step();
        let reply = self.finish(Reply::new(result.map(|()| None)));
        if busy {
            Err(reply)
        } else {
            Ok(reply)
        }
    }

    fn apply(&mut self, request: &[u8], light_only: bool) -> Applied<Reply> {
        let Some(source) = &mut self.source else {
            return Applied::Answer {
                reply: Reply::new(Err(closed())),
                packet: None,
            };
        };
        match source.apply(self.grant, &request[1..], light_only, &mut self.uncertain) {
            Applied::Deferred => Applied::Deferred,
            Applied::Busy(reply) => Applied::Busy(Reply::source(reply)),
            Applied::Answer { reply, packet } => {
                if packet.is_some() {
                    self.reclaim_due = true;
                    self.record_step();
                    self.poll_view();
                }
                Applied::Answer {
                    reply: self.finish(Reply::source(reply)),
                    packet,
                }
            }
        }
    }

    fn debt(&self, bytes: usize) -> u32 {
        self.raw.0.session.borrow().debt.state(bytes)
    }

    fn maintain(&mut self) -> Option<bool> {
        let (status, more) = {
            let mut raw = self.raw.0.session.borrow_mut();
            (maintain(&mut raw), raw.fields[0] != 0)
        };
        if status == 0 {
            self.preparation = None;
            self.record_step();
        }
        (status == 0 && self.preparation.is_none()).then_some(more)
    }

    fn reclaim(&mut self) -> Option<bool> {
        let source = self.source.as_mut().filter(|_| self.reclaim_due)?;
        let (more, committed) = source.reclaim();
        if committed {
            self.preparation = None;
            self.record_step();
        }
        if more == Err(exact_collection_api::Refusal::HostFailure) {
            self.uncertain = true;
        }
        self.reclaim_due = more != Ok(false);
        match more {
            Ok(more) if committed || more => Some(self.preparation.is_none()),
            Err(_) => Some(false),
            _ => None,
        }
    }
}

pub struct Combined {
    backend: Backend,
    queue: Queue<Reply>,
    reply: Reply,
    ticket: u32,
}

#[no_mangle]
pub extern "C" fn collection_new() -> Box<Combined> {
    Box::new(Combined {
        backend: Backend {
            raw: Carrier(Rc::new(Shared {
                session: RefCell::new(*session_new()),
                refresh: Cell::new(false),
                commit: Cell::new(Commit::None),
            })),
            source: None,
            grant: 0,
            view: ViewPort::default(),
            receipt: None,
            uncertain: false,
            reclaim_due: false,
            preparation: None,
        },
        queue: Queue::default(),
        reply: Reply::default(),
        ticket: 0,
    })
}

#[no_mangle]
pub extern "C" fn collection_drop(_: Box<Combined>) {}

#[no_mangle]
pub extern "C" fn collection_raw(session: &mut Combined) -> *mut Session {
    // The worker uses this address only between calls into the combined queue.
    session.backend.raw.0.session.as_ptr()
}

#[no_mangle]
pub extern "C" fn collection_open(session: &mut Combined, epoch: u64) -> u32 {
    let backend = &mut session.backend;
    let status = open(&mut backend.raw.0.session.borrow_mut(), epoch);
    if status != 0 {
        return status;
    }
    match Source::open(backend.raw.clone()) {
        Ok(source) => {
            backend.source = Some(source);
            backend.reclaim_due = true;
            0
        }
        Err(reason) => {
            let mut raw = backend.raw.0.session.borrow_mut();
            raw.status(Err(Refusal::HostFailure(reason.into())))
        }
    }
}

#[no_mangle]
pub extern "C" fn collection_push(session: &mut Combined, ticket: u32) -> u32 {
    let mut raw = session.backend.raw.0.session.borrow_mut();
    let kind = match raw.input.first().copied() {
        Some(
            RESUME | LOOKUP | COVERAGE | BEGIN_PAGE | CANCEL_PAGE | OPEN_VIEW | MOVE_VIEW
            | CLOSE_VIEW | RETURN_CREDIT,
        ) => Kind::Read,
        Some(APPLY) => Kind::Apply,
        Some(BARRIER) if raw.input[1..] == [0; 4] => Kind::Barrier,
        _ => return raw.status(Err(invalid())),
    };
    session.queue.push(Request {
        ticket,
        kind,
        bytes: std::mem::take(&mut raw.input),
    });
    0
}

#[no_mangle]
pub extern "C" fn collection_control(session: &mut Combined, op: u32, grant: u64) {
    match op {
        0 => session.queue.settle(),
        1 => session.queue.close(),
        2 => {
            session.queue.end_source();
            session.backend.view = ViewPort::default();
            session.backend.receipt = None;
            if let Some(source) = &mut session.backend.source {
                source.end_grant(session.backend.grant);
            }
        }
        _ => session.backend.grant = grant,
    }
}

#[no_mangle]
pub extern "C" fn collection_step(session: &mut Combined) -> u32 {
    if session.backend.raw.0.refresh.replace(false) {
        return 3;
    }
    let step = session.queue.step(&mut session.backend);
    if session.backend.uncertain {
        return 6;
    }
    match step {
        Step::Idle => 0,
        Step::Progress => {
            if let Some((ticket, reply)) = session.queue.held_mut() {
                if reply.result.is_some() {
                    session.ticket = *ticket;
                    session.reply = std::mem::take(reply);
                    return 4;
                }
            }
            1
        }
        Step::MaintenanceRefused => {
            session.backend.raw.0.refresh.set(false);
            5
        }
        Step::Reply(ticket, reply) => {
            session.reply = reply;
            session.ticket = ticket;
            2
        }
    }
}

#[no_mangle]
pub extern "C" fn collection_ticket(session: &Combined) -> u32 {
    session.ticket
}

#[no_mangle]
pub extern "C" fn collection_receipt(session: &mut Combined) -> bool {
    let Some(reply) = session.backend.receipt.take() else {
        return false;
    };
    session.reply = reply;
    true
}

#[no_mangle]
pub extern "C" fn collection_result(session: &mut Combined) -> u32 {
    let mut raw = session.backend.raw.0.session.borrow_mut();
    match &session.reply.result {
        Some(Ok(value)) => {
            let [ptr, len] = value
                .as_ref()
                .map_or([0, 0], |bytes| [bytes.as_ptr() as u64, bytes.len() as u64]);
            raw.report(Ok([ptr, len, 0]))
        }
        Some(Err(error)) => raw.status(Err(error.clone())),
        None => raw.status(Err(invalid())),
    }
}

#[no_mangle]
pub extern "C" fn collection_preparation(session: &mut Combined) -> u32 {
    let result = session.reply.preparation.take().map_or(Ok(()), Err);
    let mut raw = session.backend.raw.0.session.borrow_mut();
    raw.status(result)
}
