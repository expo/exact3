use crate::Partition;
use exact_collection_api::{Collection, Descriptor, Field, Holding, Projection, Scalar, Source};
use exact_store_file_host::NativeDirectory;
use exact_sync_api::Limits;
use exact_sync_device::{Binding, Table};

pub const INCARNATION: u64 = 1;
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

pub static CATALOG: Descriptor<'static> = Descriptor {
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

pub fn partition(id: u8) -> Partition<'static> {
    Partition {
        catalog: &CATALOG,
        binding: BINDING,
        incarnation: INCARNATION,
        installation: [id; 16],
        limits: LIMITS,
    }
}

pub fn root() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

pub fn native() -> NativeDirectory {
    NativeDirectory::new(7, Default::default())
}
