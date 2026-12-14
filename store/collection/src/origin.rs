//! The durable source-free collection port (LLP 1172.026.006 §3–6).

mod records;

pub(crate) use records::{check_primary, visit_primaries};

use crate::{storage::family_key, Engine};
use exact_collection_api::{
    origin::{
        check_catalog, Edit, EditDelivery, EditReply, OriginHead, OriginPort, OriginRefusal,
        OriginWindow, StoreWhy, Write,
    },
    Collection, Cut, Descriptor,
};
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal as StoreRefusal, Store};
use std::cell::Cell;

type Stage = fn(&Origin<'_>, &dyn Store, Vec<Write>, OriginHead) -> Result<Batch, OriginRefusal>;

/// The durable origin's optional order entries, kept by the writer across reopen.
pub type OriginLinks = Option<&'static ProjectedOrigin>;

/// The operations selected for a durable origin with a non-default projection.
pub struct ProjectedOrigin {
    stage: Stage,
    pub(crate) read: crate::window::origin::ReadProjected,
}

impl ProjectedOrigin {
    /// Stage and read in the origin's declared order.
    pub const LINKS: OriginLinks = Some(&Self {
        stage: |origin, store, writes, next| {
            records::stage_ordered::<true, _>(origin, store, writes, next)
        },
        read: crate::window::origin::visit_projected,
    });
}

pub(crate) struct Origin<'a> {
    names: (&'a str, &'a str),
    pub(crate) collection: &'a Collection<'a>,
    pub(crate) links: OriginLinks,
    head_key: Vec<u8>,
    blocked: Cell<Option<OriginRefusal>>,
}

impl<'a, S: Store> Engine<'a, S> {
    /// Selects the ascending primary-key origin port on the caller's store handle.
    pub fn new_origin(
        schema: &'a Descriptor<'a>,
        store: S,
        app_id: &'a str,
        name: &'a str,
    ) -> Result<Self, OriginRefusal> {
        Self::new_origin_selected(schema, store, app_id, name, None)
    }

    /// Selects the origin port with the writer's entries for its declared order.
    pub fn new_origin_selected(
        schema: &'a Descriptor<'a>,
        store: S,
        app_id: &'a str,
        name: &'a str,
        links: OriginLinks,
    ) -> Result<Self, OriginRefusal> {
        let collection = check_catalog(schema, app_id, name, links.is_some())?;
        let origin = Origin {
            names: (app_id, name),
            collection,
            links,
            head_key: family_key(collection.id, 8, false),
            blocked: Cell::new(Some(OriginRefusal::NotOpen)),
        };
        Ok(Self::from_store(
            schema,
            store,
            Default::default(),
            Some(origin),
        ))
    }

    pub(crate) fn selected_origin(&self) -> Result<&Origin<'a>, OriginRefusal> {
        self.origin.as_ref().ok_or(OriginRefusal::NotOpen)
    }

    /// Certify a recovered head before acknowledging a write whose reply was lost.
    /// A reopen can see a whole batch which has not yet reached durable storage.
    pub fn confirm_origin(&mut self, expected: OriginHead) -> Result<(), OriginRefusal> {
        if OriginPort::head(self)? != expected {
            return Err(OriginRefusal::Damaged);
        }
        self.commit_store(&Batch::default(), Durability::Strict)
            .map_err(store_reason)
    }

    fn origin_edit(&mut self, edit: Edit) -> Result<Option<OriginHead>, OriginRefusal> {
        use OriginRefusal::*;
        let head = OriginPort::head(self)?;
        let origin = self.selected_origin()?;
        if edit.collection != origin.collection.id {
            return Err(NotOpen);
        }
        let next = head
            .seq
            .checked_add(1)
            .filter(|_| head == edit.expected_head && head.last_op != Some(edit.op));
        let Some(seq) = next else {
            return origin.checked(Err(Damaged));
        };
        if !(1..=8).contains(&edit.writes.len()) {
            return Err(EditSize(edit.writes.len()));
        }
        let successor = OriginHead {
            seq,
            last_op: Some(edit.op),
        };
        let batch = origin.checked(records::stage(origin, &self.store, edit.writes, successor))?;
        match self.commit_store(&batch, Durability::Strict) {
            Ok(()) => Ok(Some(successor)),
            Err(StoreRefusal::HostFailure(_)) => Ok(None),
            Err(error) => Err(store_reason(error)),
        }
    }
}

