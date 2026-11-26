use exact_js_value::Shape;
use exact_js_vm::{JsValue, Realm};
use exact_js_vm_api::{bytecode::*, *};
use exact_plan::Value;

#[derive(Default)]
struct Door(Vec<(RequestId, u32, Vec<HostArg>)>);
impl Host for Door {
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        self.0.push((id, op, args))
    }
}

#[test]
fn seeded_nan_payloads_never_become_handles() {
    for raw in [
        0x7ff0_0000_0000_0001,
        0xffff_ffff_ffff_ffff,
        0x7ffa_0000_0000_0001,
    ] {
        assert_eq!(
            JsValue::number(f64::from_bits(raw)).bits(),
            0x7ff8_0000_0000_0000
        );
    }
    assert_eq!(JsValue::number(-0.0).bits(), (-0.0f64).to_bits());
}

#[test]
fn seeded_reverse_delivery_preserves_identity_and_posts_once() {
    let mut door = Door::default();
    let mut realm = Realm::new(Limits::default(), SessionInputs::default());
    let mut code = Function::new("fetch", 2);
    code.emit(Op::HostCall, &[1, 17, 0, 1]);
    code.emit(Op::Return, &[1]);
    let program = BytecodeArtifact::new(vec![code]);
    realm
        .load(Realm::verify_bytecode(&program.encode()).unwrap())
        .unwrap();
    let mut calls = Vec::new();
    for n in [1., 2.] {
        let call = realm.start_call(
            "fetch",
            &[Value::Number(n)],
            &[Shape::Number],
            &Shape::Number,
            &mut door,
        );
        let CallOutcome::Pending(id) = call else {
            panic!("{call:?}")
        };
        calls.push(id);
    }
    let snap = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snap).unwrap();
    let encoded = Realm::encode_snapshot(&snap);
    let mut decoded = realm
        .restore_in_session(&encoded, Limits::default(), None)
        .unwrap();
    assert!(decoded.generation() > fork.generation());
    assert_ne!(fork.generation(), realm.generation());
    for (r, order) in [
        (&mut realm, [0, 1]),
        (&mut fork, [1, 0]),
        (&mut decoded, [1, 0]),
    ] {
        for i in order {
            let request = door.0[i].0;
            let completion = Completion::Ok(HostValue::Number(20. + i as f64));
            let out = r.deliver(r.generation(), request, completion.clone(), &mut door);
            assert_eq!(
                out.settled,
                vec![(calls[i], Ok(Value::Number(20. + i as f64)))]
            );
            assert!(r
                .deliver(r.generation(), request, completion, &mut door)
                .failed
                .is_some());
        }
    }
    assert_eq!(door.0.len(), 2);
}

mod common;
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
    let mut r = Realm::new(limits, SessionInputs::default());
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

