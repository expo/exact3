use crate::{durable::FaultStore, fixture::*};
use exact_collection::Engine;
use exact_collection_api::{DescriptorError, Refusal};
use exact_store_api::{Refusal as StoreRefusal, StoreDirectory, StoreKind};
use exact_store_memory::Directories;
use std::path::Path;

const INCOMPATIBLE: &str = "collection 7 open failed (reopen with a compatible store format)";
const WRONG_KEY: &str = "collection 7 open failed (correct the input and reuse the successor)";

fn check_open_refusal(error: StoreRefusal, expected: Refusal, display: &str) {
    let dirs = Directories::default();
    let store = FaultStore::new(dirs.open(Path::new("open-refusal"), 1).unwrap());
    store.read_refusal.set(Some(error));
    let error = Engine::new(&SCHEMA, store).err().expect("open must fail");
    assert_eq!(error, DescriptorError::OpenStore(MESSAGES, expected));
    assert_eq!(error.to_string(), display);
}

#[test]
fn busy() {
    check_open_refusal(
        StoreRefusal::Busy,
        Refusal::Busy,
        "collection 7 open failed (retry after the store is available)",
    );
}

#[test]
fn full() {
    check_open_refusal(
        StoreRefusal::Full,
        Refusal::Full,
        "collection 7 open failed (make room before retrying)",
    );
}

#[test]
fn host_failure() {
    check_open_refusal(
        StoreRefusal::HostFailure("read failed".into()),
        Refusal::HostFailure,
        "collection 7 open failed (fence the old writer and recover the head and tokens before reusing a number)",
    );
}

#[test]
fn unsupported_format() {
    check_open_refusal(
        StoreRefusal::UnsupportedFormat { version: 20 },
        Refusal::IncompatibleStore,
        INCOMPATIBLE,
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn different_store_kind() {
    check_open_refusal(
        StoreRefusal::DifferentStoreKind {
            found: StoreKind::NumberedFiles,
        },
        Refusal::IncompatibleStore,
        INCOMPATIBLE,
    );
}

#[test]
fn cannot_recover() {
    check_open_refusal(
        StoreRefusal::CannotRecover("read damaged bytes".into()),
        Refusal::IncompatibleStore,
        INCOMPATIBLE,
    );
}

#[test]
fn not_a_byte_store() {
    check_open_refusal(
        StoreRefusal::NotAByteStore,
        Refusal::IncompatibleStore,
        INCOMPATIBLE,
    );
}

#[test]
fn superseded() {
    check_open_refusal(
        StoreRefusal::Superseded {
            requested: 1,
            recorded: 2,
        },
        Refusal::LostAuthority,
        "collection 7 open failed (regain the grant or epoch)",
    );
}

#[test]
fn key_out_of_bounds() {
    check_open_refusal(
        StoreRefusal::KeyOutOfBounds { bytes: 0 },
        Refusal::WrongKey,
        WRONG_KEY,
    );
}

#[test]
fn reserved_key() {
    check_open_refusal(StoreRefusal::ReservedKey, Refusal::WrongKey, WRONG_KEY);
}

#[test]
fn batch_out_of_bounds() {
    check_open_refusal(
        StoreRefusal::BatchOutOfBounds,
        Refusal::IncompatibleStore,
        INCOMPATIBLE,
    );
}
