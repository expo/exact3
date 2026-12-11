//! Acceptance checks for LLP 1183.018: single-emitter uncompressed save &
//! compaction, Send + Sync FrozenSnapshot (including supplied content), and
//! ordered BackgroundSaver.

use exact_game_core::{
    compact_save, components, BackgroundSaver, Component, Content, Data, FrozenSnapshot, Game,
    Identity, Input, InputEvent, InputKind, PagedMap, PagedVec, Player, Registration, Sim, Tick,
    World,
};
use exact_game_drift::Drift;
use exact_game_durable::{FaultStore, Refusal, Step, Store};
use std::sync::{Arc, Mutex};

fn assert_send_sync_clone<T: Send + Sync + Clone>() {}

mod content_and_paged_game {
    use super::*;

    #[derive(Clone, Copy, Data)]
    #[data(name = "llp1183_018.Body")]
    pub struct Body {
        pub x: f32,
        pub y: f32,
        pub tag: u32,
    }

    #[derive(Clone, Default, Data)]
    #[data(name = "llp1183_018.Grid")]
    pub struct Grid {
        pub cells: PagedVec<u32>,
        pub labels: PagedMap<u32, u64>,
    }

    #[derive(Clone, Copy, Data)]
    #[data(name = "llp1183_018.Palette")]
    pub struct Palette {
        pub entries: [u32; 8],
    }

    components! {
        saved: [Body],
        resources: [Grid, Palette],
    }

    pub struct G;
    impl Game for G {
        type Args = u32;
        fn registration() -> Registration {
            Registration::new()
                .list(list())
                .supplied::<Palette>(|value, _reg| Ok(value))
        }
        fn setup(w: &mut World, count: &u32) {
            for i in 0..*count {
                w.spawn(Body {
                    x: i as f32 * 0.5,
                    y: (i % 7) as f32,
                    tag: i,
                });
            }
            let mut grid = Grid::default();
            for i in 0..256u32 {
                grid.cells.push(i % 13);
            }
            for k in 0..32u32 {
                grid.labels.insert(k * 3, u64::from(k) * 100);
            }
            w.insert_resource(grid);
        }
        fn tick(w: &mut World, _: &Input, _: &u32) {
            for (_, mut b) in w.query::<&mut Body>().iter() {
                b.x += 1.0;
            }
        }
    }
}

#[test]
fn frozen_snapshot_exact_save_parity() {
    assert_send_sync_clone::<FrozenSnapshot>();

    // 1. Drift fixture with queued input and steps.
    let mut drift = Sim::new::<Drift>(Default::default(), 42, Identity::default()).unwrap();
    drift.step(10);
    drift
        .input(InputEvent {
            player: Player(0),
            at: Tick(drift.tick().0 + 2),
            kind: InputKind::Pressed("left".into()),
        })
        .unwrap();
    let expected = drift.save();
    let uncompressed = drift.save_uncompressed();
    let compacted = compact_save(&uncompressed).unwrap();
    assert_eq!(compacted, expected, "compact(save_uncompressed) == save");

    let snap = drift.freeze();
    assert_eq!(snap.to_save_bytes().unwrap(), expected);
    let reopened = snap.open::<Drift>().unwrap();
    assert_eq!(reopened.hash(), drift.hash());

    // 2. Game with PagedVec, PagedMap, and supplied CONTENT digest.
    let content = Content::default();
    let palette_bytes = exact_game_core::data::encode(&content_and_paged_game::Palette {
        entries: [1, 2, 3, 4, 5, 6, 7, 8],
    });
    let digest = content.add(palette_bytes);
    let mut sim = Sim::new_with::<content_and_paged_game::G>(
        128,
        9,
        Identity {
            logic: 7,
            content: 3,
        },
        &content,
        &[(content_and_paged_game::Palette::ID, digest)],
    )
    .unwrap();
    sim.step(3);
    let expected_c = sim.save();
    let snap_c = sim.freeze();
    assert_eq!(snap_c.to_save_bytes().unwrap(), expected_c);
    let loaded_c = snap_c.open::<content_and_paged_game::G>().unwrap();
    assert_eq!(loaded_c.hash(), sim.hash());
}

#[test]
fn frozen_snapshot_send_sync_and_supplied_content() {
    let content = Content::default();
    let palette_bytes = exact_game_core::data::encode(&content_and_paged_game::Palette {
        entries: [10, 20, 30, 40, 50, 60, 70, 80],
    });
    let digest = content.add(palette_bytes);
    let mut sim = Sim::new_with::<content_and_paged_game::G>(
        64,
        123,
        Identity {
            logic: 11,
            content: 22,
        },
        &content,
        &[(content_and_paged_game::Palette::ID, digest)],
    )
    .unwrap();
    sim.step(4);
    let expected_hash = sim.hash();
    let snapshot = sim.freeze();

    // Move FrozenSnapshot across a real OS thread and reconstruct Sim + step deterministically.
    let handle = std::thread::spawn(move || {
        let mut worker_sim = snapshot.open::<content_and_paged_game::G>().unwrap();
        assert_eq!(worker_sim.hash(), expected_hash);
        worker_sim.step(5);
        worker_sim.hash()
    });
    sim.step(5);
    assert_eq!(handle.join().unwrap(), sim.hash());
}

