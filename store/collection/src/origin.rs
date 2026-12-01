//! The durable source-free collection port (LLP 1172.026.006 §3–6).

mod records;

pub(crate) use records::visit_primaries;

use crate::{storage::family_key, Engine};
use exact_collection_api::{
    origin::{
        collection_id, Edit, EditDelivery, EditReply, OriginHead, OriginPort, OriginRefusal,
        OriginWindow, StoreWhy,
    },
    Collection, Cut, Descriptor, DescriptorError,
};
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal as StoreRefusal, Store};
use std::cell::Cell;

pub(crate) struct Origin<'a> {
    names: (&'a str, &'a str),
    pub(crate) collection: &'a Collection<'a>,
    head_key: Vec<u8>,
    blocked: Cell<Option<OriginRefusal>>,
}

impl<'a, S: Store> Engine<'a, S> {
    /// Selects the origin port on the caller's already acquired store handle.
    pub fn new_origin(
        schema: &'a Descriptor<'a>,
        store: S,
        app_id: &'a str,
        name: &'a str,
    ) -> Result<Self, OriginRefusal> {
        use OriginRefusal::*;
        let id = collection_id(app_id, name).map_err(|_| Descriptor)?;
        let collection = schema.collection(id).map_err(|_| Descriptor)?;
        if schema
            .sources
            .iter()
            .any(|source| source.collections.contains(&id))
        {
            return Err(SourceAssigned);
        }
        match schema.validate() {
            Ok(()) | Err(DescriptorError::MissingOwner(_)) => {}
            Err(DescriptorError::DuplicateCollection(_)) => return Err(IdCollision),
            Err(_) => return Err(Descriptor),
        }
        if !matches!(collection.order, [order] if !order.descending && collection.primary == [order.field])
            || collection.prefix_len != 0
            || crate::storage::marker(collection).is_some()
        {
            return Err(Descriptor);
        }
        let origin = Origin {
            names: (app_id, name),
            collection,
            head_key: family_key(id, 8, false),
            blocked: Cell::new(Some(NotOpen)),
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
        StoreRefusal::NotAByteStore => StoreWhy::UseByteStoreDirectory,
        StoreRefusal::UnsupportedFormat { .. } => StoreWhy::UseCompatibleBuild,
        #[cfg(not(target_arch = "wasm32"))]
        StoreRefusal::DifferentStoreKind { .. } => StoreWhy::UseCompatibleBuild,
        StoreRefusal::CannotRecover(_) => StoreWhy::RestoreIntactStore,
    };
    OriginRefusal::Store(why)
}
