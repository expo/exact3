#![cfg(unix)]

use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
use exact_store_file_host::Directory;

#[test]
fn lock_lifetime_and_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store");
    let directory = Directory::default();
    let mut store = directory.open(&path, 1).unwrap();
    let batch = Batch::new([Operation::Put(b"key".to_vec(), b"value".to_vec())]).unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    assert!(matches!(directory.open(&path, 2), Err(Refusal::Busy)));
    assert_eq!(directory.destroy(&path), Err(Refusal::Busy));
    directory.close(store).unwrap();
    let store = directory.open(&path, 2).unwrap();
    assert_eq!(store.get(b"key").unwrap(), Some(b"value".to_vec()));
    directory.close(store).unwrap();
    assert!(matches!(
        directory.open(&path, 1),
        Err(Refusal::Superseded {
            requested: 1,
            recorded: 2
        })
    ));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
const SPAWN_REOPENS: usize = 3_000;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn busy_reopens_during_spawn<D: StoreDirectory>(
    directory: &D,
    path: &std::path::Path,
    create: impl Fn(&std::path::Path) -> D::Handle,
) -> usize {
    let mut path = path.to_owned();
    let mut store = create(&path);
    std::thread::scope(|scope| {
        let (done, spawning) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            let mut child = std::process::Command::new("/usr/bin/true");
            while spawning.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                assert!(child.status().unwrap().success());
            }
        });
        let mut busy = 0;
        for _ in 0..SPAWN_REOPENS {
            drop(store);
            store = match directory.open(&path, 1) {
                Ok(store) => store,
                Err(Refusal::Busy) => {
                    busy += 1;
                    path = path.with_file_name(busy.to_string());
                    create(&path)
                }
                Err(error) => panic!("unexpected reopen refusal: {error:?}"),
            };
        }
        drop(done);
        busy
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "3,000 on-disk reopens and a concurrent process spawn loop"]
fn drop_releases_the_lease_during_spawn() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("first");
    let directory = Directory::default();
    let busy =
        busy_reopens_during_spawn(&directory, &path, |path| directory.open(path, 1).unwrap());
    let result =
        format!("File store: Busy on {busy}/{SPAWN_REOPENS} immediate reopens during spawn");
    assert_eq!(busy, 0, "{result}");
    println!("{result}");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "3,000 on-disk reopens and a concurrent process spawn loop"]
fn native_drop_releases_the_lease_during_spawn() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("first");
    let directory = exact_store_file_host::NativeDirectory::new(7, Default::default());
    let busy = busy_reopens_during_spawn(&directory, &path, |path| {
        directory.create(path, 1, 1).unwrap()
    });
    let result =
        format!("Native file store: Busy on {busy}/{SPAWN_REOPENS} immediate reopens during spawn");
    assert_eq!(busy, 0, "{result}");
    println!("{result}");
}

#[allow(dead_code)]
#[path = "../../web/tests/checks/upgrade_fixture.rs"]
mod fixture;

#[test]
fn committed_format_one_images_open_on_numbered_files() {
    let vm = tempfile::tempdir().unwrap();
    for name in fixture::IMAGES {
        let path = vm.path().join(name);
        std::fs::create_dir(&path).unwrap();
        let image = fixture::files(name);
        let exact_store_reader::Outcome::Store(reference) = exact_store_reader::read(&image) else {
            panic!("fixture {name} is not a store");
        };
        assert!(!reference.rows.is_empty());
        for (file, bytes) in image {
            std::fs::write(path.join(file.to_string()), bytes).unwrap();
        }
        let directory = Directory::default();
        let mut store = directory.open(&path, reference.epoch).unwrap();
        let check = |store: &dyn Store| {
            let keys: Vec<_> = reference
                .rows
                .iter()
                .map(|(key, _)| key.as_slice())
                .collect();
            let actual = store.get_many(&keys).unwrap();
            for ((key, value), actual) in reference.rows.iter().zip(actual) {
                assert_eq!(actual.as_ref(), Some(value), "{name}, {key:?}");
            }
        };
        check(&store);
        while store.maintain().unwrap() {}
        directory.close(store).unwrap();
        check(&directory.open(&path, reference.epoch).unwrap());
        println!(
            "{name}: {} rows after open and maintenance",
            reference.rows.len()
        );
    }
}

#[test]
#[ignore = "run with the files exported by the wasm round trip"]
fn wasm_written_files_open_natively() {
    let path = std::env::var_os("EXACT_FILE_HOST_WASM_IMAGE").unwrap();
    let store = Directory::default()
        .open(std::path::Path::new(&path), 1)
        .unwrap();
    assert_eq!(store.get(b"small").unwrap().unwrap(), b"next");
    assert_eq!(store.get(b"wasm").unwrap().unwrap(), b"wasm-write");
}

#[cfg(feature = "observe")]
#[test]
fn strict_and_relaxed_io_do_not_walk_retained_rows() {
    use exact_store_file_host::Io;
    use std::time::Instant;

    fn check(io: Io, syncs: u64) -> Result<(), &'static str> {
        if io.write_calls != 1 || io.write_bytes > 512 {
            return Err("one changed row exceeded one small positioned write");
        }
        assert!(io.read_calls <= 2 && io.read_bytes <= 368);
        assert_eq!(io.sync_calls, syncs);
        Ok(())
    }

    for n in [1_000_u32, 8_000] {
        let temp = tempfile::tempdir().unwrap();
        let dir = Directory::default();
        let mut store = dir.open(temp.path(), 1).unwrap();
        for start in (0..n).step_by(1_000) {
            let batch = Batch::new(
                (start..start + 1_000).map(|key| Operation::Put(key.to_be_bytes().into(), vec![1])),
            )
            .unwrap();
            store.commit(&batch, Durability::Relaxed).unwrap();
        }
        while store.maintain().unwrap() {}
        let batch = Batch::new([Operation::Put(0_u32.to_be_bytes().into(), vec![7])]).unwrap();
        for (mode, syncs) in [(Durability::Relaxed, 0), (Durability::Strict, 1)] {
            store.take_io();
            let start = Instant::now();
            store.commit(&batch, mode).unwrap();
            let io = store.take_io();
            check(io, syncs).unwrap();
            println!("{n} retained rows, {mode:?}, {:?}, {io:?}", start.elapsed());
        }
        store.commit(&batch, Durability::Relaxed).unwrap();
        store.commit(&batch, Durability::Relaxed).unwrap();
        assert_eq!(
            check(store.take_io(), 0),
            Err("one changed row exceeded one small positioned write")
        );
    }
}

mod native;

#[cfg(feature = "observe")]
#[path = "native/pace.rs"]
mod pace;

#[cfg(feature = "observe")]
#[path = "native/read_work.rs"]
mod read_work;

#[cfg(feature = "observe")]
#[path = "native/witness.rs"]
mod witness;

#[cfg(feature = "observe")]
#[path = "native/open_work.rs"]
mod open_work;

#[cfg(feature = "observe")]
#[path = "native/spares.rs"]
mod spares;

#[cfg(feature = "observe")]
#[path = "native/fill.rs"]
mod fill;

#[cfg(feature = "observe")]
#[path = "native/fill_checks.rs"]
mod fill_checks;

#[test]
fn next_writer_refuses_the_largest_format_one_epoch() {
    use exact_store_conformance::next::*;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("maximum");
    next_refuses_max(
        &exact_store_file_host::Directory::default(),
        &path,
        || files(root.path()),
        exact_store_api::Refusal::CannotRecover("the epoch cannot advance".into()),
    );
}
