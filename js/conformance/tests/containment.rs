#![forbid(unsafe_code)]
use exact_js_conformance::{module, LocalHost};
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
fn invoke(r: &mut Realm, name: &str) -> CallOutcome {
    r.start_call(name, &[], &[], &Shape::Unit, &mut LocalHost)
}
fn probe(src: &str, limits: Limits, kind: LimitKind) {
    let src = format!("export function main(){{{src}}}");
    let mut r = module(&src, Mode::Module, limits).unwrap();
    let stamp = r.generation();
    assert_eq!(
        invoke(&mut r, "main"),
        CallOutcome::Settled(Err(Failure::Limit(kind)))
    );
    assert!(r.is_retired() && r.generation() != stamp && r.charged_bytes() <= limits.heap_bytes);
    assert!(
        matches!(invoke(&mut r,"main"),CallOutcome::Settled(Err(Failure::Refused(e))) if e.code=="Retired")
    );
    let mut other = module("export function main(){}", Mode::Module, limits).unwrap();
    assert_eq!(
        invoke(&mut other, "main"),
        CallOutcome::Settled(Ok(Value::Unit))
    );
}
#[test]
fn seeded_fuel_bypasses_finally() {
    probe(
        "try{while(true){}}finally{return 7}",
        Limits {
            call_fuel: 5000,
            ..Default::default()
        },
        LimitKind::Fuel,
    )
}
#[test]
fn seeded_byte_cap_growth() {
    probe(
        "let rows=[];while(true){rows.push({row:rows.length,payload:'x'.repeat(123)})}",
        Limits {
            heap_bytes: 512 << 10,
            call_fuel: 100_000_000,
            ..Default::default()
        },
        LimitKind::Heap,
    )
}
#[test]
fn seeded_byte_cap_before_backing_allocation() {
    for kind in ["ArrayBuffer", "Uint8Array"] {
        probe(
            &format!("new {kind}(16777216)"),
            Limits {
                heap_bytes: 4 << 20,
                ..Default::default()
            },
            LimitKind::Heap,
        )
    }
}
#[test]
fn seeded_byte_cap_sparse_pages() {
    let limits = Limits {
        heap_bytes: 4 << 20,
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let pages = 12;
    let mut r = Realm::with_builtins(
        limits,
        Default::default(),
        &exact_js_typed_arrays::TypedArrays,
    );
    r.load(Realm::verify_bytecode(&exact_js_vm_fixtures::sparse(pages).encode()).unwrap())
        .unwrap();
    for class in ["fill96", "fill128"] {
        assert_eq!(invoke(&mut r, class), CallOutcome::Settled(Ok(Value::Unit)))
    }
    let pinned = 2 * pages as usize * 16384;
    let n = (limits.heap_bytes - r.charged_bytes() + pinned / 2) as f64;
    let mut cleared = Realm::fork(&r.snapshot().unwrap()).unwrap();
    assert_eq!(
        invoke(&mut cleared, "clear"),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let allocate = |r: &mut Realm| {
        r.start_call(
            "buffer",
            &[Value::Number(n)],
            &[Shape::Number],
            &Shape::Number,
            &mut LocalHost,
        )
    };
    assert_eq!(
        allocate(&mut cleared),
        CallOutcome::Settled(Ok(Value::Number(n)))
    );
    assert_eq!(
        allocate(&mut r),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap)))
    );
    assert!(r.is_retired() && r.charged_bytes() >= pinned);
}
#[test]
fn seeded_fuel_and_catchable_depth() {
    let mut r=module("function f(){return f()}export function main(){try{f()}catch(e){return e instanceof RangeError}return false}",Mode::Module,Limits{call_fuel:3_000_000,..Default::default()}).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Bool, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    probe(
        "function f(){try{f()}catch{f()}}f()",
        Limits {
            call_fuel: 900_000,
            ..Default::default()
        },
        LimitKind::Fuel,
    )
}
