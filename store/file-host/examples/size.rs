#![forbid(unsafe_code)]

#[cfg(all(unix, any(feature = "file-size", feature = "sqlite-size")))]
fn exercise(directory: impl exact_store_api::StoreDirectory, path: &std::path::Path) {
    use exact_store_api::{Batch, Durability, Operation, Store};

    let mut store = directory.open(path, 1).unwrap();
    let batch = Batch::new([
        Operation::Put(b"small".to_vec(), b"answer".to_vec()),
        Operation::Put(b"big".to_vec(), vec![7; 16_384]),
    ])
    .unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    assert_eq!(store.get(b"small").unwrap().unwrap(), b"answer");
    assert_eq!(store.get(b"big").unwrap().unwrap(), [7; 16_384]);
    let batch = Batch::new([
        Operation::Delete(b"big".to_vec()),
        Operation::Put(b"small".to_vec(), b"next".to_vec()),
    ])
    .unwrap();
    store.commit(&batch, Durability::Relaxed).unwrap();
    assert_eq!(store.get(b"big").unwrap(), None);
    store.commit(&Batch::default(), Durability::Strict).unwrap();
    while store.maintain().unwrap() {}
    directory.close(store).unwrap();
    let reopened = directory.open(path, 1).unwrap();
    assert_eq!(reopened.get(b"small").unwrap().unwrap(), b"next");
    directory.close(reopened).unwrap();
}

fn main() {
    let path = std::env::args_os().nth(1);
    std::hint::black_box(&path);
    #[cfg(all(unix, feature = "file-size"))]
    exercise(
        exact_store_file_host::Directory::default(),
        std::path::Path::new(&path.unwrap()),
    );
    #[cfg(all(unix, feature = "sqlite-size", not(feature = "file-size")))]
    {
        #[cfg(feature = "system-size")]
        println!("SQLite {}", rusqlite::version());
        exercise(
            exact_store_sqlite::SqliteDirectory,
            std::path::Path::new(&path.unwrap()),
        );
    }
}