#[test]
fn seeded_cell_record_jobs_and_index_survive_independent_writes() {
    let mut setup = body(
        "setup",
        5,
        &[
            (LoadInt, &[0, 3]),
            (NewCell, &[0, 0]),
            (NewClosure, &[1, 1, 0, 1]),
            (StoreGlobal, &[0, 1]),
            (NewObject, &[2, 1]),
            (SetProp, &[2, 0, 0, 0]),
            (StoreGlobal, &[1, 2]),
            (LoadConst, &[3, 1]),
            (StoreGlobal, &[2, 3]),
            (QueueMicrotask, &[1]),
            (LoadNull, &[4]),
            (Return, &[4]),
        ],
    );
    setup.sites = 1;
    let mut inc = body(
        "",
        4,
        &[
            (LoadUpvalue, &[1, 0]),
            (LoadCell, &[2, 1]),
            (LoadInt, &[3, 1]),
            (Add, &[2, 2, 3]),
            (StoreCell, &[1, 2]),
            (Return, &[2]),
        ],
    );
    inc.upvalues = 1;
    let mut write = body(
        "write",
        4,
        &[
            (LoadGlobal, &[1, 1]),
            (GetProp, &[2, 1, 0, 0]),
            (StoreCell, &[2, 0]),
            (SetProp, &[1, 2, 0, 1]),
            (LoadGlobal, &[3, 0]),
            (Call, &[2, 3, 0, 0]),
            (Return, &[2]),
        ],
    );
    write.sites = 2;
    let mut read = body(
        "read",
        4,
        &[
            (LoadGlobal, &[1, 1]),
            (GetProp, &[2, 1, 0, 0]),
            (LoadCell, &[2, 2]),
            (Return, &[2]),
        ],
    );
    read.sites = 1;
    let slice = body(
        "slice",
        4,
        &[
            (LoadGlobal, &[2, 2]),
            (StrSlice, &[3, 2, 0, 1]),
            (Return, &[3]),
        ],
    );
    let unit = body(
        "unit",
        3,
        &[
            (LoadGlobal, &[1, 2]),
            (StrCharCodeAt, &[2, 1, 0]),
            (Return, &[2]),
        ],
    );
    let mut p = BytecodeArtifact::new(vec![setup, inc, write, read, slice, unit]);
    let mut bytes = "x".repeat(63).into_bytes();
    bytes.extend("😀".as_bytes());
    bytes.extend([0xed, 0xa0, 0x80]);
    p.constants = vec![
        Constant::String(b"cell".to_vec()),
        Constant::String(bytes),
        Constant::String(b"last".to_vec()),
    ];
    p.shapes.push(vec![0]);
    p.globals = 3;
    let limits = Limits {
        heap_bytes: 128 << 10,
        call_fuel: 600,
        ..Default::default()
    };
    let mut r = load(p, limits);
    let mut door = Door::default();
    assert_eq!(
        call(&mut r, "setup", &[], &Shape::Unit, &mut door),
        Ok(Value::Unit)
    );
    let s = r.snapshot().unwrap();
    let mut f = Realm::fork(&s).unwrap();
    let encoded = Realm::encode_snapshot(&s);
    let mut d = Realm::from_checkpoint(&encoded, limits).unwrap();
    let charge = r.charged_bytes();
    let fuel = r.fuel_spent();
    for realm in [&mut r, &mut f, &mut d] {
        assert_eq!((realm.charged_bytes(), realm.fuel_spent()), (charge, fuel));
        assert_eq!(
            call(realm, "read", &[], &Shape::Number, &mut door),
            Ok(Value::Number(4.))
        );
        for (i, n) in [(63, 0xd83d), (64, 0xde00), (65, 0xd800)] {
            assert_eq!(
                call(realm, "unit", &[i as f64], &Shape::Number, &mut door),
                Ok(Value::Number(n as f64))
            )
        }
        assert_eq!(
            call(realm, "slice", &[63., 65.], &Shape::String, &mut door),
            Ok(Value::str("😀"))
        );
        assert_eq!(
            call(realm, "write", &[12.], &Shape::Number, &mut door),
            Ok(Value::Number(13.))
        );
    }
    assert_eq!(image(&r).bytes, image(&f).bytes);
    assert_eq!(image(&r).bytes, image(&d).bytes);
    call(&mut f, "write", &[27.], &Shape::Number, &mut door).unwrap();
    assert_eq!(
        call(&mut r, "read", &[], &Shape::Number, &mut door),
        Ok(Value::Number(13.))
    );
    assert_eq!(
        call(&mut f, "read", &[], &Shape::Number, &mut door),
        Ok(Value::Number(28.))
    );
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
    let mut decoded =
        Realm::from_checkpoint(&Realm::encode_snapshot(&s), Limits::default()).unwrap();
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
    assert!(
        matches!(call(&mut r,"float",&[0.],&Shape::Number,&mut door),Err(Failure::Thrown(s)) if s.contains("TypeError"))
    );
    assert_eq!(
        call(&mut fork, "get", &[0.], &Shape::Number, &mut door),
        Ok(Value::Number(17.))
    );
}

