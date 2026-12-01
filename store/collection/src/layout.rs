//! What the store remembers of a collection's layout (LLP 1172.026.005 §4).

use crate::{
    storage::{family_key, marker},
    store_refusal,
};
use exact_collection_api::{CollectionId, Descriptor, DescriptorError, Layout};
use exact_store_api::{Batch, Durability, Store};

pub use exact_collection_api::MAX_APART;

pub fn layout_key(collection: CollectionId) -> Vec<u8> {
    family_key(collection, 7, false)
}

pub(crate) fn open<S: Store, const ALLOW_LOCAL: bool>(
    schema: &Descriptor<'_>,
    store: &mut S,
) -> Result<(), DescriptorError> {
    let opened = |id, error| DescriptorError::OpenStore(id, store_refusal(error));
    let mut writes = Vec::new();
    let first = if let Some(mark) = schema.collections.iter().find_map(marker) {
        (mark.open)(schema, layout_key, store, ALLOW_LOCAL, &mut writes)?
    } else {
        let mut first = None;
        for collection in schema.collections {
            let id = collection.id;
            let key = layout_key(id);
            let stored = store.get(&key).map_err(|e| opened(id, e))?;
            let layout = Layout::read(schema, collection, stored.as_deref(), ALLOW_LOCAL)?;
            if !ALLOW_LOCAL {
                layout.require_unmarked(id)?;
            } else if let Some(operation) = layout.edit(id, key, None, store)? {
                first.get_or_insert(id);
                writes.push(operation);
            }
        }
        first
    };
    if let Some(id) = first {
        let batch = Batch::new(writes).map_err(|e| opened(id, e))?;
        store
            .commit(&batch, Durability::Strict)
            .map_err(|e| opened(id, e))?;
    }
    Ok(())
}
