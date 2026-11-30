use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{bytecode::*, *};
use exact_plan::Value;

#[derive(Default)]
struct Door(Vec<(RequestId, u32, Vec<HostArg>)>);
impl Host for Door {
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        self.0.push((id, op, args))
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

use exact_js_vm_fixtures::sparse;
use sha2::{Digest, Sha256};
use Op::*;

fn body(name: &str, regs: u32, code: &[(Op, &[u32])]) -> Function {
    let mut f = Function::new(name, regs);
    for &(op, args) in code {
        f.emit(op, args);
    }
    f
}
fn load(p: BytecodeArtifact, limits: Limits) -> Realm {
    let mut r = Realm::with_builtins(
        limits,
        SessionInputs::default(),
        &exact_js_typed_arrays::TypedArrays,
    );
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    r
}
fn call(
    r: &mut Realm,
    name: &str,
    args: &[f64],
    shape: &Shape,
    host: &mut dyn Host,
) -> Result<Value, Failure> {
    let args = args.iter().map(|n| Value::Number(*n)).collect::<Vec<_>>();
    match r.start_call(name, &args, &vec![Shape::Number; args.len()], shape, host) {
        CallOutcome::Settled(result) => result,
        other => panic!("{other:?}"),
    }
}
fn image(r: &Realm) -> EncodedSnapshot {
    Realm::encode_snapshot(&r.snapshot().unwrap())
}

struct BufferDoor(BufferHandle);
impl Host for BufferDoor {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected post")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Ok(HostValue::Buffer(self.0))
    }
}
#[test]
fn seeded_host_buffer_raw_bytes_charge_transfer_and_detach() {
    let init = body(
        "init",
        3,
        &[
            (CallBuiltin, &[0, 0, 0, 0]),
            (StoreGlobal, &[0, 0]),
            (NewUint8Array, &[1, 0]),
            (StoreGlobal, &[1, 1]),
            (LoadInt, &[2, 0]),
            (DataViewGetF64, &[0, 0, 2]),
            (StrictEq, &[0, 0, 0]),
            (Return, &[0]),
        ],
    );
    let set = body(
        "set",
        3,
        &[
            (LoadGlobal, &[2, 1]),
            (TypedArraySet, &[2, 0, 1]),
            (Return, &[1]),
        ],
    );
    let get = body(
        "get",
        3,
        &[
            (LoadGlobal, &[2, 1]),
            (TypedArrayGet, &[1, 2, 0]),
            (Return, &[1]),
        ],
    );
    let float = body(
        "float",
        2,
        &[
            (LoadGlobal, &[1, 0]),
            (DataViewGetF64, &[0, 1, 0]),
            (Return, &[0]),
        ],
    );
    let mut p = BytecodeArtifact::new(vec![init, set, get, float]);
    p.globals = 2;
    p.required_units |= BuiltinUnit::TypedArrays as u32;
    let mut r = load(p, Limits::default());
    let mut raw = vec![0; 9000];
    raw[..8].copy_from_slice(&0x7ffa_0000_0000_0042u64.to_le_bytes());
    let raw: HostBuffer = raw.into();
    let h = r.share_buffer(raw.clone()).unwrap();
    let mut door = BufferDoor(h);
    assert_eq!(
        call(&mut r, "init", &[], &Shape::Bool, &mut door),
        Ok(Value::Bool(false))
    );
    let s = r.snapshot().unwrap();
    let mut fork = Realm::fork(&s).unwrap();
    let mut decoded = r
        .restore_in_session(&Realm::encode_snapshot(&s), Limits::default(), None)
        .unwrap();
    let before = r.charged_bytes();
    for realm in [&mut r, &mut fork, &mut decoded] {
        assert_eq!(
            call(realm, "get", &[0.], &Shape::Number, &mut door),
            Ok(Value::Number(66.))
        );
        call(realm, "set", &[0., 17.], &Shape::Number, &mut door).unwrap();
        assert_eq!(realm.charged_bytes(), before);
    }
    assert_eq!(image(&r).bytes, image(&decoded).bytes);
    assert_eq!(raw[0], 66);
    r.detach(h).unwrap();
    assert_eq!(
        call(&mut r, "get", &[0.], &Shape::Unit, &mut door),
        Ok(Value::Unit)
    );
    assert_eq!(
        call(&mut r, "set", &[0., 99.], &Shape::Number, &mut door),
        Ok(Value::Number(99.))
    );
    assert_eq!(
        call(&mut r, "get", &[0.], &Shape::Unit, &mut door),
        Ok(Value::Unit)
    );
    assert!(
        matches!(call(&mut r,"float",&[0.],&Shape::Number,&mut door),Err(Failure::Thrown(s)) if s.contains("TypeError"))
    );
    assert_eq!(
        call(&mut fork, "get", &[0.], &Shape::Number, &mut door),
        Ok(Value::Number(17.))
    );
}

