#![cfg(not(target_arch = "wasm32"))]

use exact_store_api::{Epoch, Refusal, StoreDirectory};
use exact_store_conformance::drive;
use exact_store_sqlite::SqliteDirectory;

// The reference schedule also checks stale live handles. Opt into the shared SQLite
// connection path for that schedule, and exercise the exclusive trait path separately.
struct Shared;
impl StoreDirectory for Shared {
    type Handle = <SqliteDirectory as StoreDirectory>::Handle;

    fn open(&self, dir: &std::path::Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        SqliteDirectory::open_shared(dir, epoch)
    }

    fn open_next(&self, dir: &std::path::Path) -> Result<(Self::Handle, Epoch), Refusal> {
        SqliteDirectory.open_next(dir)
    }

    fn open_next_when(
        &self,
        dir: &std::path::Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        SqliteDirectory.open_next_when(dir, admit)
    }

    fn close(&self, store: Self::Handle) -> Result<(), Refusal> {
        SqliteDirectory.close(store)
    }

    fn destroy(&self, dir: &std::path::Path) -> Result<(), Refusal> {
        SqliteDirectory.destroy(dir)
    }
}

#[test]
fn sqlite_against_reference() {
    sqlite_seeds(8);
}

#[test]
#[ignore = "the hourly store conformance unit"]
fn hourly_sqlite_against_reference() {
    sqlite_seeds(200);
}

fn sqlite_seeds(seeds: u64) {
    let temp = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        let shards: Vec<_> = (0..4)
            .map(|shard| {
                let root = temp.path();
                scope.spawn(move || {
                    (shard..seeds).step_by(4).try_for_each(|seed| {
                        drive(&Shared, &root.join(seed.to_string()), seed, 400)
                    })
                })
            })
            .collect();
        for shard in shards {
            shard
                .join()
                .unwrap()
                .unwrap_or_else(|difference| panic!("{difference}"));
        }
    });
    println!(
        "SQLite: {seeds} seeds, {} generated and {} scripted steps",
        seeds * 400,
        seeds * 4
    );
}

#[path = "sqlite/side_values.rs"]
mod side_values;

#[test]
fn sqlite_side_values_against_reference() {
    let temp = tempfile::tempdir().unwrap();
    for exclusive in [false, true] {
        for seed in [0, 1] {
            side_values::drive(
                &temp.path().join(format!("{exclusive}-{seed}")),
                seed,
                exclusive,
            );
        }
    }
}

#[path = "next/race.rs"]
mod race;

#[test]
fn sqlite_next_child() {
    race::child(SqliteDirectory);
}

#[test]
#[ignore = "1,000 on-disk thread races and 1,000 split-open controls"]
fn sqlite_next_races_in_threads() {
    let temp = tempfile::tempdir().unwrap();
    race::threads(&temp.path().join("partition"), || SqliteDirectory);
}

#[test]
#[ignore = "1,000 on-disk process races and 1,000 split-open controls"]
fn sqlite_next_races_in_processes() {
    let temp = tempfile::tempdir().unwrap();
    race::processes(
        &temp.path().join("partition"),
        SqliteDirectory,
        "sqlite_next_child",
    );
}

#[test]
fn sqlite_next_answers() {
    use exact_store_conformance::next::*;
    let temp = tempfile::tempdir().unwrap();
    let path = |name| temp.path().join(name);
    next_starts_at_one(&SqliteDirectory, &path("fresh"));

    let fence = tempfile::tempdir().unwrap();
    next_fences_lower_open(&SqliteDirectory, &fence.path().join("partition"), || {
        files(fence.path())
    });
    let live = tempfile::tempdir().unwrap();
    next_is_exclusive(
        &SqliteDirectory,
        &live.path().join("partition"),
        || files(live.path()),
        true,
    );
    next_follows_ordinary_open(&SqliteDirectory, &path("epochs"));
    let maximum = tempfile::tempdir().unwrap();
    next_refuses_max(
        &SqliteDirectory,
        &maximum.path().join("partition"),
        || files(maximum.path()),
        Refusal::CannotRecover("the epoch cannot advance".into()),
    );
}

#[test]
fn sqlite_superseded_open_preserves_staged_file() {
    use exact_store_conformance::next::files;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("partition");
    let store = SqliteDirectory.open(&path, 5).unwrap();
    SqliteDirectory.close(store).unwrap();
    std::fs::write(path.join("store.sqlite-new"), []).unwrap();

    let before = files(temp.path());
    assert_eq!(
        SqliteDirectory.open(&path, 4).err(),
        Some(Refusal::Superseded {
            requested: 4,
            recorded: 5,
        }),
    );
    assert_eq!(files(temp.path()), before);
}

#[test]
fn seeded_sqlite_split_exposes_epoch_zero() {
    let temp = tempfile::tempdir().unwrap();
    exact_store_conformance::next::split_creates_at_zero(&SqliteDirectory, temp.path());
}