#[test]
fn seeded_snapshot_budget_is_recoverable_without_a_partial_page_write() {
    let init = body(
        "init",
        2,
        &[(NewCell, &[1, 0]), (StoreGlobal, &[0, 1]), (Return, &[0])],
    );
    let set = body(
        "set",
        2,
        &[(LoadGlobal, &[1, 0]), (StoreCell, &[1, 0]), (Return, &[0])],
    );
    let get = body(
        "get",
        2,
        &[(LoadGlobal, &[1, 0]), (LoadCell, &[0, 1]), (Return, &[0])],
    );
    let mut p = BytecodeArtifact::new(vec![init, set, get]);
    p.globals = 1;
    let mut r = load(
        p,
        Limits {
            snapshot_holder_bytes: 16383,
            ..Default::default()
        },
    );
    let mut door = Door::default();
    call(&mut r, "init", &[4.], &Shape::Number, &mut door).unwrap();
    let s = r.snapshot().unwrap();
    assert!(
        matches!(call(&mut r,"set",&[8.],&Shape::Number,&mut door),Err(Failure::Refused(r)) if r.code=="SnapshotBudget")
    );
    assert!(!r.is_retired());
    assert_eq!(
        call(&mut r, "get", &[], &Shape::Number, &mut door),
        Ok(Value::Number(4.))
    );
    drop(s);
    assert_eq!(
        call(&mut r, "set", &[8.], &Shape::Number, &mut door),
        Ok(Value::Number(8.))
    );
}

#[test]
fn seeded_heap_fuel_and_retirement_bypass_handlers() {
    let mut spin = Function::new("spin", 2);
    spin.emit(HostCall, &[0, 1, 0, 0]);
    let start = spin.code.len() as u32;
    spin.emit(Jump, &[start]);
    let end = spin.code.len() as u32;
    spin.emit(HostCall, &[0, 99, 0, 0]);
    spin.emit(Return, &[0]);
    spin.handlers.push(HandlerRange {
        start,
        end,
        handler_pc: end,
        catch_reg: 1,
    });
    let mut r = load(
        BytecodeArtifact::new(vec![spin]),
        Limits {
            call_fuel: 100,
            ..Default::default()
        },
    );
    let g = r.generation();
    let mut door = Door::default();
    assert_eq!(
        call(&mut r, "spin", &[], &Shape::Unit, &mut door),
        Err(Failure::Limit(LimitKind::Fuel))
    );
    assert!(r.is_retired());
    assert_ne!(r.generation(), g);
    assert_eq!(r.fuel_spent(), 100);
    assert_eq!(door.0.len(), 1);
    for stamp in [g, r.generation()] {
        assert!(matches!(
            r.deliver(
                stamp,
                door.0[0].0,
                Completion::Ok(HostValue::Null),
                &mut door
            )
            .failed,
            Some(Failure::Refused(_))
        ))
    }
    let grow = body(
        "grow",
        2,
        &[
            (LoadConst, &[0, 0]),
            (StrConcat, &[0, 0, 0]),
            (Return, &[0]),
        ],
    );
    let mut p = BytecodeArtifact::new(vec![grow]);
    p.constants.push(Constant::String(vec![b'x'; 6000]));
    let limits = Limits {
        heap_bytes: 16000,
        ..Default::default()
    };
    let mut r = load(p, limits);
    assert_eq!(
        call(&mut r, "grow", &[], &Shape::String, &mut door),
        Err(Failure::Limit(LimitKind::Heap))
    );
    assert!(r.is_retired());
    assert!(r.charged_bytes() <= limits.heap_bytes);
}

