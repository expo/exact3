use crate::{
    debt::{share, Debt},
    files::{pool_files, visit, WorkerFiles},
    packet::{invalid, Packet},
    pool::{Pool, FILES, PIECE},
};
use exact_store_api::{Durability, Refusal, Store, StoreDirectory, Value};
use exact_store_web::{Options, WebDirectory, WebStore};
use std::num::NonZeroU64;

type Files = Pool<WorkerFiles>;
type Directory = WebDirectory<Files>;
type Handle = WebStore<Files>;
const MAX_INPUT: usize = 64 * 1024 * 1024;

pub struct Session {
    pool: Files,
    dir: Directory,
    store: Option<Handle>,
    /// How serving the store's file requests went in the last call the store accepted, and
    /// whether the pool owes more of them.
    served: Result<bool, Refusal>,
    debt: Debt,
    options: Options,
    input: Vec<u8>,
    answers: Vec<Option<Value>>,
    fields: [u64; 3],
    reason: String,
}

impl Session {
    fn status(&mut self, result: Result<(), Refusal>) -> u32 {
        self.fields = [0; 3];
        result.err().map_or(0, |error| self.refuse(error))
    }

    fn refuse(&mut self, refusal: Refusal) -> u32 {
        match refusal {
            Refusal::KeyOutOfBounds { bytes } => {
                self.fields[0] = bytes as u64;
                1
            }
            Refusal::ReservedKey => 2,
            Refusal::BatchOutOfBounds => 3,
            Refusal::Superseded {
                requested,
                recorded,
            } => {
                self.fields[..2].copy_from_slice(&[requested, recorded]);
                4
            }
            Refusal::Busy => 5,
            Refusal::Full => 6,
            Refusal::HostFailure(reason) => self.explain(reason, 7),
            Refusal::NotAByteStore => 8,
            Refusal::UnsupportedFormat { version } => {
                self.fields[0] = version.into();
                9
            }
            Refusal::DifferentStoreKind { found } => {
                self.fields[0] = match found {
                    exact_store_api::StoreKind::NumberedFiles => 1,
                    exact_store_api::StoreKind::NativeFileDirectory => 2,
                    exact_store_api::StoreKind::Sqlite => 2,
                };
                9
            }
            Refusal::CannotRecover(reason) => self.explain(reason, 10),
        }
    }

    fn explain(&mut self, reason: String, tag: u32) -> u32 {
        self.reason = reason;
        self.fields[..2].copy_from_slice(&[self.reason.as_ptr() as u64, self.reason.len() as u64]);
        tag
    }

    fn report(&mut self, result: Result<[u64; 3], Refusal>) -> u32 {
        match result {
            Ok(fields) => {
                self.fields = fields;
                0
            }
            Err(error) => self.status(Err(error)),
        }
    }

    fn store(&self) -> Result<&Handle, Refusal> {
        self.store.as_ref().ok_or_else(closed)
    }

    /// One step of the store's file requests after a call it accepted. A commit made the
    /// writer check. A maintenance call may not have, so the step is preceded by `claim`.
    fn serve(&mut self, accepted: bool, claim: fn(&mut Handle) -> Result<(), Refusal>) {
        if let Some(store) = &mut self.store {
            self.served = self.pool.serve(accepted, store, 1, claim);
        }
    }
}

fn closed() -> Refusal {
    Refusal::HostFailure("open the byte store first".into())
}

fn emit(key: &[u8], value: Option<&[u8]>) -> bool {
    let (ptr, len) = value.map_or((std::ptr::null(), 0), |value| (value.as_ptr(), value.len()));
    // The import consumes these borrowed views synchronously and never reenters Wasm.
    unsafe { visit(key.as_ptr(), key.len(), ptr, len) != 0 }
}

// Preserve one ABI declaration per function across both session modules.
macro_rules! session_exports {
    ($($selection:ident $function:item)*) => {
        $(session_export!($selection $function);)*
    };
}

