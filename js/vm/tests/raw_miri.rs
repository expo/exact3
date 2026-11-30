#![forbid(unsafe_code)]
//! Hand-assembled verified bytecode tests exercising every unchecked primitive
//! U01..U13 without compiler/parser dependencies, so Miri can check the entire
//! unsafe core (Stacked Borrows, alignment, provenance, COW snapshots, wide
//! frames, and fuel cuts) in seconds.

use exact_js_vm::{Core, Realm, VerifiedBytecode};
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Constant, Function, HandlerRange, Op},
    CallOutcome, Host, HostArg, HostValue, JsRealm, Limits, RequestId, Shape, Value,
};

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host post")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err(format!("unexpected host call {op}"))
    }
}

fn patch_jif(f: &mut Function, offset: u32, target: u32) {
    // Wide JumpIfFalse layout: [WIDE, Op, reg: 4 bytes, target: 4 bytes]
    let pos = offset as usize + 6;
    f.code[pos..pos + 4].copy_from_slice(&target.to_le_bytes());
}

/// Builds a verified module whose `main(round)` exercises:
/// - U01/U02 (Regs) & U08/U09 (Ptrs): register reads/writes across loops & calls
/// - U03 (Fetch) & U06/U07 (Ptrs): spans, backward/forward branches, wide ops
/// - U04/U05 (Fetch): constants, globals (load + store), shapes, keys, functions
/// - U10 (Value): numbers (finite, -0, NaN, Inf), bool, null, undef, string, object, function
/// - U11/U12/U13 (Object): inline slots (0..3) AND overflow slots (4..5) on warm
///   GetProp and SetProp store hits, plus COW Arc::make_mut across snapshot/fork.
fn build_full_coverage_module() -> VerifiedBytecode {
    // Constants:
    // 0: "a"  1: "b"  2: "c"  3: "d"  4: "e"  5: "f"
    // 6: Number(1.5)  7: Number(-0.0)  8: Number(NaN)  9: Number(Infinity)
    // 10: "ok"
    // Globals:
    // 0: shared object with 6 fields (4 inline + 2 overflow)
    // 1: numeric accumulator
    // Shapes:
    // 0: empty {}
    // Functions:
    // 0: __init__()
    // 1: helper(x) -> x + 2  (exercises Call, frame push/pop, fp refresh)
    // 2: main(round) -> numeric checksum

    // Function 0: __init__()
    // Creates object in r0, defines fields a..f (keys 0..5 -> 4 inline, 2 overflow),
    // stores object to global 0 and 10 to global 1.
    let mut init = Function::new("__init__", 4);
    init.sites = 6;
    init.emit(Op::NewObject, &[0, 0]);
    for slot in 0..6u32 {
        init.emit(Op::LoadInt, &[1, slot + 1]);
        init.emit(Op::SetProp, &[0, slot, 1, slot]);
    }
    init.emit(Op::StoreGlobal, &[0, 0]);
    init.emit(Op::LoadInt, &[2, 10]);
    init.emit(Op::StoreGlobal, &[1, 2]);
    init.emit(Op::LoadUndef, &[3]);
    init.emit(Op::Return, &[3]);

    // Function 1: helper(arg0) -> arg0 + 2
    let mut helper = Function::new("helper", 4);
    helper.emit(Op::LoadInt, &[1, 2]);
    helper.emit(Op::Add, &[2, 0, 1]);
    helper.emit(Op::Return, &[2]);

    // Function 2: main(round in r0)
    // Loop i = 0..4:
    //   read inline slot a (key 0, site 0) & overflow slot f (key 5, site 1)
    //   update inline slot a (key 0, site 2) & overflow slot f (key 5, site 3)
    //   read/write global 1
    //   exercise Value decoding on all tags (NaN, -0, Inf, null, undef, bool, string, obj, fn)
    //   call helper(acc) to exercise frame push/pop and pointer refresh
    let mut main = Function::new("main", 24);
    main.sites = 6;
    // r1 = obj (global 0), r2 = acc = 0, r3 = i = 0, r4 = limit = 4, r5 = 1
    main.emit(Op::LoadGlobal, &[1, 0]);
    main.emit(Op::LoadInt, &[2, 0]);
    main.emit(Op::LoadInt, &[3, 0]);
    main.emit(Op::LoadInt, &[4, 4]);
    main.emit(Op::LoadInt, &[5, 1]);
    // r10 = closure for helper (func 1, span 0, count 0)
    main.emit(Op::NewClosure, &[10, 1, 0, 0]);

    let loop_head = main.code.len() as u32;
    // r6 = i < limit
    main.emit(Op::Lt, &[6, 3, 4]);
    let jmp_exit = main.emit_wide(Op::JumpIfFalse, &[6, 0]);

    // Warm inline & overflow GetProp (U11 + U12)
    main.emit(Op::GetProp, &[7, 1, 0, 0]); // obj.a (inline slot 0)
    main.emit(Op::GetProp, &[8, 1, 5, 1]); // obj.f (overflow slot 5)
    main.emit(Op::Add, &[9, 7, 8]);
    main.emit(Op::Add, &[2, 2, 9]);

    // Warm inline & overflow SetProp (U11 + U13)
    main.emit(Op::Add, &[7, 7, 5]);
    main.emit(Op::SetProp, &[1, 0, 7, 2]); // obj.a = obj.a + 1
    main.emit(Op::Add, &[8, 8, 5]);
    main.emit(Op::SetProp, &[1, 5, 8, 3]); // obj.f = obj.f + 1

    // Global load + store (U04 + U05)
    main.emit(Op::LoadGlobal, &[9, 1]);
    main.emit(Op::Add, &[9, 9, 5]);
    main.emit(Op::StoreGlobal, &[1, 9]);
    main.emit(Op::BitAnd, &[11, 3, 5]);
    main.emit(Op::Add, &[2, 2, 11]);

    // i = i + 1; jump loop_head (backward jump -> U06/U07)
    main.emit(Op::Add, &[3, 3, 5]);
    main.emit(Op::Jump, &[loop_head]);

    let after_loop = main.code.len() as u32;
    patch_jif(&mut main, jmp_exit, after_loop);

    // Exercise U10 decode_value across tags: NaN, -0.0, Inf, 1.5, null, undef, bool, string, obj, fn
    main.emit(Op::LoadConst, &[12, 6]); // 1.5
    main.emit(Op::LoadConst, &[13, 7]); // -0.0
    main.emit(Op::LoadConst, &[14, 8]); // NaN
    main.emit(Op::LoadConst, &[15, 9]); // Infinity
    main.emit(Op::LoadNull, &[16]);
    main.emit(Op::LoadUndef, &[17]);
    main.emit(Op::LoadBool, &[18, 1]);
    main.emit(Op::LoadConst, &[19, 10]); // "ok"

    // StrictEq & Eq & Not & JumpIfTrue across diverse tags
    main.emit(Op::StrictEq, &[20, 14, 14]); // NaN === NaN -> false
    let skip_nan = main.emit_wide(Op::JumpIfFalse, &[20, 0]);
    main.emit(Op::Add, &[2, 2, 5]);
    let after_nan = main.code.len() as u32;
    patch_jif(&mut main, skip_nan, after_nan);

    main.emit(Op::Eq, &[20, 16, 17]); // null == undefined -> true
    let skip_null = main.emit_wide(Op::JumpIfFalse, &[20, 0]);
    main.emit(Op::Add, &[2, 2, 5]);
    let after_null = main.code.len() as u32;
    patch_jif(&mut main, skip_null, after_null);

    main.emit(Op::StrictEq, &[20, 13, 2]); // -0 === acc -> false
    main.emit(Op::Not, &[20, 19]); // !"ok" -> false
    main.emit(Op::Not, &[21, 18]); // !true -> false
    main.emit(Op::Not, &[22, 1]); // !obj -> false
    main.emit(Op::Add, &[2, 2, 12]); // acc + 1.5
    main.emit(Op::Add, &[2, 2, 0]); // acc + round

    // Call helper(acc) -> result in r23 (exercises Call + frame push/pop + fp refresh)
    main.emit(Op::Move, &[20, 2]);
    main.emit(Op::Call, &[23, 10, 20, 1]);
    // Add global 1 after Call to ensure fp/pc are valid after frame pop
    main.emit(Op::LoadGlobal, &[9, 1]);
    main.emit(Op::Add, &[23, 23, 9]);
    main.emit(Op::Return, &[23]);

    let mut artifact = BytecodeArtifact::new(vec![init, helper, main]);
    for name in ["a", "b", "c", "d", "e", "f"] {
        artifact
            .constants
            .push(Constant::String(name.as_bytes().to_vec()));
    }
    artifact.constants.push(Constant::Number(1.5));
    artifact.constants.push(Constant::Number(-0.0));
    artifact.constants.push(Constant::Number(f64::NAN));
    artifact.constants.push(Constant::Number(f64::INFINITY));
    artifact.constants.push(Constant::String(b"ok".to_vec()));
    artifact.globals = 2;
    artifact.shapes = vec![vec![]];
    Realm::verify_bytecode(&artifact.encode()).unwrap()
}