#[test]
fn seeded_sparse_pages_keep_their_committed_charge() {
    let limits = Limits {
        heap_bytes: 64 << 20,
        call_fuel: 100_000_000,
        ..Default::default()
    };
    let pages = 32;
    let mut r = load(sparse(pages), limits);
    let mut door = Door::default();
    for class in ["fill96", "fill128"] {
        call(&mut r, class, &[], &Shape::Unit, &mut door).unwrap();
    }
    let pinned = 2 * pages as usize * 16384;
    let attempt = limits.heap_bytes - r.charged_bytes() + pinned / 2;
    let mut control = Realm::fork(&r.snapshot().unwrap()).unwrap();
    call(&mut control, "clear", &[], &Shape::Unit, &mut door).unwrap();
    assert_eq!(
        call(
            &mut control,
            "buffer",
            &[attempt as f64],
            &Shape::Number,
            &mut door
        ),
        Ok(Value::Number(attempt as f64))
    );
    assert_eq!(
        call(
            &mut r,
            "buffer",
            &[attempt as f64],
            &Shape::Number,
            &mut door
        ),
        Err(Failure::Limit(LimitKind::Heap))
    );
    assert!(r.charged_bytes() >= pinned && r.charged_bytes() <= limits.heap_bytes);
}

#[test]
fn seeded_ephemeron_fixpoint_and_ordered_cleanup_replay() {
    let init = body(
        "init",
        10,
        &[
            (NewObject, &[0, 0]),
            (NewObject, &[1, 0]),
            (NewObject, &[2, 0]),
            (NewWeakMap, &[3]),
            (NewWeakMap, &[4]),
            (WeakMapSet, &[4, 1, 2]),
            (WeakMapSet, &[3, 0, 1]),
            (NewWeakRef, &[5, 2]),
            (NewClosure, &[6, 1, 0, 0]),
            (NewFinalizationRegistry, &[7, 6]),
            (LoadInt, &[8, 17]),
            (FinalizationRegister, &[7, 2, 8]),
            (LoadInt, &[8, 23]),
            (FinalizationRegister, &[7, 1, 8]),
            (StoreGlobal, &[0, 0]),
            (StoreGlobal, &[1, 3]),
            (StoreGlobal, &[7, 4]),
            (StoreGlobal, &[8, 5]),
            (StoreGlobal, &[9, 7]),
            (LoadConst, &[8, 0]),
            (StoreGlobal, &[5, 8]),
            (LoadNull, &[9]),
            (Return, &[9]),
        ],
    );
    let cleanup = body("", 3, &[(HostCall, &[2, 44, 1, 1]), (Return, &[0])]);
    let observe = body(
        "observe",
        2,
        &[
            (LoadGlobal, &[0, 8]),
            (WeakRefDeref, &[0, 0]),
            (TypeOf, &[1, 0]),
            (Return, &[1]),
        ],
    );
    let drop_key = body(
        "drop",
        1,
        &[(LoadNull, &[0]), (StoreGlobal, &[0, 0]), (Return, &[0])],
    );
    let pressure = body(
        "pressure",
        3,
        &[
            (LoadInt, &[0, 280000]),
            (NewArrayBuffer, &[1, 0]),
            (LoadGlobal, &[1, 5]),
            (StrLen, &[2, 1]),
            (Return, &[2]),
        ],
    );
    let pin = body(
        "pin",
        1,
        &[
            (LoadGlobal, &[0, 8]),
            (WeakRefDeref, &[0, 0]),
            (StoreGlobal, &[6, 0]),
            (LoadNull, &[0]),
            (Return, &[0]),
        ],
    );
    let unpin = body("unpin", 1, &[(StoreGlobal, &[6, 0]), (Return, &[0])]);
    let mut p = BytecodeArtifact::new(vec![init, cleanup, observe, drop_key, pressure, pin, unpin]);
    p.globals = 10;
    p.required_units |= BuiltinUnit::TypedArrays as u32 | BuiltinUnit::WeakRef as u32;
    p.constants
        .push(Constant::String("😀".repeat(100).into_bytes()));
    let limits = Limits {
        heap_bytes: 350000,
        call_fuel: 281000,
        task_fuel: 100,
        ..Default::default()
    };
    let mut r = load(p, limits);
    let mut host = Door::default();
    call(&mut r, "init", &[], &Shape::Unit, &mut host).unwrap();
    assert_eq!(
        call(&mut r, "pressure", &[], &Shape::Number, &mut host),
        Ok(Value::Number(200.))
    );
    assert_eq!(
        call(&mut r, "observe", &[], &Shape::String, &mut host),
        Ok(Value::str("object"))
    );
    assert!(r.step_task(&mut host).posted.is_empty());
    assert!(host.0.is_empty());
    let mut separate = Realm::fork(&r.snapshot().unwrap()).unwrap();
    let mut batches = Door::default();
    for (name, shape) in [
        ("pin", Shape::Unit),
        ("drop", Shape::Unit),
        ("pressure", Shape::Number),
        ("unpin", Shape::Unit),
        ("pressure", Shape::Number),
    ] {
        call(&mut separate, name, &[], &shape, &mut batches).unwrap();
    }
    for expected in [23., 17.] {
        let turn = separate.step_task(&mut batches);
        assert_eq!(turn.posted.len(), 1);
        assert_eq!(batches.0.last().unwrap().2, [HostArg::Number(expected)]);
    }
    call(&mut r, "drop", &[], &Shape::Unit, &mut host).unwrap();
    let s = r.snapshot().unwrap();
    let mut f = Realm::fork(&s).unwrap();
    let mut d = r
        .restore_in_session(&Realm::encode_snapshot(&s), limits, None)
        .unwrap();
    let mut observations = vec![];
    for realm in [&mut r, &mut f, &mut d] {
        let mut host = Door::default();
        call(realm, "pressure", &[], &Shape::Number, &mut host).unwrap();
        assert_eq!(
            call(realm, "observe", &[], &Shape::String, &mut host),
            Ok(Value::str("undefined"))
        );
        let queued = image(realm);
        let mut replay = realm.restore_in_session(&queued, limits, None).unwrap();
        for live in [realm, &mut replay] {
            let mut host = Door::default();
            let turn = live.step_task(&mut host);
            assert_eq!(turn.failed, None);
            assert_eq!(turn.posted, vec![RequestId(1), RequestId(2)]);
            assert_eq!(
                host.0.iter().map(|e| e.2.clone()).collect::<Vec<_>>(),
                vec![vec![HostArg::Number(17.)], vec![HostArg::Number(23.)]]
            );
            assert!(live.step_task(&mut host).posted.is_empty());
            observations.push((live.charged_bytes(), live.fuel_spent(), image(live).bytes));
        }
    }
    assert!(observations.windows(2).all(|pair| pair[0] == pair[1]));
    let expected_digest =
        if cfg!(debug_assertions) && std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
            "d682c769f57c80aee583b802d41f0579228351bc5f92e39486ffb7a5dd50d4f0"
        } else {
            "29e909604e2483e6e6f90420ccd3f6b60abf93987c54161b9451d79cefa132d6"
        };
    assert_eq!(
        format!("{:x}", Sha256::digest(&observations[0].2)),
        expected_digest
    );
}

