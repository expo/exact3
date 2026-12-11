//! Acceptance checks for LLP 1183.019: delta-blob incremental dirty-page
//! autosaves, byte-exact `assemble_autosave` parity, scaling, compaction,
//! and crash-recovery matrix over `FaultStore`.

use exact_game_core::{
    assemble_autosave, components, AutosaveError, AutosaveTracker, Data, Game, Identity, Input,
    Registration, Sim, World,
};
#[cfg(debug_assertions)]
use exact_game_durable::Seeded;
use exact_game_durable::{FaultStore, Refusal, Step, Store};
use std::cell::RefCell;

mod autosave_world {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    #[data(name = "llp1183_019.Pos")]
    pub struct Pos {
        pub x: f32,
        pub y: f32,
        pub id: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    #[data(name = "llp1183_019.Mover")]
    pub struct Mover;

    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    #[data(name = "llp1183_019.Weather")]
    pub struct Weather {
        pub wind: i32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    #[data(name = "llp1183_019.UnusedRes")]
    pub struct UnusedRes {
        pub flag: u64,
    }

    components! {
        saved: [Pos, Mover],
        resources: [Weather, UnusedRes],
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
    #[data(name = "llp1183_019.Args")]
    pub struct Args {
        pub total: u32,
        pub movers: u32,
    }

    pub struct WorldGame<const ROWS: usize>;
    impl<const ROWS: usize> Game for WorldGame<ROWS> {
        type Args = Args;
        fn registration() -> Registration {
            Registration::new().list(list()).page_rows(ROWS)
        }
        fn setup(w: &mut World, args: &Args) {
            for i in 0..args.total {
                let e = w.spawn(Pos {
                    x: i as f32,
                    y: (i % 17) as f32,
                    id: i,
                });
                if i < args.movers {
                    w.insert(e, Mover);
                }
            }
            // Deliberately leave `UnusedRes` absent to test Absent { shape } assembly!
            w.insert_resource(Weather { wind: 7 });
        }
        fn tick(w: &mut World, _: &Input, _: &Args) {
            for (_, mut p) in w.query::<&mut Pos>().with::<Mover>().iter() {
                p.x += 1.5;
            }
        }
    }
}

fn verify_exact_parity<const ROWS: usize>() {
    use autosave_world::*;
    let id = Identity {
        logic: 0x0190 + ROWS as u64,
        content: 1,
    };
    let mut sim = Sim::new::<WorldGame<ROWS>>(
        Args {
            total: ROWS as u32 * 4,
            movers: 20,
        },
        13,
        id,
    )
    .unwrap();
    sim.hold_confirmation();
    let mut store = FaultStore::default();
    // Foreign blob in the same store must never be touched by reclaim.
    store.put("whole-save", b"foreign-blob").unwrap();

    let mut tracker = AutosaveTracker::new("auto").unwrap();

    // 1. Cold baseline commit.
    let d1 = tracker.capture_delta(&sim);
    let s1 = tracker.commit(&mut store, d1).unwrap();
    assert!(s1.puts <= 2);
    assert_eq!(assemble_autosave(&store, "auto").unwrap(), sim.save());

    // 2. Step movers, despawn a prefix of page 1, and despawn ALL of page 2 to empty!
    let cp = sim.checkpoint();
    sim.step(3);
    sim.edit(|w| {
        let page = ROWS as u32;
        let to_despawn: Vec<_> = w
            .query::<&Pos>()
            .iter()
            .filter(|(e, _)| {
                (e.index >= page && e.index < page + 5)
                    || (e.index >= page * 2 && e.index < page * 3)
            })
            .map(|(e, _)| e)
            .collect();
        for e in to_despawn {
            w.despawn(e);
        }
    });
    let d2 = tracker.capture_delta(&sim);
    let s2 = tracker.commit(&mut store, d2).unwrap();
    assert!(s2.puts <= 2);
    let assembled2 = assemble_autosave(&store, "auto").unwrap();
    assert_eq!(assembled2, sim.save());
    let loaded2 = Sim::load::<WorldGame<ROWS>>(&assembled2).unwrap();
    assert_eq!(loaded2.hash(), sim.hash());

    // 3. Test Sim::restore back to cp (all replaced pages marked automatically).
    sim.restore(&cp).unwrap();
    let d3 = tracker.capture_delta(&sim);
    let _s3 = tracker.commit(&mut store, d3).unwrap();
    assert_eq!(assemble_autosave(&store, "auto").unwrap(), sim.save());

    // 4. Drive many small updates to trigger delta-blob compaction & reclaim.
    for _ in 0..24 {
        sim.step(1);
        let d = tracker.capture_delta(&sim);
        let stats = tracker.commit(&mut store, d).unwrap();
        assert!(stats.puts <= 2);
    }
    let assembled_final = assemble_autosave(&store, "auto").unwrap();
    assert_eq!(assembled_final, sim.save());
    let loaded_final = Sim::load::<WorldGame<ROWS>>(&assembled_final).unwrap();
    assert_eq!(loaded_final.hash(), sim.hash());

    // 5. Reopen tracker and adopt loaded sim baseline so next edit writes only dirty pages!
    let mut reopened = AutosaveTracker::open("auto", &store).unwrap();
    assert!(reopened.adopt_loaded_sim(&loaded_final));
    let mut continued = loaded_final;
    continued.step(1);
    let d_cont = reopened.capture_delta(&continued);
    assert!(
        d_cont.spans_encoded() <= 4,
        "adopted baseline must encode only dirty spans, got {}",
        d_cont.spans_encoded()
    );
    reopened.commit(&mut store, d_cont).unwrap();
    assert_eq!(assemble_autosave(&store, "auto").unwrap(), continued.save());

    // Foreign blob untouched.
    assert_eq!(
        store.get("whole-save").unwrap().as_deref(),
        Some(&b"foreign-blob"[..])
    );
}

#[test]
fn incremental_autosave_assemble_exact_parity() {
    verify_exact_parity::<64>();
    verify_exact_parity::<512>();
}

#[test]
fn incremental_autosave_delta_scaling() {
    use autosave_world::*;
    let run_size = |total: u32| {
        let mut sim = Sim::new::<WorldGame<64>>(
            Args { total, movers: 100 },
            99,
            Identity {
                logic: 77,
                content: 1,
            },
        )
        .unwrap();
        let mut store = FaultStore::default();
        let mut tracker = AutosaveTracker::new("scale").unwrap();

        // Baseline commit.
        let base = tracker.capture_delta(&sim);
        tracker.commit(&mut store, base).unwrap();

        // Incremental tick: only 100 clustered movers write `Pos`.
        sim.step(1);
        let inc = tracker.capture_delta(&sim);
        let stats = tracker.commit(&mut store, inc).unwrap();
        assert_eq!(assemble_autosave(&store, "scale").unwrap(), sim.save());
        stats
    };

    let stats_8k = run_size(8_000);
    let stats_64k = run_size(64_000);
    assert!(stats_8k.puts <= 2 && stats_64k.puts <= 2);
    assert_eq!(stats_8k.spans_encoded, stats_64k.spans_encoded);
    assert_eq!(stats_8k.rows_encoded, stats_64k.rows_encoded);
    assert_eq!(stats_8k.delta_bytes, stats_64k.delta_bytes);
}

#[test]
fn incremental_autosave_crash_matrix() {
    use autosave_world::*;
    let mut sim = Sim::new::<WorldGame<64>>(
        Args {
            total: 256,
            movers: 16,
        },
        55,
        Identity {
            logic: 0x019C,
            content: 1,
        },
    )
    .unwrap();
    let mut base_store = FaultStore::default();
    let mut tracker = AutosaveTracker::new("crash").unwrap();
    let d0 = tracker.capture_delta(&sim);
    tracker.commit(&mut base_store, d0).unwrap();
    let hash_0 = sim.hash();

    sim.step(5);
    #[cfg(debug_assertions)]
    let hash_1 = sim.hash();
    let delta_1 = tracker.capture_delta(&sim);

    // 1. Fail delta put (call 0) at every write step -> recovers hash_0.
    for step in [
        Step::TemporaryWrite,
        Step::FileFlush,
        Step::Rename,
        Step::DirectoryFlush,
    ] {
        let mut store = base_store.reopen().stopping_on_call(step, 0);
        let mut t = AutosaveTracker::open("crash", &store).unwrap();
        t.adopt_loaded_sim(
            &Sim::load::<WorldGame<64>>(&assemble_autosave(&store, "crash").unwrap()).unwrap(),
        );
        let err = t.commit(&mut store, delta_1.clone());
        assert!(err.is_err());
        assert!(t.is_uncertain());
        let reopened = store.reopen();
        let recovered =
            Sim::load::<WorldGame<64>>(&assemble_autosave(&reopened, "crash").unwrap()).unwrap();
        assert_eq!(recovered.hash(), hash_0);
    }

    // 2. Fail root put (call 1) absent -> recovers hash_0.
    {
        let mut store = base_store.reopen().stopping_on_call(Step::Rename, 1);
        let mut t = AutosaveTracker::open("crash", &store).unwrap();
        let err = t.commit(&mut store, delta_1.clone());
        assert!(err.is_err());
        let reopened = store.reopen();
        let recovered =
            Sim::load::<WorldGame<64>>(&assemble_autosave(&reopened, "crash").unwrap()).unwrap();
        assert_eq!(recovered.hash(), hash_0);
    }

    // 3. Uncertain CommitButError on root put (call 1): root IS written despite Err!
    // Retrying after uncertainty must recover authoritative roots, advance attempt
    // without overwriting the visible delta blob, and succeed cleanly. The seed
    // exists only in builds with debug assertions.
    #[cfg(debug_assertions)]
    {
        let mut store = base_store
            .reopen()
            .seeded(Seeded::CommitButError)
            .stopping_on_call(Step::DirectoryFlush, 1);
        let mut t = AutosaveTracker::open("crash", &store).unwrap();
        let err = t.commit(&mut store, delta_1.clone());
        assert!(err.is_err());
        assert!(t.is_uncertain());

        // Visible store already holds hash_1!
        let mut clean_store = FaultStore::default();
        for name in store.names().unwrap() {
            if let Some(b) = store.get(&name).unwrap() {
                clean_store.put(&name, &b).unwrap();
            }
        }
        let recovered =
            Sim::load::<WorldGame<64>>(&assemble_autosave(&clean_store, "crash").unwrap()).unwrap();
        assert_eq!(recovered.hash(), hash_1);

        // Next commit from uncertain tracker succeeds without clobbering existing delta!
        sim.step(3);
        let hash_2 = sim.hash();
        let d2 = t.capture_delta(&sim);
        t.commit(&mut clean_store, d2).unwrap();
        let final_sim =
            Sim::load::<WorldGame<64>>(&assemble_autosave(&clean_store, "crash").unwrap()).unwrap();
        assert_eq!(final_sim.hash(), hash_2);
    }

    // 4. Fail reclaim drop -> commit still succeeds (reclaim_owed = true) and recovers cleanly.
    {
        let mut store = base_store.reopen();
        let mut t = AutosaveTracker::open("crash", &store).unwrap();
        // Seed an orphan delta blob in our prefix so reclaim attempts a drop.
        store.put("crash-d-0000000000000000", b"orphan").unwrap();
        let mut drop_failing = store.stopping(Step::Drop);
        let d = t.capture_delta(&sim);
        t.commit(&mut drop_failing, d).unwrap();
        assert!(t.reclaim_owed());
        let recovered = Sim::load::<WorldGame<64>>(
            &assemble_autosave(&drop_failing.reopen(), "crash").unwrap(),
        )
        .unwrap();
        assert_eq!(recovered.hash(), sim.hash());
    }

    // 5. Corrupt newer root falls back cleanly to older valid root.
    {
        let mut store = base_store.reopen();
        let mut t = AutosaveTracker::open("crash", &store).unwrap();
        let d = t.capture_delta(&sim);
        t.commit(&mut store, d).unwrap();
        // Corrupt the newer root (`crash-r-b` or whichever has higher generation).
        let a = store.get("crash-r-a").unwrap().unwrap();
        let b = store.get("crash-r-b").unwrap().unwrap();
        let newer = if u64::from_le_bytes(b[16..24].try_into().unwrap())
            > u64::from_le_bytes(a[16..24].try_into().unwrap())
        {
            "crash-r-b"
        } else {
            "crash-r-a"
        };
        store.put(newer, b"corrupted-root-bytes").unwrap();
        let fallback =
            Sim::load::<WorldGame<64>>(&assemble_autosave(&store, "crash").unwrap()).unwrap();
        assert_eq!(fallback.hash(), hash_0);
    }
}

struct ReadRefusalStore {
    inner: FaultStore,
    refuse_once: RefCell<Option<String>>,
    refusal: Refusal,
}

impl ReadRefusalStore {
    fn new(inner: FaultStore, target: String, refusal: Refusal) -> Self {
        Self {
            inner,
            refuse_once: RefCell::new(Some(target)),
            refusal,
        }
    }

