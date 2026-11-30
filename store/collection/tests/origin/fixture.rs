use exact_collection::Engine;
use exact_collection_api::{origin::*, *};
use exact_store_api::{Epoch, Store, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::path::Path;

pub(super) const APP: &str = "origin.例";
pub(super) const NAME: &str = "notes";
pub(super) const ID: u32 = 0x8ce5e37b;
pub(super) const EPOCH: Epoch = 7;
pub(super) const PATH: &str = "notes";
const FIELDS: &[Field] = &[
    Field {
        number: 3,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
    Field {
        number: 9,
        scalar: Scalar::Text,
        nullable: false,
        apart: None,
    },
];
pub(super) const COLLECTION: Collection<'static> = Collection {
    id: ID,
    holding: Holding::Windowed,
    shape: 2,
    version: 4,
    fields: FIELDS,
    primary: &[3],
    order: &[Projection {
        field: 3,
        descending: false,
    }],
    prefix_len: 0,
};
pub(super) static SCHEMA: Descriptor<'static> = Descriptor {
    sources: &[],
    collections: &[COLLECTION],
};

pub(super) fn key(id: &str) -> Key {
    vec![Value::Text(id.into())]
}

pub(super) fn row(id: &str, title: &str) -> Row {
    Row {
        shape: COLLECTION.shape,
        version: COLLECTION.version,
        fields: vec![Value::Text(id.into()), Value::Text(title.into())],
    }
}

pub(super) fn input(
    counter: u64,
    expected_head: OriginHead,
    writes: Vec<Write>,
) -> exact_collection_api::origin::Edit {
    exact_collection_api::origin::Edit {
        collection: ID,
        op: OperationId {
            epoch: EPOCH,
            counter,
        },
        expected_head,
        writes,
    }
}

pub(super) fn refused(op: OperationId, why: OriginRefusal) -> EditDelivery {
    EditDelivery::Answer(EditReply::Refused { op, why })
}

pub(super) fn store(dirs: &Directories) -> Memory {
    dirs.open(Path::new(PATH), EPOCH).unwrap()
}

pub(super) fn views(port: &impl OriginPort) -> [Result<OriginWindow, OriginRefusal>; 6] {
    let middle = COLLECTION.position(&row("b", "")).unwrap();
    [
        port.read(&Cut::Low, false, 64),
        port.read(&Cut::High, true, 64),
        port.read(&Cut::Before(middle.clone()), false, 2),
        port.read(&Cut::Before(middle.clone()), true, 2),
        port.read(&Cut::After(middle.clone()), false, 2),
        port.read(&Cut::After(middle), true, 2),
    ]
}

pub(super) fn compare(real: &impl OriginPort, interim: &impl OriginPort) -> Result<(), String> {
    let actual = real.head();
    let expected = interim.head();
    if actual != expected {
        return Err(format!("head differs: {actual:?} and {expected:?}"));
    }
    for (index, (actual, expected)) in views(real).into_iter().zip(views(interim)).enumerate() {
        if actual != expected {
            return Err(format!(
                "ordered run differs at cut {index}: {actual:?} and {expected:?}"
            ));
        }
    }
    Ok(())
}

pub(super) fn journey<S: Store>(mut reopen: impl FnMut() -> S) -> Result<(), String> {
    let mut interim = OriginInterim::admit(&SCHEMA, APP, NAME).unwrap();
    let mut real = Engine::new_origin(&SCHEMA, reopen(), APP, NAME).unwrap();
    let step = |real: &mut Engine<'_, S>, interim: &mut OriginInterim<'_>| {
        let expected = interim.open(APP, NAME);
        let actual = OriginPort::open(real, APP, NAME);
        if actual != expected {
            return Err(format!("open head differs: {actual:?} and {expected:?}"));
        }
        compare(real, interim)
    };
    step(&mut real, &mut interim)?;
    for (i, writes) in [
        vec![
            Write::Add(row("b", "first")),
            Write::Add(row("é", "second")),
        ],
        vec![Write::Put(row("b", "revised"))],
        vec![Write::Remove(key("é"))],
        vec![Write::Remove(key("b")), Write::Put(row("a\0", "renamed"))],
        vec![Write::Remove(key("a\0")), Write::Remove(key("absent"))],
        vec![Write::Remove(key("absent"))],
        vec![
            Write::Add(row("z", "unapplied")),
            Write::Add(row("z", "duplicate")),
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let edit = input(i as u64 + 1, interim.head().unwrap(), writes);
        let expected = interim.edit(edit.clone());
        let actual = real.edit(edit);
        if actual != expected {
            return Err(format!(
                "step {i} reply differs: {actual:?} and {expected:?}"
            ));
        }
        compare(&real, &interim).map_err(|error| format!("step {i}: {error}"))?;
        drop(real);
        real = Engine::new_origin(&SCHEMA, reopen(), APP, NAME).unwrap();
        step(&mut real, &mut interim)?;
    }
    Ok(())
}

pub(super) fn snapshot(store: &impl Store) -> Vec<(Vec<u8>, Vec<u8>)> {
    use exact_store_api::{Bound, Range};
    let mut entries = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                reverse: false,
                limit: usize::MAX,
            },
            &mut |key, value| {
                entries.push((key.to_vec(), value.to_vec()));
                true
            },
        )
        .unwrap();
    entries
}
