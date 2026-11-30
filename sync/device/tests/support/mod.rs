pub mod generated;

use std::{cell::Cell, collections::BTreeSet, path::Path, rc::Rc};

use exact_collection::Engine;
use exact_collection_api::{
    ApplyReply, Batch, Collection, Delta, Demand, Descriptor, Durability, Field, Holding,
    Projection, Receipt, RecordEdit, Refusal, Resume, Row, Scalar, Source, Value,
};
use exact_store_api::{Bound, Range, Store, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use exact_sync_api::{Batch as SyncBatch, Commit, Fork, Head, Limits, Owner, Port, Rows, Stored};
use exact_sync_client::ReferenceClient;
use exact_sync_device::{Binding, CollectionPort, DevicePort, Table};
use exact_sync_reference::Server;
use exact_sync_search::store::{ModelPort, StoreFailure};

pub const INCARNATION: u64 = 1;
pub const INSTALLATION: [u8; 16] = [2; 16];
pub const LIMITS: Limits = Limits {
    run: 64,
    kept: 192,
    rows: 256,
    gone: 256,
    pending: 64,
};

pub const BINDING: Binding = Binding {
    source: 3,
    notes: Table {
        collection: 1,
        shape: 1,
        version: 1,
    },
    drafts: Table {
        collection: 2,
        shape: 2,
        version: 1,
    },
};

const fn field(number: u32, scalar: Scalar) -> Field {
    Field {
        number,
        scalar,
        nullable: false,
        apart: None,
    }
}

pub static SCHEMA: Descriptor<'static> = Descriptor {
    sources: &[Source {
        id: BINDING.source,
        collections: &[BINDING.notes.collection],
    }],
    collections: &[
        Collection {
            id: BINDING.notes.collection,
            holding: Holding::Resident,
            shape: BINDING.notes.shape,
            version: BINDING.notes.version,
            fields: &[
                field(1, Scalar::Text),
                field(2, Scalar::Text),
                field(3, Scalar::Text),
            ],
            primary: &[1],
            order: &[Projection {
                field: 1,
                descending: false,
            }],
            prefix_len: 0,
        },
        Collection {
            id: BINDING.drafts.collection,
            holding: Holding::Resident,
            shape: BINDING.drafts.shape,
            version: BINDING.drafts.version,
            fields: &[field(1, Scalar::Bytes), field(2, Scalar::Bytes)],
            primary: &[1],
            order: &[],
            prefix_len: 0,
        },
    ],
};

pub fn head() -> Head {
    Head {
        incarnation: INCARNATION,
        installation: INSTALLATION,
        last_saved: 1,
        frontier: 0,
        strict_frontier: 0,
        frontier_chain: [0; 32],
    }
}

pub fn server() -> Server {
    let mut server = Server::start(INCARNATION, exact_sync_reference::Limits::V1, 0);
    server.register(INSTALLATION);
    server
}

pub fn open_memory(dirs: &Directories, epoch: u64) -> Result<Memory, Refusal> {
    dirs.open(Path::new("notes"), epoch)
        .map_err(exact_collection_api::store_refusal)
}

pub fn memory(dirs: &Directories, epoch: u64) -> Memory {
    open_memory(dirs, epoch).unwrap()
}

pub fn memory_device(dirs: &Rc<Directories>, epoch: u64) -> Device<Memory> {
    DevicePort::new(memory_collection(dirs, epoch), BINDING, LIMITS)
}

pub fn memory_collection(dirs: &Rc<Directories>, epoch: u64) -> CollectionOn<Memory> {
    let dirs = Rc::clone(dirs);
    CollectionOn::new(memory(&dirs, epoch)).with_opener(move || open_memory(&dirs, epoch))
}

pub type Device<S> = DevicePort<CollectionOn<S>>;

pub fn device<S: Store>(store: S) -> Device<S> {
    DevicePort::new(CollectionOn::new(store), BINDING, LIMITS)
}

pub fn open<P: Port>(port: P) -> Owner<ReferenceClient, P>
where
    P::Error: std::fmt::Debug,
{
    Owner::open(port, INCARNATION, INSTALLATION, LIMITS)
        .map_err(|(_, error)| error)
        .unwrap()
}

pub struct Model {
    pub port: ModelPort,
    pub refuse: Rc<Cell<bool>>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            port: ModelPort::new(LIMITS, usize::MAX),
            refuse: Rc::default(),
        }
    }
}

