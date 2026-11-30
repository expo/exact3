use std::{cell::Cell, collections::BTreeSet, path::PathBuf, rc::Rc};

use exact_collection_api::{
    store_refusal, ApplyReply, Batch, Delta, Demand, Receipt, RecordEdit, Refusal, Resume,
};
use exact_store_api::{
    Batch as ByteBatch, Durability, Range, Refusal as StoreRefusal, Space, Store, StoreDirectory,
    Value,
};
use exact_store_file_host::{Handle as NativeHandle, NativeDirectory};
use exact_sync_api::{Rows, Stored};
use exact_sync_device::CollectionPort;
use exact_sync_search::store::Fate;

use crate::support::CollectionOn;

#[derive(Default)]
pub(super) struct NativeCalls {
    pub(super) opens: Cell<usize>,
    pub(super) commits: Cell<usize>,
    pub(super) durable: Cell<bool>,
    // A store may conservatively withhold its durable receipt.
    pub(super) withhold_receipt: Cell<bool>,
    pub(super) fate: Cell<Fate>,
    pub(super) before_open: Cell<Option<Box<dyn FnOnce()>>>,
    pub(super) draft_keys: BTreeSet<Vec<u8>>,
    pub(super) drafts: Cell<Rows>,
    pub(super) loaded: Cell<Stored>,
}

struct NativeBytes {
    handle: NativeHandle,
    calls: Rc<NativeCalls>,
}

impl Store for NativeBytes {
    fn opened_durable(&self) -> bool {
        self.handle.opened_durable() && !self.calls.withhold_receipt.get()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, StoreRefusal> {
        self.handle.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, StoreRefusal> {
        self.handle.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        self.handle.range(range, visit)
    }

    fn commit(&mut self, batch: &ByteBatch, mode: Durability) -> Result<(), StoreRefusal> {
        self.calls.commits.set(self.calls.commits.get() + 1);
        match self.calls.fate.take() {
            Fate::Returned => self.handle.commit(batch, mode),
            Fate::AppliedLost => {
                self.handle.commit(batch, mode)?;
                Err(StoreRefusal::HostFailure("reply lost after commit".into()))
            }
            Fate::NotAppliedLost => {
                Err(StoreRefusal::HostFailure("reply lost before commit".into()))
            }
            Fate::Failed | Fate::Busy => panic!("this carrier only schedules lost replies"),
        }
    }

    fn maintain(&mut self) -> Result<bool, StoreRefusal> {
        self.handle.maintain()
    }

    fn space(&self) -> Result<Space, StoreRefusal> {
        self.handle.space()
    }
}

pub(super) struct NativeCarrier {
    directory: Rc<NativeDirectory>,
    path: PathBuf,
    epoch: u64,
    calls: Rc<NativeCalls>,
    collection: Option<CollectionOn<NativeBytes>>,
}

impl NativeCarrier {
    pub(super) fn new(
        directory: Rc<NativeDirectory>,
        path: PathBuf,
        epoch: u64,
        calls: Rc<NativeCalls>,
    ) -> Self {
        Self {
            directory,
            path,
            epoch,
            calls,
            collection: None,
        }
    }

    fn collection(&self) -> &CollectionOn<NativeBytes> {
        self.collection.as_ref().expect("resume before reads")
    }

    fn collection_mut(&mut self) -> &mut CollectionOn<NativeBytes> {
        self.collection.as_mut().expect("resume before writes")
    }
}

impl CollectionPort for NativeCarrier {
    fn resume(&mut self) -> Result<Resume, Refusal> {
        // Dropping the old grant releases the directory lease without a clean close.
        drop(self.collection.take());
        if let Some(before_open) = self.calls.before_open.take() {
            before_open();
        }
        self.calls.opens.set(self.calls.opens.get() + 1);
        let handle = self
            .directory
            .open(&self.path, self.epoch)
            .map_err(store_refusal)?;
        let store = NativeBytes {
            handle,
            calls: Rc::clone(&self.calls),
        };
        let mut collection = CollectionOn::new(store);
        let resume = collection.resume()?;
        self.calls.durable.set(resume.durable);
        self.calls
            .drafts
            .set(collection.drafts(&self.calls.draft_keys));
        self.collection = Some(collection);
        Ok(resume)
    }

    fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.collection().record(name)
    }

    fn records(
        &self,
        prefix: &[u8],
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.collection().records(prefix, limit, visit)
    }

    fn open_window(&mut self, demand: Demand) -> Result<Receipt, Refusal> {
        self.collection_mut().open_window(demand)
    }

    fn close_window(&mut self, lease: u64) -> Result<(), Refusal> {
        self.collection_mut().close_window(lease)
    }

    fn apply_with_local(
        &mut self,
        batch: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply {
        self.collection_mut()
            .apply_with_local(batch, records, local)
    }
}

#[test]
fn native_carrier_reopens_at_its_epoch_until_superseded() {
    use exact_sync_api::{Batch, Commit, Port};
    use exact_sync_device::{DevicePort, Error};

    use crate::support::{head, BINDING, LIMITS};

    const PARTITION: u128 = 7;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store");
    let native = Rc::new(NativeDirectory::new(PARTITION, Default::default()));
    drop(native.create(&path, PARTITION, 1).unwrap());

    let first_calls = Rc::new(NativeCalls::default());
    let first = || NativeCarrier::new(Rc::clone(&native), path.clone(), 1, Rc::clone(&first_calls));
    let mut port = DevicePort::new(first(), BINDING, LIMITS);
    assert!(port.load().unwrap().0.head.is_none());
    assert_eq!(
        port.commit(&Batch {
            strict: true,
            head: Some(head()),
            ..Batch::default()
        }),
        Commit::Applied
    );
    assert!(matches!(native.open(&path, 1), Err(StoreRefusal::Busy)));
    let (stored, durable) = port.load().unwrap();
    assert_eq!(first_calls.opens.get(), 2);
    assert!(durable);
    assert_eq!(stored.head, Some(head()));

    // A second opener takes the lease after the original port drops its handle.
    first_calls.before_open.set(Some(Box::new(move || {
        let mut next = DevicePort::new(
            NativeCarrier::new(native, path, 2, Rc::default()),
            BINDING,
            LIMITS,
        );
        assert_eq!(next.load().unwrap().0, stored);
        assert_eq!(
            next.commit(&Batch {
                strict: true,
                ..Batch::default()
            }),
            Commit::Applied
        );
    })));
    let refused = Err(Error::Collection(Refusal::LostAuthority));
    assert_eq!(port.load(), refused);
    assert_eq!(first_calls.opens.get(), 3);
    assert_eq!(port.load(), refused);
    assert_eq!(first_calls.opens.get(), 3);
}