impl Origin<'_> {
    pub(crate) fn checked<T>(&self, result: Result<T, OriginRefusal>) -> Result<T, OriginRefusal> {
        if matches!(result, Err(OriginRefusal::Damaged)) {
            self.blocked.set(Some(OriginRefusal::Damaged));
        }
        result
    }

    fn recover(&self, store: &impl Store) -> Result<Option<OriginHead>, OriginRefusal> {
        use OriginRefusal::Damaged;
        let keys = [
            records::CATALOG_KEY,
            &self.head_key,
            &crate::layout::layout_key(self.collection.id),
        ];
        let [catalog, head, layout] = store
            .get_many(&keys)
            .map_err(store_reason)?
            .try_into()
            .map_err(|_| Damaged)?;
        if layout.is_some_and(|bytes| !bytes.is_empty()) {
            return Err(Damaged);
        }
        match catalog {
            Some(bytes) => {
                records::check_catalog(self, &bytes)?;
                records::decode_head(head.as_deref()).map(Some)
            }
            None if head.is_none() => {
                let mut occupied = false;
                store
                    .range(
                        Range {
                            lo: Bound::Included(b"C\x01"),
                            hi: Bound::Excluded(b"C\x02"),
                            reverse: false,
                            limit: 1,
                        },
                        &mut |_, _| {
                            occupied = true;
                            false
                        },
                    )
                    .map_err(store_reason)?;
                if occupied {
                    return Err(Damaged);
                }
                Ok(None)
            }
            None => Err(Damaged),
        }
    }
}

impl<S: Store> OriginPort for Engine<'_, S> {
    fn open(&mut self, app_id: &str, name: &str) -> Result<OriginHead, OriginRefusal> {
        use OriginRefusal::*;
        let origin = self.selected_origin()?;
        if self.uncertain.get() {
            return Err(RecoveryRequired);
        }
        if origin.names != (app_id, name) {
            return Err(Descriptor);
        }
        let recovered = origin.recover(&self.store).inspect_err(|why| {
            origin.blocked.set(Some(why.clone()));
        })?;
        let head = recovered.unwrap_or_default();
        if recovered.is_none() {
            let catalog = records::catalog(origin).map_err(|_| Descriptor)?;
            let batch = Batch::new([
                Operation::Put(records::CATALOG_KEY.into(), catalog),
                Operation::Put(origin.head_key.clone(), records::encode_head(head)),
            ])
            .map_err(store_reason)?;
            self.commit_store(&batch, Durability::Strict)
                .map_err(store_reason)?;
        }
        self.selected_origin()?.blocked.set(None);
        Ok(head)
    }

    fn head(&self) -> Result<OriginHead, OriginRefusal> {
        let origin = self.selected_origin()?;
        if self.uncertain.get() {
            return Err(OriginRefusal::RecoveryRequired);
        }
        if let Some(why) = origin.blocked.take() {
            origin.blocked.set(Some(why.clone()));
            return Err(why);
        }
        let bytes = self.store.get(&origin.head_key).map_err(store_reason)?;
        origin.checked(records::decode_head(bytes.as_deref()))
    }

    fn edit(&mut self, edit: Edit) -> EditDelivery {
        let op = edit.op;
        match self.origin_edit(edit) {
            Ok(Some(head)) => EditDelivery::Answer(EditReply::Committed { op, head }),
            Ok(None) => EditDelivery::Reconcile { op },
            Err(why) => EditDelivery::Answer(EditReply::Refused { op, why }),
        }
    }

    fn read(&self, from: &Cut, reverse: bool, limit: usize) -> Result<OriginWindow, OriginRefusal> {
        self.read_origin(from, reverse, limit)
    }
}

pub(crate) fn store_reason(error: StoreRefusal) -> OriginRefusal {
    let why = match error {
        StoreRefusal::KeyOutOfBounds { .. } => StoreWhy::CorrectKeySize,
        StoreRefusal::ReservedKey => StoreWhy::UseApplicationKey,
        StoreRefusal::BatchOutOfBounds => StoreWhy::ReduceBatch,
        StoreRefusal::Superseded { .. } => StoreWhy::OpenAsCurrentWriter,
        StoreRefusal::Busy => StoreWhy::RetryWhenAvailable,
        StoreRefusal::Full => StoreWhy::FreeSpaceAndRetry,
        StoreRefusal::HostFailure(_) => StoreWhy::ReopenStore,
        #[cfg(not(target_arch = "wasm32"))]
        StoreRefusal::AccessDenied(_) => StoreWhy::ReopenStore,
        StoreRefusal::NotAByteStore => StoreWhy::UseByteStoreDirectory,
        StoreRefusal::UnsupportedFormat { .. } => StoreWhy::UseCompatibleBuild,
        #[cfg(not(target_arch = "wasm32"))]
        StoreRefusal::DifferentStoreKind { .. } => StoreWhy::UseCompatibleBuild,
        #[cfg(not(target_arch = "wasm32"))]
        StoreRefusal::DifferentPartition => StoreWhy::UseByteStoreDirectory,
        StoreRefusal::CannotRecover(_) => StoreWhy::RestoreIntactStore,
    };
    OriginRefusal::Store(why)
}