fn build_wide_module() -> VerifiedBytecode {
    let mut f = Function::new("main", 300);
    f.emit_wide(Op::LoadConst, &[270, 0]);
    f.emit_wide(Op::LoadInt, &[271, 5]);
    f.emit_wide(Op::Add, &[272, 270, 271]);
    let try_start = f.emit_wide(Op::Throw, &[272]);
    let catch_pc = f.emit_wide(Op::LoadInt, &[274, 10]);
    f.emit_wide(Op::Add, &[275, 273, 274]);
    f.emit_wide(Op::Return, &[275]);
    f.handlers.push(HandlerRange {
        start: try_start,
        end: catch_pc,
        handler_pc: catch_pc,
        catch_reg: 273,
    });
    let mut artifact = BytecodeArtifact::new(vec![f]);
    artifact.constants.push(Constant::Number(20.0));
    Realm::verify_bytecode(&artifact.encode()).unwrap()
}

#[test]
fn miri_all_obligations_and_cow_fork_across_all_cores() {
    let code = build_full_coverage_module();

    let run = |core: Core| {
        let mut r = Realm::new(Limits::default(), Default::default()).with_core(core);
        r.load(code.clone()).unwrap();
        assert_eq!(
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        // Call 0 warms all GetProp/SetProp inline & overflow ICs;
        // Call 1 executes every warm path (U11, U12, U13).
        let v0 = r.start_call(
            "main",
            &[Value::Number(0.0)],
            &[Shape::Number],
            &Shape::Number,
            &mut NoHost,
        );
        let snap = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        let v1 = r.start_call(
            "main",
            &[Value::Number(1.0)],
            &[Shape::Number],
            &Shape::Number,
            &mut NoHost,
        );
        // Fork from pre-write snapshot and mutate independently (COW Arc::make_mut on U13).
        let mut forked = Realm::fork(&snap).unwrap().with_core(core);
        let vf = forked.start_call(
            "main",
            &[Value::Number(2.0)],
            &[Shape::Number],
            &Shape::Number,
            &mut NoHost,
        );
        let mut restored = Realm::from_checkpoint(&encoded, Limits::default())
            .unwrap()
            .with_core(core);
        let vr = restored.start_call(
            "main",
            &[Value::Number(2.0)],
            &[Shape::Number],
            &Shape::Number,
            &mut NoHost,
        );
        assert_eq!(vf, vr);
        (
            format!("{v0:?}|{v1:?}|{vf:?}"),
            r.fuel_spent(),
            forked.fuel_spent(),
            r.charged_bytes(),
            Realm::encode_snapshot(&r.snapshot().unwrap()).bytes,
            Realm::encode_snapshot(&forked.snapshot().unwrap()).bytes,
        )
    };

    let expected = run(Core::Safe);
    for core in Core::ALL_MODES {
        assert_eq!(run(core), expected, "mismatch on {core:?}");
    }
}

#[test]
fn miri_wide_operands_and_handlers_across_all_cores() {
    let code = build_wide_module();
    let run = |core: Core| {
        let mut r = Realm::new(Limits::default(), Default::default()).with_core(core);
        r.load(code.clone()).unwrap();
        let out = r.start_call("main", &[], &[], &Shape::Number, &mut NoHost);
        (out, r.fuel_spent(), r.charged_bytes())
    };
    let expected = run(Core::Safe);
    assert_eq!(expected.0, CallOutcome::Settled(Ok(Value::Number(35.0))));
    for core in Core::ALL_MODES {
        assert_eq!(run(core), expected, "wide mismatch on {core:?}");
    }
}

#[test]
fn miri_warm_fuel_cuts_match_safe() {
    let code = build_full_coverage_module();
    let (c0, c1, c2) = {
        let mut r = Realm::new(Limits::default(), Default::default()).with_core(Core::Safe);
        r.load(code.clone()).unwrap();
        r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost);
        let c0 = r.fuel_spent();
        r.start_call(
            "main",
            &[Value::Number(0.0)],
            &[Shape::Number],
            &Shape::Number,
            &mut NoHost,
        );
        let c1 = r.fuel_spent() - c0;
        r.start_call(
            "main",
            &[Value::Number(1.0)],
            &[Shape::Number],
            &Shape::Number,
            &mut NoHost,
        );
        (c0, c1, r.fuel_spent() - c0 - c1)
    };
    let warm_total = c0 + c1;
    let min_call = c0.max(c1);
    let mut base = Realm::new(
        Limits {
            call_fuel: min_call,
            task_fuel: warm_total,
            ..Default::default()
        },
        Default::default(),
    )
    .with_core(Core::Safe);
    base.load(code).unwrap();
    base.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost);
    base.start_call(
        "main",
        &[Value::Number(0.0)],
        &[Shape::Number],
        &Shape::Number,
        &mut NoHost,
    );
    let snap = Realm::encode_snapshot(&base.snapshot().unwrap());

    // Under Miri check a stride of cuts including boundary points; natively check every cut.
    let cuts: Vec<u64> = if cfg!(miri) {
        (0..=c2 + 1)
            .filter(|&f| f <= 4 || f + 4 >= c2 || f % 13 == 0)
            .collect()
    } else {
        (0..=c2 + 1).collect()
    };

    for fuel in cuts {
        let run_cut = |core: Core| {
            let mut r = Realm::from_checkpoint(
                &snap,
                Limits {
                    call_fuel: min_call + fuel,
                    task_fuel: warm_total + fuel,
                    ..Default::default()
                },
            )
            .unwrap()
            .with_core(core);
            let out = r.start_call(
                "main",
                &[Value::Number(1.0)],
                &[Shape::Number],
                &Shape::Number,
                &mut NoHost,
            );
            (
                format!("{out:?}"),
                r.fuel_spent(),
                r.charged_bytes(),
                r.is_retired(),
            )
        };
        assert_eq!(run_cut(Core::All), run_cut(Core::Safe), "fuel cut {fuel}");
    }
}

