//! Near the heap limit, adding a field that fits its record's slot needs no
//! larger record: from fuel schedule 6 it is tried before any reservation.
use super::*;
use heap::Payload;

fn realm() -> Realm {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
    let mut f = Function::new("noop", 1);
    f.emit(Op::Return, &[0]);
    let p = BytecodeArtifact::new(vec![f]);
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    r
}

/// Adds a first field to an empty object whose slot has room for it, with
/// the limit set below what a larger record would need.
fn add_at_the_limit(seed: bool) -> Run<()> {
    let mut r = realm();
    #[cfg(not(debug_assertions))]
    assert!(!seed);
    #[cfg(debug_assertions)]
    if seed {
        r.seed(counts::Seed::ReserveBeforeFit);
    }
    let obj = r.empty_object()?;
    r.root(obj)?;
    let key = r.text(b"a")?;
    r.root(key)?;
    let len = r.state.heap.bytes(obj)?.len() + 16;
    assert!(len <= heap::CLASSES[1] && r.state.heap.capacity(obj)? >= len - 8);
    // Fill the larger record's size class until it would need a new page.
    let words = vec![V::UNDEFINED; len / 8];
    while r.state.heap.additional(len, false, Some(obj)) == 0 {
        let v = r.state.heap.put(K::Array, Payload::Words(&words), None)?;
        r.root(v)?;
    }
    let additional = r.state.heap.additional(len, false, Some(obj));
    r.state.limits.heap_bytes = r.charged() + additional / 2;
    r.store_property(obj, key, V::int(1))?;
    assert_eq!(r.field_count(obj)?, 1);
    Ok(())
}

#[test]
fn seeded_a_field_that_fits_is_added_at_the_limit() {
    assert_eq!(add_at_the_limit(false), Ok(()));
    #[cfg(debug_assertions)]
    assert_eq!(add_at_the_limit(true), Err(heap::oom()));
}

#[test]
fn module_free_images_preserve_their_heap_schedule() {
    use sha2::{Digest, Sha256};
    let fresh = Realm::new(Default::default(), Default::default());
    let image = Realm::encode_snapshot(&fresh.snapshot().unwrap());
    assert_eq!(
        u32::from_le_bytes(image.bytes[4..8].try_into().unwrap()),
        21
    );
    let restored = Realm::from_checkpoint(&image, Default::default()).unwrap();
    assert!(restored.state.heap.releases_slots);

    let mut bytes = image.bytes;
    bytes[4..8].copy_from_slice(&16u32.to_le_bytes());
    bytes.drain(12..20);
    let earlier = EncodedSnapshot {
        digest: Sha256::digest(&bytes).into(),
        bytes,
    };
    let restored = Realm::from_checkpoint(&earlier, Default::default()).unwrap();
    assert!(!restored.state.heap.releases_slots);
    assert_eq!(restored.fuel_version(), 5);
}

#[test]
fn string_cache_storage_is_admitted_before_the_first_lookup() {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};
    let mut f = Function::new("one", 1);
    f.emit(Op::LoadConst, &[0, 1023]);
    f.emit(Op::Return, &[0]);
    let mut p = BytecodeArtifact::new(vec![f]);
    p.constants = (0..1024)
        .map(|i| Constant::String(format!("v{i}").into()))
        .collect();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm
        .load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    assert_eq!(realm.constant_strings.len(), p.constants.len());
    let before = realm.constant_strings.capacity();
    realm.constant_string(1023, b"v1023").unwrap();
    assert_eq!(realm.constant_strings.capacity(), before);
}

#[test]
fn name_index_storage_fits_the_occupied_slot_charge() {
    use std::mem::size_of;
    let entry = size_of::<Option<heap::Entry>>();
    let free_id = size_of::<u32>();
    let free_slot = size_of::<(u32, u16)>();
    let bookkeeping = entry + free_id + free_slot;
    eprintln!(
        "handle row {entry}, free id {free_id}, free page slot {free_slot}: {bookkeeping} bytes"
    );
    assert!(bookkeeping + size_of::<(u64, V)>() <= heap::SLOT);
    let mut realm = realm();
    for i in 0..2048 {
        realm.name_string(format!("name{i}").as_bytes()).unwrap();
        assert!(realm.names.capacity() <= realm.state.heap.live.iter().sum::<usize>());
    }
    realm.collect_with_reserve(&[], None, 32).unwrap();
    assert_eq!(realm.names.capacity(), 0);
}

