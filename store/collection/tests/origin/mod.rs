use exact_collection::Engine;
use exact_collection_api::{origin::*, *};
use exact_store_api::{Store, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::path::Path;

mod catalog;
mod edges;
mod faults;
mod generated;
mod held;
mod probe;
mod records;
mod set;
mod work;

mod fixture;
use fixture::*;

#[test]
fn origin_keeps_one_strict_head_across_reopen() {
    let dirs = Directories::default();
    journey(|| store(&dirs)).unwrap();
}