#[test]
fn miri_calls_and_frame_stack_obligations() {
    // Exercises U14 (frame_push_unchecked), U15 (frame_pop_ordinary_unchecked),
    // U16 (regs_fill_undef_and_set_len) across windowed 0/1/3/8-arg calls,
    // copying Op::Call, recursion growing frames/regs capacity, and fuel cuts.
    let mut main = Function::new("main", 14);
    main.emit(Op::NewClosure, &[0, 1, 0, 0]); // f0 (windowed, 0 args)
    main.emit(Op::NewClosure, &[1, 2, 0, 0]); // f3 (windowed, 3 args)
    main.emit(Op::NewClosure, &[2, 3, 0, 0]); // rec (windowed recursion)
    main.emit(Op::NewClosure, &[3, 4, 0, 0]); // fcopy (Op::Call)

    // Call f0() twice at recv=12 (end=16 > top=14 -> exercises U17 skip-zero past top!)
    main.emit(Op::LoadUndef, &[12]);
    main.emit(Op::CallMethod, &[4, 0, 12, 13, 0]);
    main.emit(Op::LoadUndef, &[12]);
    main.emit(Op::CallMethod, &[5, 0, 12, 13, 0]);
    main.emit(Op::Add, &[4, 4, 5]);

    // Call f3(10, 20, 30) then f3(10) (missing args must be undefined)
    main.emit(Op::LoadUndef, &[5]);
    main.emit(Op::LoadInt, &[6, 10]);
    main.emit(Op::LoadInt, &[7, 20]);
    main.emit(Op::LoadInt, &[8, 30]);
    main.emit(Op::CallMethod, &[5, 1, 5, 6, 3]);
    main.emit(Op::Add, &[4, 4, 5]);

    main.emit(Op::LoadUndef, &[5]);
    main.emit(Op::LoadInt, &[6, 10]);
    main.emit(Op::CallMethod, &[5, 1, 5, 6, 1]);
    main.emit(Op::Add, &[4, 4, 5]);

    // Call rec(12) to grow both frames and regs capacities past initial Vec sizes
    main.emit(Op::LoadUndef, &[5]);
    main.emit(Op::LoadInt, &[6, 12]);
    main.emit(Op::CallMethod, &[5, 2, 5, 6, 1]);
    main.emit(Op::Add, &[4, 4, 5]);

    // Copying Op::Call fcopy(7, 9)
    main.emit(Op::LoadInt, &[6, 7]);
    main.emit(Op::LoadInt, &[7, 9]);
    main.emit(Op::Call, &[5, 3, 6, 2]);
    main.emit(Op::Add, &[4, 4, 5]);
    main.emit(Op::Return, &[4]);

    // f0(): defines r1, r2, r3 before read -> skip_zero_from=1, def_prefix_len=3 (U17)
    let mut f0 = Function::new("", 4);
    f0.emit(Op::LoadInt, &[1, 1]);
    f0.emit(Op::LoadInt, &[2, 0]);
    f0.emit(Op::LoadInt, &[3, 0]);
    f0.emit(Op::Add, &[1, 1, 2]);
    f0.emit(Op::Add, &[1, 1, 3]);
    f0.emit(Op::Return, &[1]);

    // f3(a, b, c): return a + (b === undefined ? 100 : b) + (c === undefined ? 200 : c)
    let mut f3 = Function::new("", 8);
    f3.emit(Op::LoadUndef, &[4]);
    f3.emit(Op::StrictEq, &[5, 2, 4]);
    let j1 = f3.emit_wide(Op::JumpIfFalse, &[5, 0]);
    f3.emit(Op::LoadInt, &[2, 100]);
    let t1 = f3.code.len() as u32;
    patch_jif(&mut f3, j1, t1);
    f3.emit(Op::StrictEq, &[5, 3, 4]);
    let j2 = f3.emit_wide(Op::JumpIfFalse, &[5, 0]);
    f3.emit(Op::LoadInt, &[3, 200]);
    let t2 = f3.code.len() as u32;
    patch_jif(&mut f3, j2, t2);
    f3.emit(Op::Add, &[6, 1, 2]);
    f3.emit(Op::Add, &[6, 6, 3]);
    f3.emit(Op::Return, &[6]);

    // rec(n): n === 0 ? 1 : 1 + rec(n - 1)
    let mut rec = Function::new("", 6);
    rec.emit(Op::LoadInt, &[2, 0]);
    rec.emit(Op::StrictEq, &[3, 1, 2]);
    let jbase = rec.emit_wide(Op::JumpIfFalse, &[3, 0]);
    rec.emit(Op::LoadInt, &[4, 1]);
    rec.emit(Op::Return, &[4]);
    let recur = rec.code.len() as u32;
    patch_jif(&mut rec, jbase, recur);
    rec.emit(Op::LoadInt, &[2, 1]);
    rec.emit(Op::Sub, &[4, 1, 2]);
    rec.emit(Op::LoadClosure, &[2]);
    rec.emit(Op::LoadUndef, &[3]);
    rec.emit(Op::CallMethod, &[3, 2, 3, 4, 1]);
    rec.emit(Op::LoadInt, &[2, 1]);
    rec.emit(Op::Add, &[3, 3, 2]);
    rec.emit(Op::Return, &[3]);

    // fcopy(a, b): return a + b (note Op::Call has no receiver: r0=a, r1=b)
    let mut fcopy = Function::new("", 4);
    fcopy.emit(Op::Add, &[2, 0, 1]);
    fcopy.emit(Op::Return, &[2]);

    let artifact = BytecodeArtifact::new(vec![main, f0, f3, rec, fcopy]);
    let code = Realm::verify_bytecode(&artifact.encode()).unwrap();

    let run = |core: Core, fuel: u64| {
        let mut r = Realm::new(
            Limits {
                call_fuel: fuel,
                ..Default::default()
            },
            Default::default(),
        )
        .with_core(core);
        r.load(code.clone()).unwrap();
        let out = r.start_call("main", &[], &[], &Shape::Number, &mut NoHost);
        (format!("{out:?}"), r.fuel_spent(), r.charged_bytes())
    };
    let expected = run(Core::Safe, 100_000);
    assert!(
        expected.0.contains("401"),
        "unexpected answer: {expected:?}"
    );
    for core in [Core::All, Core::Ptrs, Core::Regs] {
        assert_eq!(run(core, 100_000), expected, "core {core:?} differed");
    }
    // Fuel cuts inside nested windowed/copying calls
    for fuel in [
        0,
        5,
        15,
        35,
        65,
        95,
        expected.1.saturating_sub(1),
        expected.1,
    ] {
        assert_eq!(run(Core::All, fuel), run(Core::Safe, fuel), "fuel {fuel}");
    }
}