#[test]
fn seeded_vm_recursion_throws_at_the_frame_limit() {
    let mut f = body(
        "recurse",
        2,
        &[
            (NewClosure, &[0, 0, 0, 0]),
            (Call, &[1, 0, 0, 0]),
            (Return, &[1]),
            (Return, &[1]),
        ],
    );
    f.handlers.push(HandlerRange {
        start: 5,
        end: 10,
        handler_pc: 12,
        catch_reg: 1,
    });
    let mut r = load(BytecodeArtifact::new(vec![f]), Limits::default());
    assert_eq!(
        call(&mut r, "recurse", &[], &Shape::String, &mut Door::default()),
        Ok(Value::str("RangeError: call stack depth"))
    );
    assert!(!r.is_retired());
}

#[test]
fn seeded_sparse_pages_keep_their_committed_charge() {
    let limits = Limits {
        heap_bytes: 64 << 20,
        call_fuel: 100_000_000,
        snapshot_holder_bytes: 0,
        ..Default::default()
    };
    let pages = 32;
    let mut r = load(common::sparse(pages), limits);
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
            (StoreGlobal, &[2, 4]),
            (StoreGlobal, &[3, 5]),
            (StoreGlobal, &[4, 7]),
            (LoadConst, &[8, 0]),
            (StoreGlobal, &[5, 8]),
            (LoadNull, &[9]),
            (Return, &[9]),
        ],
    );
    let cleanup = body("", 2, &[(HostCall, &[1, 44, 0, 1]), (Return, &[0])]);
    let observe = body(
        "observe",
        2,
        &[
            (LoadGlobal, &[0, 3]),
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
            (LoadGlobal, &[0, 3]),
            (WeakRefDeref, &[0, 0]),
            (StoreGlobal, &[6, 0]),
            (LoadNull, &[0]),
            (Return, &[0]),
        ],
    );
    let unpin = body("unpin", 1, &[(StoreGlobal, &[6, 0]), (Return, &[0])]);
    let mut p = BytecodeArtifact::new(vec![init, cleanup, observe, drop_key, pressure, pin, unpin]);
    p.globals = 7;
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
    let mut d = Realm::from_checkpoint(&Realm::encode_snapshot(&s), limits).unwrap();
    let mut observations = vec![];
    for realm in [&mut r, &mut f, &mut d] {
        let mut host = Door::default();
        call(realm, "pressure", &[], &Shape::Number, &mut host).unwrap();
        assert_eq!(
            call(realm, "observe", &[], &Shape::String, &mut host),
            Ok(Value::str("undefined"))
        );
        let queued = image(realm);
        let mut replay = Realm::from_checkpoint(&queued, limits).unwrap();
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
    assert_eq!(
        format!("{:x}", Sha256::digest(&observations[0].2)),
        "f5de50fdc05860c10e404f52a268dd53a40fe16a5baefbd02f43fd66265a2ef4"
    );
}

