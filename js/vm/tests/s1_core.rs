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

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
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
            (StoreGlobal, &[5, 3]),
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
            (LoadGlobal, &[2, 5]),
            (StrSlice, &[3, 2, 0, 1]),
            (Return, &[3]),
        ],
    );
    let unit = body(
        "unit",
        3,
        &[
            (LoadGlobal, &[1, 5]),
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
    p.globals = 6;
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
            (Throw, &[1]),
        ],
    );
    f.handlers.push(HandlerRange {
        start: 5,
        end: 10,
        handler_pc: 12,
        catch_reg: 1,
    });
    let mut r = load(BytecodeArtifact::new(vec![f]), Limits::default());
    let result = call(&mut r, "recurse", &[], &Shape::String, &mut Door::default());
    assert!(
        matches!(result, Err(Failure::Thrown(thrown)) if thrown.text == "RangeError: call stack depth")
    );
    assert!(!r.is_retired());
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
    p.required_units |= BuiltinUnit::StructuredClone as u32;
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

/// A program of fuel schedule 7 loads and answers as it did; one of an
/// older schedule is refused before loading.
#[test]
fn seeded_an_old_fuel_table_is_refused_before_loading() {
    let fun = body("run", 1, &[(LoadInt, &[0, 7]), (Return, &[0])]);
    let mut artifact = BytecodeArtifact::new(vec![fun]).encode();
    assert!(Realm::verify_bytecode(&artifact).is_ok());
    artifact[8..12].copy_from_slice(&7u32.to_le_bytes());
    let mut realm = Realm::new(Limits::default(), Default::default());
    realm
        .load(Realm::verify_bytecode(&artifact).unwrap())
        .unwrap();
    assert!(matches!(
        realm.start_call("run", &[], &[], &Shape::Number, &mut Door::default()),
        CallOutcome::Settled(Ok(Value::Number(n))) if n == 7.0
    ));
    artifact[8..12].copy_from_slice(&6u32.to_le_bytes());
    assert!(matches!(
        Realm::verify_bytecode(&artifact),
        Err(error) if error.message.contains("fuel table version")
    ));
}

/// A program holds no instruction newer than the fuel schedule it names:
/// each instruction schedule 10 introduced verifies under it and is refused
/// under schedule 9, the authors', and under 8, which have no price for it.
/// A function's window is its captures and two more registers, and a run of
/// fields has one value for each key of its shape.
#[test]
fn seeded_an_instruction_newer_than_its_schedule_is_refused() {
    let program = |op: Op, args: &[u32], schedule: u32| {
        let mut run = Function::new("run", 6);
        run.emit(op, args);
        run.emit(Return, &[0]);
        let mut artifact = BytecodeArtifact::new(vec![run]);
        artifact.constants = vec![
            Constant::String(b"a".to_vec()),
            Constant::String(b"b".to_vec()),
        ];
        artifact.shapes = vec![vec![0, 1]];
        let mut bytes = artifact.encode();
        bytes[8..12].copy_from_slice(&schedule.to_le_bytes());
        Realm::verify_bytecode(&bytes).map(drop)
    };
    for (op, args) in [
        (NewFunction, &[0, 0, 1, 2, 0][..]),
        (DefineFields, &[0, 0, 1, 2]),
        (ArrayIterator, &[0, 1, 2]),
        (NativeIterator, &[0, 1, 2]),
        (SpreadObject, &[0, 1]),
    ] {
        assert!(program(op, args, 10).is_ok(), "{op:?}");
        for schedule in [9, 8] {
            assert!(
                matches!(program(op, args, schedule), Err(e) if e.message.contains("newer than the fuel schedule")),
                "{op:?} under schedule {schedule}"
            );
        }
    }
    for (op, args) in [
        (ArgumentCount, &[0][..]),
        (Construct, &[0, 1, 2, 3, 2]),
        (DefineField, &[0, 1, 2]),
        (PrivateField, &[0, 1, 2]),
        (PrivateGet, &[0, 1, 2]),
        (PrivateSet, &[0, 1, 2]),
        (PrivateHas, &[0, 1, 2]),
        (MaterializeIterator, &[0, 1, 2, 3]),
        (IsForwardingThunk, &[0, 1]),
        (LazyArrayLen, &[0, 1]),
        (EnsureArray, &[0]),
        (ObjectFromSpread, &[0, 1, 0, 2, 2]),
        (CallStackClosure, &[0, 1, 0, 2, 0]),
    ] {
        assert!(program(op, args, 11).is_ok(), "{op:?}");
        for schedule in [10, 9, 8] {
            assert!(
                matches!(program(op, args, schedule), Err(e) if e.message.contains("newer than the fuel schedule")),
                "{op:?} under schedule {schedule}"
            );
        }
    }
    assert!(program(Move, &[0, 1], 8).is_ok());
    for (op, args, refusal) in [
        (NewFunction, &[0, 0, 1, 1, 0][..], "function capture count"),
        (NewFunction, &[0, 0, 1, 3, 0], "function capture count"),
        (
            DefineFields,
            &[0, 0, 1, 1],
            "one value for each of at most 64 fields",
        ),
        (
            DefineFields,
            &[0, 0, 1, 3],
            "one value for each of at most 64 fields",
        ),
    ] {
        assert!(
            matches!(program(op, args, 10), Err(e) if e.message.contains(refusal)),
            "{op:?} {args:?}"
        );
    }
    assert!(
        matches!(program(ObjectFromSpread, &[0, 1, 0, 2, 1], 11), Err(e) if e.message.contains("one value for each of at most 64 fields"))
    );
    let mut caller = Function::new("run", 4);
    caller.emit(CallStackClosure, &[0, 1, 1, 2, 0]);
    caller.emit(Return, &[0]);
    let mut bad_thunk = Function::new("", 2);
    bad_thunk.emit(LoadClosure, &[1]);
    bad_thunk.emit(Return, &[1]);
    let bad = BytecodeArtifact::new(vec![caller, bad_thunk]).encode();
    assert!(
        matches!(Realm::verify_bytecode(&bad), Err(e) if e.message.contains("stack closure contract"))
    );
}