#[test]
fn miri_alloc_fast_paths_and_schedule11() {
    // Direct BytecodeArtifact (fast under Miri) covering NewObject, SetProp AddSlot
    // (in-place + realloc), NewArray + ArrayPush template/tail (V2), SetElem, GetElem,
    // HasProperty, GetProp .length, IteratorStep, and NewCell/StoreCell.
    let mut main = Function::new("main", 10);
    main.sites = 4;
    // Loop i = 0..3 so AddSlot, keyed cache, and template array all warm and hit.
    main.emit(Op::LoadInt, &[0, 0]); // r0 = i
    main.emit(Op::LoadInt, &[1, 3]); // r1 = limit
    main.emit(Op::LoadInt, &[2, 0]); // r2 = sum
    let loop_pc = main.code.len() as u32;
    main.emit(Op::Lt, &[3, 0, 1]);
    let jmp = main.emit_wide(Op::JumpIfFalse, &[3, 0]);
    // Empty object + AddSlot ("a" in-place, "b" realloc) + keyed GetElem + HasProperty
    main.emit(Op::NewObject, &[4, 0]);
    main.emit(Op::SetProp, &[4, 0, 0, 0]); // o.a = i
    main.emit(Op::SetProp, &[4, 1, 1, 1]); // o.b = 3
    main.emit(Op::LoadConst, &[5, 0]); // "a"
    main.emit(Op::GetElem, &[6, 4, 5]); // o["a"]
    main.emit(Op::Add, &[2, 2, 6]);
    main.emit(Op::HasProperty, &[6, 5, 4]); // "a" in o
    main.emit(Op::Add, &[2, 2, 6]);
    // Template array [1, 2, 3, 4] + SetElem + GetProp .length + IteratorStep
    main.emit(Op::NewArray, &[7]);
    main.emit(Op::LoadInt, &[8, 1]);
    main.emit(Op::ArrayPush, &[7, 8]);
    main.emit(Op::LoadInt, &[8, 2]);
    main.emit(Op::ArrayPush, &[7, 8]);
    main.emit(Op::LoadInt, &[8, 3]);
    main.emit(Op::ArrayPush, &[7, 8]);
    main.emit(Op::LoadInt, &[8, 4]);
    main.emit(Op::ArrayPush, &[7, 8]);
    main.emit(Op::LoadInt, &[8, 0]);
    main.emit(Op::SetElem, &[7, 8, 0]); // a[0] = i
    main.emit(Op::GetProp, &[6, 7, 2, 2]); // a.length
    main.emit(Op::Add, &[2, 2, 6]);
    main.emit(Op::LoadInt, &[8, 0]);
    main.emit(Op::IteratorStep, &[6, 7, 8, 9]);
    main.emit(Op::Add, &[2, 2, 6]);
    // NewCell + StoreCell
    main.emit(Op::NewCell, &[8, 0]);
    main.emit(Op::StoreCell, &[8, 1]);
    // i += 1
    main.emit(Op::LoadInt, &[8, 1]);
    main.emit(Op::Add, &[0, 0, 8]);
    main.emit_wide(Op::Jump, &[loop_pc]);
    let after = main.code.len() as u32;
    patch_jif(&mut main, jmp, after);
    main.emit(Op::Return, &[2]);

    let mut artifact = BytecodeArtifact::new(vec![main]);
    artifact.constants = vec![
        exact_js_vm_api::bytecode::Constant::String(b"a".to_vec()),
        exact_js_vm_api::bytecode::Constant::String(b"b".to_vec()),
        exact_js_vm_api::bytecode::Constant::String(b"length".to_vec()),
    ];
    artifact.shapes = vec![vec![]];
    let code = Realm::verify_bytecode(&artifact.encode()).unwrap();

    for variant in [exact_js_vm::VARIANT_NONE, exact_js_vm::VARIANT_SCHEDULE_11] {
        let run = |core: Core| {
            let mut r = Realm::new(Limits::default(), Default::default())
                .with_core(core)
                .with_alloc_variant(variant);
            r.load(code.clone()).unwrap();
            let out = r.start_call("main", &[], &[], &Shape::Number, &mut NoHost);
            let snap = r.snapshot().unwrap();
            let mut fork = Realm::fork(&snap)
                .unwrap()
                .with_core(core)
                .with_alloc_variant(variant);
            let out2 = fork.start_call("main", &[], &[], &Shape::Number, &mut NoHost);
            (
                format!("{out:?}|{out2:?}"),
                fork.fuel_spent(),
                fork.charged_bytes(),
            )
        };
        let expected = run(Core::Safe);
        for core in [Core::All, Core::Ptrs] {
            assert_eq!(
                run(core),
                expected,
                "miri alloc fast path mismatch core={core:?} variant={variant}"
            );
        }
    }
}

