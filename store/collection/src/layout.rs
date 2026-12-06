//! What the store remembers of a collection's layout (LLP 1172.026.005 §4).

use crate::{
    storage::{family_key, marker},
    store_refusal,
};
use exact_collection_api::{Access, CollectionId, Descriptor, DescriptorError, Layout};
use exact_store_api::{Batch, Range, Refusal, StoreRead, Value};

pub use exact_collection_api::MAX_APART;

pub fn layout_key(collection: CollectionId) -> Vec<u8> {
    family_key(collection, 7, false)
}

pub(crate) fn prepare<const ALLOW_LOCAL: bool>(
    schema: &Descriptor<'_>,
    store: &dyn StoreRead,
) -> Result<Option<(CollectionId, Batch)>, DescriptorError> {
    let opened = |id, error| DescriptorError::OpenStore(id, store_refusal(error));
    let mut writes = Vec::new();
    let first = if let Some(mark) = schema.collections.iter().find_map(marker) {
        (mark.open)(
            schema,
            layout_key,
            &ReadLayout(store),
            ALLOW_LOCAL,
            &mut writes,
        )?
    } else {
        let mut first = None;
        for collection in schema.collections {
            let id = collection.id;
            let key = layout_key(id);
            let stored = store.read(&key).map_err(|e| opened(id, e))?;
            if stored.as_deref().is_some_and(Layout::is_paged) {
                return Err(DescriptorError::PagedOwnershipChanged(id));
            }
            let layout = Layout::read(schema, collection, stored.as_deref(), ALLOW_LOCAL)?;
            if !ALLOW_LOCAL {
                layout.require_unmarked(id)?;
            } else if let Some(operation) = layout.edit(id, key, None, &ReadLayout(store))? {
                first.get_or_insert(id);
                writes.push(operation);
            }
        }
        first
    };
    first
        .map(|id| {
            Batch::new(writes)
                .map(|batch| (id, batch))
                .map_err(|e| opened(id, e))
        })
        .transpose()
}

struct ReadLayout<'a>(&'a dyn StoreRead);

impl Access for ReadLayout<'_> {
    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.0.read_many(keys)
    }

    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.0.visit(range, visit)
    }
}