#[test]
fn seeded_verifier_rejects_every_malformed_operand_and_wire_prefix() {
    let f = body("main", 2, &[(LoadInt, &[0, 17]), (Return, &[0])]);
    let good = BytecodeArtifact::new(vec![f]);
    let bytes = good.encode();
    assert!(Realm::verify_bytecode(&bytes).is_ok());
    let mut bad = vec![];
    for end in 0..bytes.len() {
        bad.push(bytes[..end].to_vec())
    }
    for i in [0, 4, 8, 12] {
        let mut b = bytes.clone();
        b[i] ^= 128;
        bad.push(b)
    }
    for code in [
        body("main", 2, &[(Return, &[2])]),
        body("main", 1, &[(Jump, &[1])]),
        body("main", 1, &[(Jump, &[100])]),
        body("main", 1, &[(LoadConst, &[0, 0]), (Return, &[0])]),
        body("main", 1, &[(LoadUpvalue, &[0, 0]), (Return, &[0])]),
        body("main", 1, &[(NewObject, &[0, 1]), (Return, &[0])]),
        body("main", 1, &[(NewClosure, &[0, 1, 0, 0]), (Return, &[0])]),
        body("main", 1, &[(Call, &[0, 0, 1, 1]), (Return, &[0])]),
        body("main", 1, &[(LoadBool, &[0, 2]), (Return, &[0])]),
        body("main", 1, &[(NewUint8Array, &[0, 0]), (Return, &[0])]),
        body("main", 1, &[(CheckFuel, &[])]),
    ] {
        bad.push(BytecodeArtifact::new(vec![code]).encode())
    }
    for raw in [
        vec![0xc0, 0x80],
        vec![0xf4, 0x90, 0x80, 0x80],
        vec![0xed, 0xa0, 0x80, 0xed, 0xb0, 0x80],
        vec![0xf0, 0x9f],
    ] {
        let mut p = good.clone();
        p.constants.push(Constant::String(raw));
        bad.push(p.encode())
    }
    for (start, end, handler_pc, catch_reg) in [
        (1, 3, 3, 0),
        (0, 4, 3, 0),
        (0, 3, 2, 0),
        (0, 3, 3, 2),
        (0, 0, 3, 0),
        (0, 3, 0, 0),
    ] {
        let mut p = good.clone();
        p.functions[0].handlers.push(HandlerRange {
            start,
            end,
            handler_pc,
            catch_reg,
        });
        bad.push(p.encode())
    }
    let mut p = good.clone();
    p.required_units |= BuiltinUnit::RegExp as u32;
    bad.push(p.encode());
    let mut p = good.clone();
    p.functions[0].reg_count = 0;
    bad.push(p.encode());
    let mut p = good;
    p.functions[0].code = vec![255, 255];
    bad.push(p.encode());
    assert!(bad.len() > 80);
    for (i, b) in bad.iter().enumerate() {
        assert!(Realm::verify_bytecode(b).is_err(), "seed {i}")
    }
}

#[test]
fn seeded_snapshot_digest_and_rehashed_corruption() {
    let r = load(
        BytecodeArtifact::new(vec![body("main", 1, &[(Return, &[0])])]),
        Limits::default(),
    );
    let encoded = image(&r);
    assert_eq!(
        encoded.digest,
        <[u8; 32]>::from(Sha256::digest(&encoded.bytes))
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(&encoded.bytes)),
        "580b9a32bf5a39b4b8184ea6e1fc2a7031e94b884c02f94705be0cdfbee1e2c8"
    );
    let mut bad = encoded.clone();
    bad.digest[0] ^= 1;
    assert!(Realm::from_checkpoint(&bad, Limits::default()).is_err());
    let reseal = |bytes: Vec<u8>| EncodedSnapshot {
        digest: Sha256::digest(&bytes).into(),
        bytes,
    };
    for i in [0, 4, 8, 12, 44, 48] {
        let mut b = encoded.bytes.clone();
        b[i] ^= 1;
        assert!(Realm::from_checkpoint(&reseal(b), Limits::default()).is_err())
    }
    for end in 0..encoded.bytes.len() {
        assert!(
            Realm::from_checkpoint(&reseal(encoded.bytes[..end].to_vec()), Limits::default())
                .is_err()
        )
    }
    let mut trailing = encoded.bytes.clone();
    trailing.push(0);
    assert!(Realm::from_checkpoint(&reseal(trailing), Limits::default()).is_err());
    let session = SessionInputs {
        clock_ms: 42,
        locale: "de".into(),
        ..Default::default()
    };
    let launch = Realm::from_launch_snapshot(&encoded, Limits::default(), session).unwrap();
    assert_ne!(image(&launch).digest, encoded.digest);
}