#[test]
fn seeded_large_record_holder_charges_each_live_version() {
    let limits = Limits {
        heap_bytes: 27000,
        // One copy of the 8 KiB record and the tables one holder clones.
        snapshot_holder_bytes: 12288,
        ..Default::default()
    };
    let set = body(
        "write",
        3,
        &[
            (CallBuiltin, &[1, 0, 0, 0]),
            (NewUint8Array, &[1, 1]),
            (LoadInt, &[2, 0]),
            (TypedArraySet, &[1, 2, 0]),
            (Return, &[0]),
        ],
    );
    let mut p = BytecodeArtifact::new(vec![set]);
    p.required_units |= BuiltinUnit::TypedArrays as u32;
    let mut r = load(p, limits);
    let original: HostBuffer = vec![42; 8192].into();
    let h = r.share_buffer(original.clone()).unwrap();
    let mut door = BufferDoor(h);
    let snapshot = r.snapshot().unwrap();
    assert!(matches!(Realm::fork(&snapshot), Err(e) if e.code == "SnapshotBudget"));
    assert!(matches!(r.snapshot(), Err(e) if e.code == "SnapshotBudget"));
    drop(snapshot);
    let snapshot = r.snapshot().unwrap();
    call(&mut r, "write", &[2.], &Shape::Number, &mut door).unwrap();
    assert!(!r.is_retired());
    drop(snapshot);
    assert_eq!(original[0], 42);
    assert_eq!(
        r.share_buffer(vec![0; limits.heap_bytes].into()),
        Err(Failure::Limit(LimitKind::Heap))
    );
    assert!(r.is_retired());
    assert!(r.charged_bytes() <= limits.heap_bytes);
}