#[test]
fn miri_moving_gc_handles_v22_and_snapshot_mutate_restore() {
    let code = build_full_coverage_module();
    let variants = [
        exact_js_vm::VARIANT_NONE,
        exact_js_vm::VARIANT_H1_ARENA,
        exact_js_vm::VARIANT_H1_ARENA | exact_js_vm::VARIANT_H1_BATCH_CHARGE,
    ];
    for variant in variants {
        let run = |core: Core| {
            let mut r = Realm::new(Limits::default(), Default::default())
                .with_core(core)
                .with_alloc_variant(variant);
            r.load(code.clone()).unwrap();
            assert_eq!(
                r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost),
                CallOutcome::Settled(Ok(Value::Unit))
            );
            #[cfg(debug_assertions)]
            r.set_gc_stress(true);
            let v0 = r.start_call(
                "main",
                &[Value::Number(1.0)],
                &[Shape::Number],
                &Shape::Number,
                &mut NoHost,
            );
            let snap = r.snapshot().unwrap();
            // Mutate and copying-collect the live heap before encoding/forking/restoring.
            let v1 = r.start_call(
                "main",
                &[Value::Number(9.0)],
                &[Shape::Number],
                &Shape::Number,
                &mut NoHost,
            );
            let encoded = Realm::encode_snapshot(&snap);
            let mut forked = Realm::fork(&snap)
                .unwrap()
                .with_core(core)
                .with_alloc_variant(variant);
            let mut restored = Realm::from_checkpoint(&encoded, Limits::default())
                .unwrap()
                .with_core(core)
                .with_alloc_variant(variant);
            #[cfg(debug_assertions)]
            {
                forked.set_gc_stress(true);
                restored.set_gc_stress(true);
            }
            let vf = forked.start_call(
                "main",
                &[Value::Number(2.0)],
                &[Shape::Number],
                &Shape::Number,
                &mut NoHost,
            );
            let vr = restored.start_call(
                "main",
                &[Value::Number(2.0)],
                &[Shape::Number],
                &Shape::Number,
                &mut NoHost,
            );
            assert_eq!(vf, vr, "fork vs restore mismatch variant={variant}");
            assert_ne!(v1, vf);
            (
                format!("{v0:?}|{v1:?}|{vf:?}"),
                r.fuel_spent(),
                forked.fuel_spent(),
                forked.charged_bytes(),
                restored.charged_bytes(),
            )
        };
        let expected = run(Core::Safe);
        assert_eq!(
            run(Core::All),
            expected,
            "miri moving GC + snapshot mismatch variant={variant}"
        );
    }
}