#[derive(Clone, Default)]
struct SharedFaultStore {
    inner: Arc<Mutex<FaultStore>>,
    puts: Arc<Mutex<Vec<String>>>,
}

impl Store for SharedFaultStore {
    fn put(&mut self, name: &str, bytes: &[u8]) -> Result<(), Refusal> {
        self.puts.lock().unwrap().push(name.to_owned());
        self.inner.lock().unwrap().put(name, bytes)
    }
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, Refusal> {
        self.inner.lock().unwrap().get(name)
    }
    fn drop(&mut self, name: &str) -> Result<(), Refusal> {
        Store::drop(&mut *self.inner.lock().unwrap(), name)
    }
    fn names(&self) -> Result<Vec<String>, Refusal> {
        self.inner.lock().unwrap().names()
    }
}

#[test]
fn background_saver_ordering_and_coalescing() {
    let store = SharedFaultStore::default();
    let probe = store.clone();
    let saver = BackgroundSaver::spawn(store);

    let mut sim = Sim::new::<Drift>(Default::default(), 5, Identity::default()).unwrap();
    sim.step(1);
    let snap1 = sim.freeze();
    sim.step(2);
    let snap2 = sim.freeze();
    sim.step(3);
    let snap3 = sim.freeze();

    // Submit keeps across two slots, then an envelope update and a drop barrier.
    saver.submit_keep("slot-a", snap1);
    saver.submit_keep("slot-a", snap2);
    saver.submit_keep("slot-b", snap3.clone());
    saver.submit_put_raw("settings", b"vol=80".to_vec());
    saver.submit_update("envelope", Some(snap3.tick()), |prev| {
        assert!(prev.is_none());
        Ok(Some(b"world+vol=80".to_vec()))
    });
    saver.submit_update("envelope", None, |prev| {
        assert_eq!(prev.as_deref(), Some(&b"world+vol=80"[..]));
        Ok(Some(b"world+vol=90".to_vec()))
    });
    saver.submit_drop("slot-a");
    saver.flush().unwrap();

    // slot-a was dropped after its keeps; slot-b, settings, and updated envelope survived.
    assert!(probe.get("slot-a").unwrap().is_none());
    let slot_b_bytes = probe.get("slot-b").unwrap().expect("slot-b persisted");
    assert_eq!(slot_b_bytes, sim.save());
    assert_eq!(
        probe.get("settings").unwrap().as_deref(),
        Some(&b"vol=80"[..])
    );
    assert_eq!(
        probe.get("envelope").unwrap().as_deref(),
        Some(&b"world+vol=90"[..])
    );
    let status = saver.poll_status();
    assert_eq!(status.pending, 0);
    assert_eq!(status.last_committed_tick, Some(snap3.tick()));
    assert!(status.last_error.is_none());

    // Failure surfaces cleanly through flush() and poll_status().
    let failing = FaultStore::default().stopping(Step::FileFlush);
    let fail_saver = BackgroundSaver::spawn(failing);
    fail_saver.submit_keep("slot-fail", snap3.clone());
    assert_eq!(fail_saver.flush(), Err(Refusal::Fault));
    assert_eq!(fail_saver.poll_status().last_error, Some(Refusal::Fault));

    // A later succeeding op must NEVER erase an earlier unacknowledged write failure.
    struct FailSlotA(FaultStore);
    impl Store for FailSlotA {
        fn put(&mut self, name: &str, bytes: &[u8]) -> Result<(), Refusal> {
            if name == "slot-a" {
                return Err(Refusal::Fault);
            }
            self.0.put(name, bytes)
        }
        fn get(&self, name: &str) -> Result<Option<Vec<u8>>, Refusal> {
            self.0.get(name)
        }
        fn drop(&mut self, name: &str) -> Result<(), Refusal> {
            self.0.drop(name)
        }
        fn names(&self) -> Result<Vec<String>, Refusal> {
            self.0.names()
        }
    }
    let partial_store = FailSlotA(FaultStore::default());
    let partial_saver = BackgroundSaver::spawn(partial_store);
    partial_saver.submit_keep("slot-a", snap3);
    partial_saver.submit_put_raw("slot-b", b"ok-bytes".to_vec());
    partial_saver.submit_drop("tmp");
    assert_eq!(
        partial_saver.flush(),
        Err(Refusal::Fault),
        "earlier slot-a write failure must not be erased by later slot-b/tmp successes"
    );
    assert_eq!(partial_saver.poll_status().last_error, Some(Refusal::Fault));
    // After flush() reported the latched error, a subsequent clean batch succeeds.
    partial_saver.submit_put_raw("slot-c", b"clean".to_vec());
    assert_eq!(partial_saver.flush(), Ok(()));
}