#[test]
fn colliding_engine_names_pay_for_each_lookup_and_allocation() {
    let names = [
        b"8NBXZZxJBBzrPZTZNBX@X@BlLVNBBBlLBlLVNBz^N",
        b",VT@BBBlXT@BBBBBBlLzJVvJBBVTZ@BXTNBBXTNBB",
    ];
    assert_ne!(names[0], names[1]);
    assert_eq!(strings::name_hash(names[0]), strings::name_hash(names[1]));
    for n in [8, 64] {
        let mut r = realm();
        // This count is for one cache generation between collections.
        #[cfg(debug_assertions)]
        {
            r.gc_stress = false;
        }
        let before = r.fuel_spent();
        for i in 0..n {
            let name = names[i % 2];
            let value = r.name_string(name).unwrap();
            assert_eq!(r.state.heap.record_bytes(value, K::String).unwrap(), name);
        }
        // Below the first collection every allocation still has its own handle.
        eprintln!(
            "{n} alternating names: {} allocations, {} fuel",
            r.state.heap.entries.len(),
            r.fuel_spent() - before
        );
        assert_eq!(r.state.heap.entries.len(), n);
        assert_eq!(r.fuel_spent() - before, (n * names[0].len()) as u64);
        assert!(r.charged_bytes() >= n * (heap::SLOT + 64));
        let charge = r.charged_bytes();
        r.name_string(names[1]).unwrap();
        assert_eq!(r.state.heap.entries.len(), n);
        assert_eq!(r.charged_bytes(), charge);
        assert_eq!(r.fuel_spent() - before, ((n + 1) * names[0].len()) as u64);
        r.remaining = names[0].len() as u64 - 1;
        assert_eq!(
            r.name_string(names[0]),
            Err(Failure::Limit(LimitKind::Fuel))
        );
        assert_eq!(r.state.heap.entries.len(), n);
    }
    let mut r = realm();
    let first = r.name_string(names[0]).unwrap();
    r.root(first).unwrap();
    r.state.limits.heap_bytes = r.charged_bytes();
    assert_eq!(r.name_string(names[1]), Err(heap::oom()));
    assert_eq!(
        r.state.heap.record_bytes(first, K::String).unwrap(),
        names[0]
    );
}

#[test]
fn sparse_holders_reserve_each_vacant_slot_before_cloning() {
    for n in [512, 4096] {
        let mut r = realm();
        let mut last = V::UNDEFINED;
        for _ in 0..n {
            last = r
                .state
                .heap
                .put(K::Array, heap::Payload::Words(&[]), None)
                .unwrap();
        }
        r.collect_with_reserve(&[last], None, 32).unwrap();
        let heap = &r.state.heap;
        assert_eq!(heap.entries.len(), n);
        assert_eq!(heap.slot_charge(), heap::SLOT + (n - 1) * heap::VACANT_SLOT);
        let bytes = r.state.charge();
        let budget = Rc::get_mut(&mut r.state.heap.budget).unwrap();
        budget.limit = bytes - (n - 1) * heap::VACANT_SLOT;
        assert!(matches!(r.snapshot(), Err(e) if e.code == "SnapshotBudget"));
        Rc::get_mut(&mut r.state.heap.budget).unwrap().limit = 2 * bytes;
        let snapshot = r.snapshot().unwrap();
        assert_eq!(snapshot.holder_bytes(), bytes);
        let before = Realm::encode_snapshot(&snapshot);
        let fork = Realm::fork(&snapshot).unwrap();
        assert!(matches!(r.snapshot(), Err(e) if e.code == "SnapshotBudget"));
        assert!(matches!(Realm::fork(&snapshot), Err(e) if e.code == "SnapshotBudget"));
        drop(fork);
        let retry = r.snapshot().unwrap();
        assert_eq!(retry.holder_bytes(), bytes);
        assert_eq!(Realm::encode_snapshot(&retry).bytes, before.bytes);
    }
}

fn legacy_realm(hex: &str) -> Realm {
    let hex: String = hex.split_whitespace().collect();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let (digest, bytes) = bytes.split_at(32);
    let image = EncodedSnapshot {
        digest: digest.try_into().unwrap(),
        bytes: bytes.into(),
    };
    Realm::from_checkpoint(&image, Default::default()).unwrap()
}

pub(super) fn legacy_midrun() -> Realm {
    legacy_realm(include_str!(
        "../../conformance/tests/images/schedule-5-midrun.hex"
    ))
}