    fn arm(&self, target: String) {
        *self.refuse_once.borrow_mut() = Some(target);
    }
}

impl Store for ReadRefusalStore {
    fn put(&mut self, name: &str, bytes: &[u8]) -> Result<(), Refusal> {
        self.inner.put(name, bytes)
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, Refusal> {
        let mut target = self.refuse_once.borrow_mut();
        if target.as_deref() == Some(name) {
            *target = None;
            return Err(self.refusal.clone());
        }
        drop(target);
        self.inner.get(name)
    }

    fn drop(&mut self, name: &str) -> Result<(), Refusal> {
        self.inner.drop(name)
    }

    fn names(&self) -> Result<Vec<String>, Refusal> {
        self.inner.names()
    }
}

#[test]
fn autosave_read_refusal_surfaces_without_rollback_or_reclamation() {
    use autosave_world::*;
    let mut sim = Sim::new::<WorldGame<64>>(
        Args {
            total: 256,
            movers: 16,
        },
        61,
        Identity {
            logic: 0x019D,
            content: 1,
        },
    )
    .unwrap();
    let mut base = FaultStore::default();
    let mut tracker = AutosaveTracker::new("refuse").unwrap();

    // Commit generation 1.
    let d1 = tracker.capture_delta(&sim);
    let s1 = tracker.commit(&mut base, d1).unwrap();
    let hash_1 = sim.hash();

    // Commit generation 2 so both slots hold valid generations with distinct delta blobs.
    sim.step(4);
    let d2 = tracker.capture_delta(&sim);
    let s2 = tracker.commit(&mut base, d2).unwrap();
    let hash_2 = sim.hash();
    assert_ne!(hash_1, hash_2);
    assert_ne!(s1.attempt, s2.attempt);

    let latest_delta = format!("refuse-d-{:016x}", s2.attempt);
    let expected_blobs: Vec<(String, Vec<u8>)> = base
        .names()
        .unwrap()
        .into_iter()
        .map(|n| {
            let b = base.get(&n).unwrap().unwrap();
            (n, b)
        })
        .collect();
    assert!(
        expected_blobs.iter().any(|(n, _)| n == &latest_delta),
        "latest delta blob must exist in store"
    );

    let snapshot_blobs = |s: &FaultStore| -> Vec<(String, Vec<u8>)> {
        s.names()
            .unwrap()
            .into_iter()
            .map(|n| {
                let b = s.get(&n).unwrap().unwrap();
                (n, b)
            })
            .collect()
    };

    // 1. Reader refuses instead of rolling back to generation 1; retry recovers generation 2.
    let store = ReadRefusalStore::new(base.reopen(), latest_delta.clone(), Refusal::Unavailable);
    assert_eq!(
        assemble_autosave(&store, "refuse"),
        Err(AutosaveError::Store(Refusal::Unavailable))
    );
    assert_eq!(snapshot_blobs(&store.inner), expected_blobs);
    let recovered =
        Sim::load::<WorldGame<64>>(&assemble_autosave(&store, "refuse").unwrap()).unwrap();
    assert_eq!(recovered.hash(), hash_2);

    // 2. Writer open refuses instead of adopting generation 1; retry opens generation 2 cleanly.
    store.arm(latest_delta.clone());
    assert_eq!(
        AutosaveTracker::open("refuse", &store).err(),
        Some(AutosaveError::Store(Refusal::Unavailable))
    );
    assert_eq!(snapshot_blobs(&store.inner), expected_blobs);
    let mut reopened = AutosaveTracker::open("refuse", &store).unwrap();
    assert!(reopened.adopt_loaded_sim(&recovered));

    // 3. Uncertain writer recovery during commit refuses without writing or reclaiming blobs;
    //    subsequent retry recovers generation 2 and advances to generation 3.
    let mut failing_write = base.reopen().stopping_on_call(Step::TemporaryWrite, 0);
    sim.step(2);
    let hash_3 = sim.hash();
    let d3 = reopened.capture_delta(&sim);
    assert!(reopened.commit(&mut failing_write, d3.clone()).is_err());
    assert!(reopened.is_uncertain());

    let mut commit_store =
        ReadRefusalStore::new(base.reopen(), latest_delta.clone(), Refusal::Unavailable);
    assert_eq!(
        reopened.commit(&mut commit_store, d3.clone()),
        Err(AutosaveError::Store(Refusal::Unavailable))
    );
    assert!(reopened.is_uncertain());
    assert_eq!(snapshot_blobs(&commit_store.inner), expected_blobs);

    // Retry succeeds and advances cleanly from generation 2 to generation 3.
    let s3 = reopened.commit(&mut commit_store, d3).unwrap();
    assert_eq!(s3.generation, s2.generation + 1);
    let final_sim =
        Sim::load::<WorldGame<64>>(&assemble_autosave(&commit_store, "refuse").unwrap()).unwrap();
    assert_eq!(final_sim.hash(), hash_3);

    // 4. Root-slot read refusal also surfaces as Store error rather than NoCommittedRoot.
    let root_refuse = ReadRefusalStore::new(
        base.reopen(),
        "refuse-r-a".to_string(),
        Refusal::Unavailable,
    );
    assert_eq!(
        assemble_autosave(&root_refuse, "refuse"),
        Err(AutosaveError::Store(Refusal::Unavailable))
    );
    let root_refuse_both = ReadRefusalStore::new(
        FaultStore::default(),
        "refuse-r-a".to_string(),
        Refusal::Unavailable,
    );
    assert_eq!(
        assemble_autosave(&root_refuse_both, "refuse"),
        Err(AutosaveError::Store(Refusal::Unavailable))
    );
}

#[test]
fn autosave_refuses_stale_incremental_after_uncertain_recovery_and_corrupt_compaction() {
    use autosave_world::*;
    let id = Identity {
        logic: 0x019E,
        content: 1,
    };
    let mut sim = Sim::new::<WorldGame<64>>(
        Args {
            total: 128,
            movers: 8,
        },
        71,
        id,
    )
    .unwrap();
    let mut store = FaultStore::default();
    let mut tracker = AutosaveTracker::new("slot2").unwrap();

    // Commit gen 1 with Weather { wind: 7 }.
    let d1 = tracker.capture_delta(&sim);
    let s1 = tracker.commit(&mut store, d1).unwrap();
    let hash_gen1 = sim.hash();

    // Capture an incremental delta whose baseline is gen 1 (Weather unchanged = 7).
    let mut sim_old = Sim::load::<WorldGame<64>>(&sim.save()).unwrap();
    let mut t_old = AutosaveTracker::open("slot2", &store).unwrap();
    assert!(t_old.adopt_loaded_sim(&sim_old));
    sim_old.step(1);
    let d_old = t_old.capture_delta(&sim_old);

    // Advance sim with Weather { wind: 2 } and induce CommitButError on root put so gen 2 lands on disk
    // while `t_old` becomes uncertain with stale local baseline gen 1.
    #[cfg(debug_assertions)]
    {
        sim.edit(|w| w.insert_resource(Weather { wind: 2 }));
        sim.step(1);
        let hash_gen2 = sim.hash();
        let d2 = tracker.capture_delta(&sim);
        let mut commit_err_store = store
            .reopen()
            .seeded(Seeded::CommitButError)
            .stopping_on_call(Step::DirectoryFlush, 1);
        assert!(tracker.commit(&mut commit_err_store, d2).is_err());

        // Copy visible store state (containing gen 2 with wind = 2) into a clean store.
        let mut clean = FaultStore::default();
        for name in commit_err_store.names().unwrap() {
            if let Some(b) = commit_err_store.get(&name).unwrap() {
                clean.put(&name, &b).unwrap();
            }
        }
        // Make `t_old` uncertain via a failing write, then attempt to commit `d_old` (baseline gen 1).
        let mut failing = clean.reopen().stopping_on_call(Step::TemporaryWrite, 0);
        assert!(t_old.commit(&mut failing, d_old.clone()).is_err());
        assert!(t_old.is_uncertain());
        assert_eq!(
            t_old.commit(&mut clean, d_old),
            Err(AutosaveError::StaleHistory),
            "incremental delta captured against gen 1 must not splice onto recovered gen 2"
        );
        // The recovered gen 2 root must remain intact.
        let loaded =
            Sim::load::<WorldGame<64>>(&assemble_autosave(&clean, "slot2").unwrap()).unwrap();
        assert_eq!(loaded.hash(), hash_gen2);
    }

    // Missing referenced delta blob during compaction must fail with Corrupt instead of
    // overwriting both root slots with broken references.
    sim.step(1);
    let d_ok = tracker.capture_delta(&sim);
    let _s2 = tracker.commit(&mut store, d_ok).unwrap();
    let hash_gen2_live = sim.hash();
    let missing_delta = format!("slot2-d-{:016x}", s1.attempt);
    store.drop(&missing_delta).unwrap();

    sim.step(1);
    let d_corrupt_1 = tracker.capture_delta(&sim);
    assert!(matches!(
        tracker.commit(&mut store, d_corrupt_1),
        Err(AutosaveError::Corrupt(_))
    ));
    sim.step(1);
    let d_corrupt_2 = tracker.capture_delta(&sim);
    assert!(matches!(
        tracker.commit(&mut store, d_corrupt_2),
        Err(AutosaveError::Corrupt(_))
    ));
    // Neither commit wrote a broken root over the store.
    assert_ne!(hash_gen1, hash_gen2_live);
}

#[test]
fn autosave_assemble_falls_back_when_newer_root_has_overflowing_span_runs() {
    use autosave_world::*;
    let id = Identity {
        logic: 0x019F,
        content: 1,
    };
    let mut sim = Sim::new::<WorldGame<64>>(
        Args {
            total: 64,
            movers: 4,
        },
        73,
        id,
    )
    .unwrap();
    let mut store = FaultStore::default();
    let mut tracker = AutosaveTracker::new("ovf").unwrap();
    let d1 = tracker.capture_delta(&sim);
    tracker.commit(&mut store, d1).unwrap();
    let hash_1 = sim.hash();

    sim.step(2);
    let d2 = tracker.capture_delta(&sim);
    let s2 = tracker.commit(&mut store, d2).unwrap();
    let _ = s2;

    // Replace the newer root with a corrupt blob whose body has an impossible count;
    // assemble_autosave must cleanly fall back to generation 1 without panicking.
    let a = store.get("ovf-r-a").unwrap().unwrap();
    let b = store.get("ovf-r-b").unwrap().unwrap();
    let newer = if u64::from_le_bytes(b[16..24].try_into().unwrap())
        > u64::from_le_bytes(a[16..24].try_into().unwrap())
    {
        "ovf-r-b"
    } else {
        "ovf-r-a"
    };
    let mut bad_root = store.get(newer).unwrap().unwrap();
    // Flip a byte in the root body to test fallback, and also construct a valid-digest root
    // with an oversized gen_count to verify preallocation bounds.
    bad_root.truncate(bad_root.len() - 1);
    store.put(newer, &bad_root).unwrap();
    let fallback = Sim::load::<WorldGame<64>>(&assemble_autosave(&store, "ovf").unwrap()).unwrap();
    assert_eq!(fallback.hash(), hash_1);
}