#[test]
fn miri_g1_in_place_generator_across_moving_gc() {
    // Hand-assembled verified generator module:
    // Constants:
    //   0: "\0generatorFunction"  1: "\0generatorStart"  2: "\0yield"
    //   3: "next"  4: "value"  5: "x"
    // Func 0: gen_body(this, seed) -> yields twice while allocating objects/arrays
    //   and calling helper(n) across moving GC (`gc_stress`).
    // Func 1: helper(x) -> x + 5
    // Func 2: main(start) -> creates generator, drives 2 yields + return, sums results.
    let mut gen = Function::new("gen_body", 12);
    gen.sites = 2;
    gen.emit(Op::CoreGlobal, &[2, 1]); // r2 = \0generatorStart
    gen.emit(Op::Call, &[3, 2, 0, 0]); // suspend initial generator
                                       // Inside resumed in-place frame: allocate object + set field + call helper
    gen.emit(Op::NewObject, &[4, 0]);
    gen.emit(Op::SetProp, &[4, 5, 1, 0]); // o.x = seed (r1)
    gen.emit(Op::NewArray, &[5]);
    gen.emit(Op::ArrayPush, &[5, 1]);
    gen.emit(Op::NewClosure, &[6, 1, 0, 0]); // helper
    gen.emit(Op::Move, &[7, 1]);
    gen.emit(Op::Call, &[8, 6, 7, 1]); // r8 = helper(seed)
                                       // First yield: yield r8 -> r9 receives resume arg
    gen.emit(Op::CoreGlobal, &[2, 2]); // r2 = \0yield
    gen.emit(Op::Move, &[10, 8]);
    gen.emit(Op::Call, &[9, 2, 10, 1]);
    // Allocate again after resume (moving K::Suspended while fp is live)
    gen.emit(Op::NewObject, &[11, 0]);
    gen.emit(Op::GetProp, &[10, 4, 5, 1]); // o.x
    gen.emit(Op::Add, &[10, 10, 9]);
    // Second yield: yield (o.x + arg1) -> r9 receives arg2
    gen.emit(Op::Call, &[9, 2, 10, 1]);
    gen.emit(Op::Add, &[10, 10, 9]);
    gen.emit(Op::Return, &[10]);

    let mut helper = Function::new("helper", 4);
    helper.emit(Op::LoadInt, &[1, 5]);
    helper.emit(Op::Add, &[2, 0, 1]);
    helper.emit(Op::Return, &[2]);

    let mut init = Function::new("__init__", 8);
    init.emit(Op::NewObject, &[0, 0]);
    init.emit(Op::StoreGlobal, &[2, 0]);
    init.emit(Op::NewObject, &[0, 0]);
    init.emit(Op::StoreGlobal, &[3, 0]);
    init.emit(Op::NewObject, &[0, 0]);
    init.emit(Op::StoreGlobal, &[4, 0]); // global[4] = well-known symbol registry
    init.emit(Op::LoadConst, &[1, 6]); // r1 = "" (name)
    init.emit(Op::LoadConst, &[2, 6]); // r2 = "" (source)
    init.emit_wide(Op::NewFunction, &[3, 0, 1, 2, 2]); // r3 = gen_body closure
    init.emit(Op::LoadBool, &[4, 0]); // r4 = false (sync generator)
    init.emit(Op::CoreGlobal, &[5, 0]); // r5 = \0generatorFunction
    init.emit(Op::Call, &[4, 5, 3, 2]); // r4 = generator function
    init.emit(Op::StoreGlobal, &[5, 4]); // global[5] = generator function
    init.emit(Op::LoadUndef, &[6]);
    init.emit(Op::Return, &[6]);

    let mut main = Function::new("main", 16);
    main.sites = 6;
    main.emit(Op::LoadGlobal, &[4, 5]); // r4 = generator function
                                        // Call generator function with receiver=undef (r5), arg0=start (r6)
    main.emit(Op::LoadUndef, &[5]);
    main.emit(Op::Move, &[6, 0]);
    main.emit(Op::CallMethod, &[7, 4, 5, 6, 1]); // r7 = g
                                                 // Step 1: r8 = g.next()
    main.emit(Op::GetProp, &[8, 7, 3, 0]); // g.next
    main.emit(Op::Move, &[9, 7]);
    main.emit(Op::CallMethod, &[10, 8, 9, 10, 0]); // r10 = res1
    main.emit(Op::GetProp, &[11, 10, 4, 1]); // r11 = res1.value
                                             // Step 2: g.next(10)
    main.emit(Op::GetProp, &[8, 7, 3, 2]); // g.next (hits gen_next_cache!)
    main.emit(Op::Move, &[9, 7]);
    main.emit(Op::LoadInt, &[10, 10]);
    main.emit(Op::CallMethod, &[12, 8, 9, 10, 1]); // r12 = res2
    main.emit(Op::GetProp, &[13, 12, 4, 3]); // r13 = res2.value
    main.emit(Op::Add, &[11, 11, 13]);
    // Step 3: g.next(20) (completes generator)
    main.emit(Op::GetProp, &[8, 7, 3, 4]);
    main.emit(Op::Move, &[9, 7]);
    main.emit(Op::LoadInt, &[10, 20]);
    main.emit(Op::CallMethod, &[12, 8, 9, 10, 1]);
    main.emit(Op::GetProp, &[13, 12, 4, 5]);
    main.emit(Op::Add, &[11, 11, 13]);
    main.emit(Op::Return, &[11]);

    let mut artifact = BytecodeArtifact::new(vec![gen, helper, init, main]);
    artifact.globals = 6;
    artifact.constants = vec![
        Constant::String(b"\0generatorFunction".to_vec()),
        Constant::String(b"\0generatorStart".to_vec()),
        Constant::String(b"\0yield".to_vec()),
        Constant::String(b"next".to_vec()),
        Constant::String(b"value".to_vec()),
        Constant::String(b"x".to_vec()),
        Constant::String(b"".to_vec()),
    ];
    artifact.shapes = vec![vec![]];
    let code = Realm::verify_bytecode(&artifact.encode()).unwrap();

    for variant in [
        exact_js_vm::VARIANT_NONE,
        exact_js_vm::VARIANT_G1_IN_PLACE,
        exact_js_vm::VARIANT_ALL_OPT_IN,
    ] {
        let run = |core: Core| {
            let mut r = Realm::new(Limits::default(), Default::default())
                .with_core(core)
                .with_alloc_variant(variant);
            r.load(code.clone()).unwrap();
            assert_eq!(
                r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost),
                CallOutcome::Settled(Ok(Value::Unit))
            );
            #[cfg(debug_assertions)]
            r.set_gc_stress(true);
            let out = r.start_call(
                "main",
                &[Value::Number(7.0)],
                &[Shape::Number],
                &Shape::Number,
                &mut NoHost,
            );
            (format!("{out:?}"), r.fuel_spent())
        };
        let expected = run(Core::Safe);
        assert!(
            expected.0.contains("66"),
            "unexpected G1 miri result: {expected:?}"
        );
        assert_eq!(
            run(Core::All),
            expected,
            "miri G1 in-place generator mismatch variant={variant}"
        );
    }
}
