#![forbid(unsafe_code)]
use exact_js_vm::Realm;
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Op},
    CallOutcome, Host, HostArg, HostValue, JsRealm, Limits, RequestId, Shape, Value,
};

#[allow(
    unused_variables,
    unused_mut,
    unused_assignments,
    dead_code,
    unreachable_code
)]
mod selftest_aot {
    include!(concat!(env!("OUT_DIR"), "/aot_selftest.rs"));
}

const SELFTEST_BC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/aot-selftest.bc"));
static SELFTEST_MODS: &[&exact_js_vm::aot::CompiledModule] = &[&selftest_aot::AOT_SELFTEST];

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect");
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected sync host op {op}");
    }
}

fn run_export(r: &mut Realm, name: &str, args: &[Value], shapes: &[Shape], ans: &Shape) -> Value {
    match r.start_call(name, args, shapes, ans, &mut NoHost) {
        CallOutcome::Settled(Ok(v)) => v,
        other => panic!("{name}: {other:?}"),
    }
}

#[test]
fn aot_matches_interpreter_answer_fuel_charge_and_snapshot_digest() {
    let code = Realm::verify_bytecode(SELFTEST_BC).unwrap();
    let limits = Limits {
        heap_bytes: 16 << 20,
        call_fuel: 10_000_000,
        ..Default::default()
    };

    // Initialize once and fork/restore so both engines start from the identical
    // turn-boundary image (isolating dead-temporary GC timing during __init__).
    let mut base = Realm::new(limits, Default::default());
    base.load(code.clone()).unwrap();
    assert_eq!(
        run_export(&mut base, "__init__", &[], &[], &Shape::Unit),
        Value::Unit
    );
    let init_snap = Realm::encode_snapshot(&base.snapshot().unwrap());

    let mut interp = Realm::from_checkpoint(&init_snap, limits).unwrap();
    assert_eq!(interp.compiled_function_count(), 0);
    let interp_ans = run_export(&mut interp, "main", &[], &[], &Shape::Number);
    let interp_fuel = interp.fuel_spent();
    let interp_charge = interp.charged_bytes();
    let interp_snap = Realm::encode_snapshot(&interp.snapshot().unwrap());

    let mut aot = Realm::from_checkpoint(&init_snap, limits)
        .unwrap()
        .with_compiled(SELFTEST_MODS);
    assert!(
        aot.compiled_function_count() >= 5,
        "expected compiled functions bound, got {}",
        aot.compiled_function_count()
    );
    let aot_ans = run_export(&mut aot, "main", &[], &[], &Shape::Number);
    let aot_fuel = aot.fuel_spent();
    let aot_charge = aot.charged_bytes();
    let aot_snap = Realm::encode_snapshot(&aot.snapshot().unwrap());

    assert_eq!(aot_ans, interp_ans, "answers must match exactly");
    assert_eq!(aot_fuel, interp_fuel, "fuel_spent must match exactly");
    if std::env::var_os("EXACT_JS_GC_STRESS").is_none() {
        assert_eq!(
            aot_charge, interp_charge,
            "charged_bytes must match exactly"
        );
        assert_eq!(
            aot_snap.digest, interp_snap.digest,
            "turn-boundary snapshot digest must match byte for byte"
        );
    }

    // Also run __init__ + main entirely in AOT and verify exact answer and
    // identical per-call fuel for main.
    let mut full_aot = Realm::new(limits, Default::default()).with_compiled(SELFTEST_MODS);
    full_aot.load(code).unwrap();
    run_export(&mut full_aot, "__init__", &[], &[], &Shape::Unit);
    let before = full_aot.fuel_spent();
    let full_ans = run_export(&mut full_aot, "main", &[], &[], &Shape::Number);
    assert_eq!(full_ans, interp_ans);
    assert_eq!(
        full_aot.fuel_spent() - before,
        interp_fuel - base.fuel_spent(),
        "main call fuel must match interpreter to the unit"
    );
}

#[test]
fn aot_generator_suspends_snapshots_and_resumes_interchangeably() {
    let code = Realm::verify_bytecode(SELFTEST_BC).unwrap();
    let limits = Limits {
        heap_bytes: 16 << 20,
        call_fuel: 10_000_000,
        ..Default::default()
    };

    let mut base = Realm::new(limits, Default::default());
    base.load(code).unwrap();
    run_export(&mut base, "__init__", &[], &[], &Shape::Unit);
    let init_snap = Realm::encode_snapshot(&base.snapshot().unwrap());

    // Start and step a generator in AOT, snapshot at a turn boundary.
    let mut aot = Realm::from_checkpoint(&init_snap, limits)
        .unwrap()
        .with_compiled(SELFTEST_MODS);
    let v0 = run_export(&mut aot, "startGen", &[], &[], &Shape::Number);
    let v1 = run_export(
        &mut aot,
        "stepGen",
        &[Value::Number(10.)],
        &[Shape::Number],
        &Shape::Number,
    );
    let aot_snap = Realm::encode_snapshot(&aot.snapshot().unwrap());

    // Do the exact same in the interpreter and compare snapshot digest.
    let mut interp = Realm::from_checkpoint(&init_snap, limits).unwrap();
    assert_eq!(
        v0,
        run_export(&mut interp, "startGen", &[], &[], &Shape::Number)
    );
    assert_eq!(
        v1,
        run_export(
            &mut interp,
            "stepGen",
            &[Value::Number(10.)],
            &[Shape::Number],
            &Shape::Number
        )
    );
    let interp_snap = Realm::encode_snapshot(&interp.snapshot().unwrap());
    assert_eq!(aot.fuel_spent(), interp.fuel_spent(), "gen fuel must match");
    if std::env::var_os("EXACT_JS_GC_STRESS").is_none() {
        assert_eq!(
            aot.charged_bytes(),
            interp.charged_bytes(),
            "gen charge must match"
        );
        assert_eq!(
            aot_snap.digest, interp_snap.digest,
            "suspended generator heap image must be byte-for-byte identical"
        );
    }

    // Restore the AOT-created suspended generator into an interpreter-only realm
    // (simulating an update or non-AOT target) and finish stepping it.
    let mut restored_interp = Realm::from_checkpoint(&aot_snap, limits).unwrap();
    let v2_interp = run_export(
        &mut restored_interp,
        "stepGen",
        &[Value::Number(20.)],
        &[Shape::Number],
        &Shape::Number,
    );
    let v2_aot = run_export(
        &mut aot,
        "stepGen",
        &[Value::Number(20.)],
        &[Shape::Number],
        &Shape::Number,
    );
    assert_eq!(v2_interp, v2_aot);
    assert_eq!(restored_interp.fuel_spent(), aot.fuel_spent());
}