#[test]
fn seeded_snapshot_digest_and_rehashed_corruption() {
    let p = BytecodeArtifact::new(vec![body("main", 1, &[(Return, &[0])])]);
    let limits = Limits {
        call_fuel: 1_000_000,
        task_fuel: 1_000_000,
        ..Limits::default()
    };
    // The program and its fuel schedule are part of the image digest.
    let current = image(&load(p.clone(), limits));
    assert_eq!(
        format!("{:x}", Sha256::digest(&current.bytes)),
        "d9fe9d95ba64a0d15d64976f517a01970c9be3410f98b5fd10915a03f808e138"
    );
    let mut previous_program = p.encode();
    previous_program[8..12].copy_from_slice(&10u32.to_le_bytes());
    let mut r = Realm::new(limits, Default::default());
    r.load(Realm::verify_bytecode(&previous_program).unwrap())
        .unwrap();
    let encoded = image(&r);
    assert_eq!(
        encoded.digest,
        <[u8; 32]>::from(Sha256::digest(&encoded.bytes))
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(&encoded.bytes)),
        "517af0d7cae69add960aa1a42eccc07b6e2d6ab2ac86fc929c724bdc1b5a5a64"
    );
    // Version 2 ends after the weak table. This fixture has no views or
    // intrinsic roots.
    let mut previous = encoded.bytes.clone();
    previous[4..8].copy_from_slice(&2u32.to_le_bytes());
    previous.truncate(previous.len() - 28);
    assert_eq!(
        format!("{:x}", Sha256::digest(&previous)),
        "7f629ebd5e4f3765d1eede42612b947b41ad2c39aacd7971a026331926858201"
    );
    let old = EncodedSnapshot {
        digest: Sha256::digest(&previous).into(),
        bytes: previous,
    };
    assert_eq!(
        image(&Realm::from_checkpoint(&old, Limits::default()).unwrap()).bytes,
        encoded.bytes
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
        b[i] ^= if i == 4 { 0x80 } else { 1 };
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
            (NewObject, &[2, 0]),
            (SetProp, &[2, 0, 1, 0]),
            (Return, &[2]),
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

#[test]
fn seeded_noncanonical_number_and_argument_window_are_refused() {
    let f = body("main", 1, &[(Return, &[0])]);
    let mut artifact = BytecodeArtifact::new(vec![f]);
    for bits in [
        JsValue::NULL.bits(),
        JsValue::handle(exact_js_vm::HandleKind::Object, 0).bits(),
    ] {
        artifact.constants = vec![Constant::Number(f64::from_bits(bits))];
        assert!(Realm::verify_bytecode(&artifact.encode()).is_err());
    }
    artifact.constants.clear();
    artifact.functions[0] = body("main", 1, &[(Call, &[0, 0, u32::MAX, 1]), (Return, &[0])]);
    assert!(Realm::verify_bytecode(&artifact.encode()).is_err());
}
