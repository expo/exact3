//! The clone of a `RegExp` asks the heap for room before it copies the
//! matcher's program (LLP 1189 §6.1): a clone that does not fit refuses
//! without the host allocating the bytes it would have copied. The reading
//! is the allocator's own, so this target is its own process.
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_structured_clone::StructuredClone;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{CallOutcome, Failure, JsRealm, Limits, Shape, Value};
#[path = "support/allocation_counter.rs"]
mod counter;
use counter::{LIVE, PEAK};
use std::sync::atomic::Ordering::Relaxed;

const SOURCE: &str = "
    let source;
    export function setup() { source = new RegExp('abcdefghij'.repeat(20000)); }
    export function main() { structuredClone(source); return 'cloned'; }";

fn fresh(limits: Limits) -> Realm {
    Realm::with_builtins(limits, Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
        .with_structured_clone(&StructuredClone)
}

/// What `main` answers in a realm restored at `heap_bytes`, whether it left
/// the realm retired, and the most the host's live allocation grew during
/// the call.
fn clone_at(image: &exact_js_vm_api::EncodedSnapshot, heap_bytes: usize) -> (String, bool, usize) {
    let limits = Limits {
        heap_bytes,
        ..Limits::default()
    };
    let mut realm =
        Realm::from_checkpoint_with_providers(image, limits, fresh(limits).providers()).unwrap();
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let answer = match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        CallOutcome::Settled(Err(Failure::Limit(kind))) => format!("limit {kind:?}"),
        other => format!("{other:?}"),
    };
    let grew = PEAK.load(Relaxed).saturating_sub(before);
    (answer, realm.is_retired(), grew)
}

/// The seed is the clone that fits, which the same reading sees copy the
/// program: a walk that copied before it asked would grow as much on its
/// way to the refusal.
#[test]
fn seeded_a_regexp_clone_that_does_not_fit_copies_no_matcher_program() {
    let module = parse(SOURCE, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let mut realm = fresh(Limits::default());
    realm.load(code).unwrap();
    assert_eq!(
        realm.start_call("setup", &[], &[], &Shape::Unit, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let image = Realm::encode_snapshot(&realm.snapshot().unwrap());
    let floor = realm.charged_bytes();
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::str("cloned")))
    );
    // What the clone adds to the charge is the program and little else.
    let program = realm.charged_bytes() - floor;
    assert!(program > 100_000, "{program}");

    let (answer, retired, grew) = clone_at(&image, Limits::default().heap_bytes);
    assert_eq!((answer.as_str(), retired), ("cloned", false));
    assert!(grew >= program / 2, "the copy grew the host by {grew}");

    for room in [program / 8, program / 2, program * 7 / 8] {
        let (answer, retired, grew) = clone_at(&image, floor + room);
        assert_eq!((answer.as_str(), retired), ("limit Heap", true), "{room}");
        assert!(
            grew < program / 4,
            "refused with {room} of {program} to spare, after the host grew by {grew}"
        );
    }
}