#[test]
fn update_replaces_translated_function_with_bytecode_fallback() {
    let limits = Limits {
        heap_bytes: 16 << 20,
        call_fuel: 10_000_000,
        ..Default::default()
    };

    // 1. Full bundle update: helper() changes from `x * 3 + 1` to `x * 10 + 7`.
    let updated_src = r#"
        function helper(x) { return x * 10 + 7; }
        export function main() { return helper(5); }
    "#;
    let m = exact_js_syntax::parse(
        updated_src,
        exact_js_syntax::Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let art = exact_js_compile::compile_artifact(&m).unwrap();
    let updated_code = Realm::verify_bytecode(&art.encode()).unwrap();

    let mut realm = Realm::new(limits, Default::default()).with_compiled(SELFTEST_MODS);
    realm.load(updated_code).unwrap();
    assert_eq!(realm.compiled_function_count(), 0);
    run_export(&mut realm, "__init__", &[], &[], &Shape::Unit);
    assert_eq!(
        run_export(&mut realm, "main", &[], &[], &Shape::Number),
        Value::Number(57.)
    );

    // 2. Single-function bytecode patch preserving header_digest:
    // Patch `helper` (`LoadInt 3` -> `LoadInt 4`) and verify ONLY that function
    // falls back to bytecode while all other functions stay compiled.
    let mut patched = SELFTEST_BC.to_vec();
    let (_, orig_hdr, orig_hashes) =
        exact_js_vm_api::bytecode::artifact_digests(SELFTEST_BC).unwrap();
    let mut pos = 4 + 16;
    let nconst = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap());
    pos += 4;
    for _ in 0..nconst {
        let tag = patched[pos];
        pos += 1;
        if tag == 0 {
            pos += 8;
        } else {
            let l = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4 + l;
        }
    }
    let nshapes = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap());
    pos += 4;
    for _ in 0..nshapes {
        let nk = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4 + nk * 4;
    }
    let nfuncs = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap()) as usize;
    pos += 4;
    let mut patched_one = false;
    for _ in 0..nfuncs {
        let nl = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4 + nl + 12;
        let nh = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4 + nh * 16;
        let clen = u32::from_le_bytes(patched[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        let body = &mut patched[pos..pos + clen];
        if !patched_one {
            for i in 0..body.len().saturating_sub(2) {
                if body[i] == Op::LoadInt as u8 && body[i + 2] == 3 {
                    body[i + 2] = 4;
                    patched_one = true;
                    break;
                }
            }
        }
        pos += clen;
    }
    assert!(patched_one, "expected to patch helper LoadInt 3 -> 4");
    let (_, new_hdr, new_hashes) = exact_js_vm_api::bytecode::artifact_digests(&patched).unwrap();
    assert_eq!(orig_hdr, new_hdr);
    let changed = orig_hashes
        .iter()
        .zip(&new_hashes)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, 1);

    let patched_code = Realm::verify_bytecode(&patched).unwrap();
    let mut base_patched = Realm::new(limits, Default::default());
    base_patched.load(patched_code).unwrap();
    run_export(&mut base_patched, "__init__", &[], &[], &Shape::Unit);
    let patched_init = Realm::encode_snapshot(&base_patched.snapshot().unwrap());

    let mut partial = Realm::from_checkpoint(&patched_init, limits)
        .unwrap()
        .with_compiled(SELFTEST_MODS);
    assert_eq!(
        partial.compiled_function_count(),
        nfuncs - 1,
        "only the updated function falls back to interpreter; all others stay native"
    );
    let partial_ans = run_export(&mut partial, "main", &[], &[], &Shape::Number);

    let mut interp_patched = Realm::from_checkpoint(&patched_init, limits).unwrap();
    let interp_patched_ans = run_export(&mut interp_patched, "main", &[], &[], &Shape::Number);
    assert_eq!(partial_ans, interp_patched_ans);
    assert_eq!(partial.fuel_spent(), interp_patched.fuel_spent());

    let orig_code = Realm::verify_bytecode(SELFTEST_BC).unwrap();
    let mut orig_realm = Realm::new(limits, Default::default());
    orig_realm.load(orig_code).unwrap();
    run_export(&mut orig_realm, "__init__", &[], &[], &Shape::Unit);
    let orig_ans = run_export(&mut orig_realm, "main", &[], &[], &Shape::Number);
    assert_ne!(partial_ans, orig_ans);
    let _ = BytecodeArtifact::new(vec![]);
}