session_exports! {
local pub extern "C" fn session_new() -> Box<Session> {
    let pool = Pool::new(WorkerFiles, PIECE);
    Box::new(Session {
        dir: Directory::new(pool.clone()),
        pool,
        store: None,
        served: Ok(false),
        debt: Debt::default(),
        options: Options::default(),
        input: Vec::new(),
        answers: Vec::new(),
        fields: [0; 3],
        reason: String::new(),
    })
}

store_only pub extern "C" fn session_drop(_: Box<Session>) {}

shared pub extern "C" fn input(session: &mut Session, length: usize) -> *mut u8 {
    session.answers.clear();
    session.input.clear();
    if length > MAX_INPUT || session.input.try_reserve_exact(length).is_err() {
        return std::ptr::null_mut();
    }
    session.input.resize(length, 0);
    session.input.as_mut_ptr()
}

shared pub extern "C" fn details(session: &Session) -> *const u64 {
    session.fields.as_ptr()
}

shared pub extern "C" fn options(
    session: &mut Session,
    slice_bytes: usize,
    freeze_bytes: u64,
    level_ratio: u64,
    backpressure_bytes: u64,
) -> u32 {
    let result = (|| {
        if session.store.is_some() {
            return Err(Refusal::Busy);
        }
        let level_ratio = NonZeroU64::new(level_ratio).ok_or_else(invalid)?;
        let options = Options {
            slice_bytes,
            freeze_bytes,
            level_ratio,
            backpressure_bytes,
            ..Options::default()
        };
        session.dir = Directory::with_options(session.pool.clone(), options)?;
        session.options = options;
        Ok(())
    })();
    session.status(result)
}

// The pool files a worker makes at a first open.
shared pub extern "C" fn pool() -> usize {
    FILES
}

// Reports how serving the file requests went in the last accepted call.
shared pub extern "C" fn served(session: &mut Session) -> u32 {
    let result = std::mem::replace(&mut session.served, Ok(false));
    session.status(result.map(drop))
}

local pub extern "C" fn open(session: &mut Session, epoch: u64) -> u32 {
    if session.store.is_some() {
        return session.status(Err(Refusal::Busy));
    }
    // The open takes no step of the store's file requests: the next accepted call takes
    // the first, and a store left alone is settled by the worker's own.
    match session.pool.open(&session.dir, pool_files(), epoch, 0) {
        Ok((store, served, new)) => {
            session.debt = Debt::default();
            session.debt.open(store.written(), session.pool.held());
            session.store = Some(store);
            session.served = served;
            // The first result field says whether the open found no store and began one.
            session.report(Ok([new.into(), 0, 0]))
        }
        Err(failure) => {
            let tag = session.status(Err(failure.refusal));
            session.fields[2] = failure.during_repair.into();
            tag
        }
    }
}

store_only pub extern "C" fn get(session: &mut Session) -> u32 {
    let result = session
        .store()
        .and_then(|store| store.get(&session.input))
        .map(|value| {
            emit(&[], value.as_deref());
        });
    session.status(result)
}

store_only pub extern "C" fn get_many(session: &mut Session) -> u32 {
    let result = (|| {
        let keys = Packet::new(&session.input).keys()?;
        let answers = session.store()?.get_many(&keys)?;
        session.input.clear();
        session
            .input
            .try_reserve_exact(answers.len() * 8)
            .map_err(|_| Refusal::Full)?;
        for value in &answers {
            let (ptr, len) = match value.as_deref() {
                None => (0, u32::MAX),
                Some([]) => (0, 0),
                Some(bytes) => (bytes.as_ptr() as u32, bytes.len() as u32),
            };
            session.input.extend(ptr.to_le_bytes());
            session.input.extend(len.to_le_bytes());
        }
        session.answers = answers;
        Ok([
            session.input.as_ptr() as u64,
            session.answers.len() as u64,
            0,
        ])
    })();
    session.report(result)
}

store_only pub extern "C" fn range(session: &mut Session, reverse: u32) -> u32 {
    let result = (|| {
        let range = Packet::new(&session.input).range(reverse != 0)?;
        let store = session.store.as_ref().ok_or_else(closed)?;
        let owed = store.written().owes;
        let result = store.range(range, &mut |key, value| emit(key, Some(value)));
        // A range that left a merge owed starts it, answered or refused midway: the next
        // would find it owed already. No maintenance runs inside the read.
        session.debt.read(owed, store.written());
        result
    })();
    session.status(result)
}

store_only pub extern "C" fn commit(session: &mut Session, strict: u32) -> u32 {
    let result = (|| {
        let batch = Packet::new(&session.input).batch()?;
        let store = session.store.as_mut().ok_or_else(closed)?;
        let durability = [Durability::Relaxed, Durability::Strict][usize::from(strict != 0)];
        let result = store.commit(&batch, durability);
        match result {
            Ok(()) => {
                let (pace, size) = (store.written(), session.pool.held());
                session.debt.charge(pace, size, session.input.len());
            }
            Err(Refusal::Busy) => session.debt.refuse(
                store.written(),
                session.pool.held(),
                share(&batch, &session.options),
            ),
            Err(_) => {}
        }
        result
    })();
    session.serve(result.is_ok(), |_| Ok(()));
    session.status(result)
}

local pub extern "C" fn maintain(session: &mut Session) -> u32 {
    let result = session
        .store
        .as_mut()
        .ok_or_else(closed)
        .and_then(Store::maintain);
    session.serve(result.is_ok(), Handle::claim);
    // The caller comes again while the pool owes a step this reply had no room for.
    let owed = matches!(session.served, Ok(true));
    let more = result.map(|more| more || owed);
    if let Some(store) = &session.store {
        let step = session.served.as_ref().err();
        session
            .debt
            .pay(store.written(), more.as_ref().ok().copied(), step);
    }
    session.report(more.map(|more| [more.into(), 0, 0]))
}

// What the session owes for its commits, asked for a commit of `bytes` request bytes,
// or with none for one that is not light. At 1 that commit waits: the worker makes
// maintenance calls of its own before it posts the reply of a commit it applied, and
// before it serves a commit posted behind that reply or one the store refused as busy.
// At 2 work is in flight that a threshold owes: the worker makes one call when no
// request waits, and any request goes ahead of the next.
shared pub extern "C" fn debt(session: &Session, bytes: usize) -> u32 {
    match session.store {
        Some(_) => session.debt.state(bytes),
        None => 0,
    }
}

// The charge for a byte in a store whose files hold `size` bytes, for the checks of a
// development build. A release has no such export.
store_only
#[cfg(debug_assertions)]
pub extern "C" fn rate(size: u64) -> u64 {
    crate::debt::rate(size)
}

store_only pub extern "C" fn space(session: &mut Session) -> u32 {
    let result = session.store().and_then(Store::space).map(|space| {
        [
            space.disk,
            space.reclaimable,
            space.allowance.unwrap_or(u64::MAX),
        ]
    });
    session.report(result)
}

store_only pub extern "C" fn backpressure_count(session: &mut Session) -> u32 {
    let result = session
        .store()
        .map(|store| [store.backpressure_count(), 0, 0]);
    session.report(result)
}

shared pub extern "C" fn close(session: &mut Session) -> u32 {
    let result = session
        .store
        .take()
        .ok_or_else(closed)
        .and_then(|store| session.dir.close(store));
    session.status(result)
}

shared pub extern "C" fn destroy(session: &mut Session) -> u32 {
    let result = if session.store.is_some() {
        Err(Refusal::Busy)
    } else {
        session
            .pool
            .destroy(&session.dir, pool_files())
            .map(|served| session.served = served)
    };
    session.status(result)
}
}