#[test]
fn seeded_promise_reaction_validates_the_nested_answer_in_the_delivering_turn() {
    let f = body(
        "fetch",
        3,
        &[
            (HostCall, &[0, 7, 0, 0]),
            (NewClosure, &[1, 1, 0, 0]),
            (PromiseThen, &[2, 0, 1]),
            (Return, &[2]),
        ],
    );
    let mut cb = body(
        "",
        3,
        &[
            (NewObject, &[1, 0]),
            (SetProp, &[1, 0, 0, 0]),
            (Return, &[1]),
        ],
    );
    cb.sites = 1;
    let mut p = BytecodeArtifact::new(vec![f, cb]);
    p.constants.push(Constant::String(b"x".to_vec()));
    let mut r = load(p, Limits::default());
    let mut door = Door::default();
    let shape = Shape::Record(vec![("x".into(), Shape::List(Box::new(Shape::Number)))]);
    let CallOutcome::Pending(id) = r.start_call("fetch", &[], &[], &shape, &mut door) else {
        panic!("reaction did not suspend")
    };
    let s = r.snapshot().unwrap();
    let mut fork = Realm::from_checkpoint(&Realm::encode_snapshot(&s), Limits::default()).unwrap();
    let request = door.0[0].0;
    let wrong_stamp = Generation(r.generation().0 + 1);
    assert!(r
        .deliver(
            wrong_stamp,
            request,
            Completion::Ok(HostValue::Null),
            &mut door
        )
        .failed
        .is_some());
    let values = Value::list(vec![Value::Number(7.)]);
    let ok = r.deliver(
        r.generation(),
        request,
        Completion::Ok(HostValue::Plan(
            values.clone(),
            Shape::List(Box::new(Shape::Number)),
        )),
        &mut door,
    );
    assert_eq!(ok.settled, vec![(id, Ok(Value::record(vec![values])))]);
    let wrong = fork.deliver(
        fork.generation(),
        request,
        Completion::Ok(HostValue::Number(3.)),
        &mut door,
    );
    assert!(
        matches!(&wrong.settled[..],[(call,Err(Failure::Refused(diag)))] if *call==id && diag.message.contains("field x"))
    );
    assert!(wrong.failed.is_none());
    assert_eq!(door.0.len(), 1);
}

#[test]
fn seeded_large_record_holder_charges_each_live_version() {
    let limits = Limits {
        heap_bytes: 27000,
        snapshot_holder_bytes: 8192,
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
    let mut sibling = Realm::fork(&snapshot).unwrap();
    call(&mut sibling, "write", &[2.], &Shape::Number, &mut door).unwrap();
    assert!(
        matches!(call(&mut r,"write",&[3.],&Shape::Number,&mut door),Err(Failure::Refused(e)) if e.code=="SnapshotBudget")
    );
    assert!(!r.is_retired());
    drop(sibling);
    call(&mut r, "write", &[3.], &Shape::Number, &mut door).unwrap();
    assert_eq!(original[0], 42);
    assert_eq!(
        r.share_buffer(vec![0; limits.heap_bytes].into()),
        Err(Failure::Limit(LimitKind::Heap))
    );
    assert!(r.is_retired());
    assert!(r.charged_bytes() <= limits.heap_bytes);
}

#[test]
fn seeded_rehashed_dangling_handle_is_refused() {
    let f = body(
        "init",
        1,
        &[
            (NewCell, &[0, 0]),
            (StoreGlobal, &[0, 0]),
            (LoadNull, &[0]),
            (Return, &[0]),
        ],
    );
    let mut p = BytecodeArtifact::new(vec![f]);
    p.globals = 1;
    let mut r = load(p, Limits::default());
    call(&mut r, "init", &[], &Shape::Unit, &mut Door::default()).unwrap();
    let mut encoded = image(&r);
    let needle = JsValue::handle(exact_js_vm::HandleKind::Cell, 0)
        .bits()
        .to_le_bytes();
    let offset = encoded.bytes.windows(8).position(|x| x == needle).unwrap();
    encoded.bytes[offset] = 99;
    encoded.digest = Sha256::digest(&encoded.bytes).into();
    assert!(Realm::from_checkpoint(&encoded, Limits::default()).is_err());
}