impl Fork for Model {
    fn fork(&self) -> Self {
        Self {
            port: self.port.fork(),
            refuse: Rc::new(Cell::new(self.refuse.get())),
        }
    }
}

impl Port for Model {
    type Error = StoreFailure;

    fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
        self.port.load().map(|(form, _)| (form, false))
    }

    fn commit(&mut self, batch: &SyncBatch) -> Commit<Self::Error> {
        if self.refuse.take() {
            Commit::Refused
        } else {
            self.port.commit(batch)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Resume,
    Record,
    Records(u8, usize),
    Open,
    Close,
    Apply,
}

#[derive(Default)]
pub struct Trace {
    pub calls: std::cell::RefCell<Vec<Call>>,
    pub refusal: Cell<bool>,
    pub head_writes: Cell<usize>,
    pub strict: Cell<bool>,
}

pub struct CollectionOn<S> {
    pub engine: Engine<'static, S>,
    pub trace: Option<Rc<Trace>>,
    opener: Option<Box<dyn FnMut() -> Result<S, Refusal>>>,
}

impl<S: Store> CollectionOn<S> {
    pub fn new(store: S) -> Self {
        Self {
            engine: Engine::new_with_local_collections(&SCHEMA, store).unwrap(),
            trace: None,
            opener: None,
        }
    }

    pub fn with_opener(mut self, opener: impl FnMut() -> Result<S, Refusal> + 'static) -> Self {
        self.opener = Some(Box::new(opener));
        self
    }

    fn log(&self, call: Call) {
        if let Some(trace) = &self.trace {
            trace.calls.borrow_mut().push(call);
        }
    }

    pub fn drafts(&self, known: &BTreeSet<Vec<u8>>) -> Rows {
        known
            .iter()
            .filter_map(|key| {
                let Row { fields, .. } = self
                    .engine
                    .lookup(BINDING.drafts.collection, &[Value::Bytes(key.clone())])
                    .unwrap()?;
                let [Value::Bytes(found), Value::Bytes(value)] = fields.as_slice() else {
                    panic!("invalid draft fields {fields:?}");
                };
                assert_eq!(found, key);
                Some((found.clone(), value.clone()))
            })
            .collect()
    }
}

impl<S: Store> CollectionPort for CollectionOn<S> {
    fn resume(&mut self) -> Result<Resume, Refusal> {
        self.log(Call::Resume);
        // Memory reads do not check the epoch. Reopen at this opener's epoch
        // before any reads. Keep a live engine's handle-wide durability bit.
        let store = self.opener.as_mut().map(|open| open()).transpose()?;
        let resumed = self.engine.source_read_grant(BINDING.source, 0).resume();
        if let (Some(store), Err(Refusal::LostAuthority)) = (store, &resumed) {
            self.engine = Engine::new_with_local_collections(&SCHEMA, store).unwrap();
            return self.engine.source_read_grant(BINDING.source, 0).resume();
        }
        resumed
    }

    fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.log(Call::Record);
        self.engine
            .source_read_grant(BINDING.source, 0)
            .record(name)
    }

    fn records(
        &self,
        prefix: &[u8],
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.log(Call::Records(prefix[0], limit));
        self.engine
            .source_read_grant(BINDING.source, 0)
            .records(prefix, None, limit, visit)
    }

    fn open_window(&mut self, demand: Demand) -> Result<Receipt, Refusal> {
        self.log(Call::Open);
        self.engine.open_for(0, demand)
    }

    fn close_window(&mut self, lease: u64) -> Result<(), Refusal> {
        self.log(Call::Close);
        self.engine.close(lease)
    }

    fn apply_with_local(
        &mut self,
        batch: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply {
        self.log(Call::Apply);
        let result = self
            .engine
            .source_grant_for(BINDING.source, 0)
            .apply_with_local(batch, records, local);
        if let Some(trace) = &self.trace {
            trace.refusal.set(matches!(
                result,
                ApplyReply::Refused(Refusal::OversizeBatch(_) | Refusal::WrongKey)
            ));
            trace.head_writes.set(
                records
                    .iter()
                    .filter(|edit| matches!(edit, RecordEdit::Put { name, .. } if *name == [0]))
                    .count(),
            );
            trace.strict.set(batch.durability == Durability::Strict);
        }
        result
    }
}

pub fn snapshot(store: &impl Store) -> Rows {
    let mut records = Rows::new();
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, value| {
                records.insert(key.to_vec(), value.to_vec());
                true
            },
        )
        .unwrap();
    records
}
