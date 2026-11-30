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