#[test]
fn a_collecting_first_load_matches_the_fresh_realms_checkpoint() {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, Op};
    let mut f = Function::new("noop", 1);
    f.emit(Op::Return, &[0]);
    let mut program = BytecodeArtifact::new(vec![f]);
    program
        .constants
        .push(Constant::String(vec![b'k'; 300_000]));
    program.shapes.push(vec![0]);
    let code = Realm::verify_bytecode(&program.encode()).unwrap();
    let restored = legacy_realm(include_str!(
        "../../conformance/tests/images/before-module.hex"
    ));
    let fresh = Realm::new(restored.state.limits, Default::default());
    let read = |mut r: Realm| {
        let threshold = r.state.threshold;
        r.load(code.clone()).unwrap();
        assert!(r.state.threshold > threshold);
        let digest = Realm::encode_snapshot(&r.snapshot().unwrap()).digest;
        (
            r.fuel_spent(),
            r.charged_bytes(),
            r.state.heap.entries.len(),
            r.state.threshold,
            digest,
        )
    };
    let (fresh, restored) = (read(fresh), read(restored));
    eprintln!("collecting first load: fresh {fresh:?}, restored {restored:?}");
    assert_eq!(fresh, restored);
}

#[test]
fn the_empty_schedule_five_image_reaches_its_writers_first_checkpoint() {
    struct Quiet;
    impl Host for Quiet {
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected post")
        }
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected synchronous operation")
        }
    }
    let mut empty = legacy_realm(include_str!(
        "../../conformance/tests/images/before-module.hex"
    ));
    // Reproduce the writer's collection schedule even in the forced-collection suite.
    #[cfg(debug_assertions)]
    {
        empty.gc_stress = false;
    }
    let midrun = legacy_midrun();
    // Reuse the exact bytecode verified inside the writer's first checkpoint.
    empty.load(midrun.state.program.clone().unwrap()).unwrap();
    let result = empty.start_call("step", &[], &[], &Shape::String, &mut Quiet);
    assert_eq!(result, CallOutcome::Settled(Ok(Value::str("3440|40|40"))));
    assert_eq!(
        (empty.fuel_spent(), empty.charged_bytes()),
        (47_212, 465_304)
    );
    assert_eq!(
        Realm::encode_snapshot(&empty.snapshot().unwrap()).bytes,
        Realm::encode_snapshot(&midrun.snapshot().unwrap()).bytes
    );
    for (fuel, charge) in [
        (641_451, 2_553_480),
        (1_235_687, 4_215_384),
        (1_829_903, 7_984_024),
    ] {
        assert!(matches!(
            empty.start_call("step", &[], &[], &Shape::String, &mut Quiet),
            CallOutcome::Settled(Ok(_))
        ));
        assert_eq!((empty.fuel_spent(), empty.charged_bytes()), (fuel, charge));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_record_and_inline_reads_use_one_handle_lookup() {
    use counts::Seed;
    for n in [64, 512] {
        for site in [Seed::RecordWord, Seed::InlineSlot, Seed::PropertyKind] {
            for mutation in [None, Some(site)] {
                let mut realm = realm();
                let object = realm.empty_object().unwrap();
                realm.root(object).unwrap();
                let key = realm.text(b"field").unwrap();
                realm.root(key).unwrap();
                realm.store_property(object, key, V::int(19)).unwrap();
                if let Some(seed) = mutation {
                    realm.seed(seed);
                }
                realm.reset_counts();
                let start = std::time::Instant::now();
                for _ in 0..n {
                    match site {
                        Seed::RecordWord => {
                            assert_eq!(realm.word(object, K::Object, 1).unwrap(), V::int(19))
                        }
                        Seed::InlineSlot => {
                            assert_eq!(realm.slot_value(object, 2).unwrap(), V::int(19))
                        }
                        Seed::PropertyKind => assert_eq!(
                            realm
                                .property(object, seam::Key::Name(b"field"))
                                .unwrap()
                                .unwrap()
                                .1,
                            V::int(19)
                        ),
                        _ => unreachable!(),
                    }
                }
                let visits = realm.counts().handle_lookups.get();
                let bound = n * if site == Seed::PropertyKind { 2 } else { 1 };
                eprintln!(
                    "{site:?} {mutation:?} {n}: {visits} in {:?}",
                    start.elapsed()
                );
                assert_eq!(visits, bound + if mutation.is_some() { n } else { 0 });
            }
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_frame_metadata_is_borrowed() {
    for n in [64, 512] {
        for seeded in [false, true] {
            let mut realm = realm();
            if seeded {
                realm.seed(counts::Seed::FrameProgram);
            }
            realm.reset_counts();
            let start = std::time::Instant::now();
            for _ in 0..n {
                realm.frame(0, V::UNDEFINED, &[], 0).unwrap();
            }
            let clones = realm.counts().program_clones.get();
            eprintln!(
                "frames {n} seeded={seeded}: {clones} program clones in {:?}",
                start.elapsed()
            );
            assert_eq!(clones, if seeded { 2 * n } else { 0 });
        }
    }
}
