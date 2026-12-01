//! The floor behind the engine interface keeps the contract a host can
//! observe: a turn's outcome, the request and generation discipline,
//! retirement on a limit, what a thrown handle reads, and an image that
//! restores to a realm answering as the original does.
use exact_js_floor::realm::{FloorProgram, FloorRealm};
use exact_js_vm_api::*;

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("no host operation is expected")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err("no host".into())
    }
}

fn program(source: &str) -> FloorProgram {
    let m =
        exact_js_syntax::parse(source, exact_js_syntax::Mode::Module, &Default::default()).unwrap();
    FloorProgram::new(exact_js_compile::compile_artifact(&m).unwrap()).unwrap()
}

fn realm(source: &str, limits: Limits) -> FloorRealm {
    let mut r = FloorRealm::new(limits, Default::default());
    r.load(program(source)).unwrap();
    r
}

const SOURCE: &str = "
let n = 0;
export function add(k) { n += k; return n; }
export function pair(a) { return { a, b: [a, a + 1], c: null }; }
export function fail(m) { throw new TypeError(m); }
export function later() { return Promise.resolve(7); }
export function spin() { for (;;) {} }
export function grow() { const a = []; for (;;) a.push([1, 2, 3, 4]); }
const made = (x) => x + 1;
export function source() { return made.toString(); }
";

fn call(
    r: &mut FloorRealm,
    f: &str,
    args: &[Value],
    shapes: &[Shape],
    answer: &Shape,
) -> CallOutcome {
    r.start_call(f, args, shapes, answer, &mut NoHost)
}

#[test]
fn answers_by_shape_and_keeps_state_across_calls() {
    let mut r = realm(SOURCE, Limits::default());
    let n = |r: &mut FloorRealm, k: f64| {
        call(
            r,
            "add",
            &[Value::Number(k)],
            &[Shape::Number],
            &Shape::Number,
        )
    };
    assert_eq!(n(&mut r, 2.0), CallOutcome::Settled(Ok(Value::Number(2.0))));
    assert_eq!(n(&mut r, 3.0), CallOutcome::Settled(Ok(Value::Number(5.0))));
    let shape = Shape::Record(vec![
        ("a".into(), Shape::Number),
        ("b".into(), Shape::List(Box::new(Shape::Number))),
        ("c".into(), Shape::Option(Box::new(Shape::String))),
    ]);
    let want = Value::record(vec![
        Value::Number(4.0),
        Value::list(vec![Value::Number(4.0), Value::Number(5.0)]),
        Value::Option(None),
    ]);
    assert_eq!(
        call(
            &mut r,
            "pair",
            &[Value::Number(4.0)],
            &[Shape::Number],
            &shape
        ),
        CallOutcome::Settled(Ok(want))
    );
    // A promise the call's own microtasks settle answers at once.
    assert_eq!(
        call(&mut r, "later", &[], &[], &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(7.0)))
    );
    assert!(matches!(
        call(&mut r, "nothing", &[], &[], &Shape::Unit),
        CallOutcome::Settled(Err(Failure::Refused(Refusal { code, .. }))) if code == "Export"
    ));
    assert!(r.fuel_spent() > 0);
}

#[test]
fn a_thrown_handle_reads_until_the_next_turn() {
    let mut r = realm(SOURCE, Limits::default());
    let out = call(
        &mut r,
        "fail",
        &[Value::from("m1")],
        &[Shape::String],
        &Shape::Unit,
    );
    let CallOutcome::Settled(Err(Failure::Thrown(thrown))) = out else {
        panic!("{out:?}")
    };
    let handle = thrown.handle.clone().unwrap();
    assert_eq!(r.thrown_error_class(&handle), Ok(Some("TypeError".into())));
    assert_eq!(
        r.read_thrown(&handle, Some("message"), &Shape::String),
        Ok(Some(Value::from("m1")))
    );
    // The next turn releases it.
    call(
        &mut r,
        "add",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::Number,
    );
    assert!(r
        .read_thrown(&handle, Some("message"), &Shape::String)
        .is_err());
    let out = call(
        &mut r,
        "fail",
        &[Value::from("m2")],
        &[Shape::String],
        &Shape::Unit,
    );
    let CallOutcome::Settled(Err(Failure::Thrown(thrown))) = out else {
        panic!("{out:?}")
    };
    let handle = thrown.handle.unwrap();
    assert_eq!(r.release_thrown(&handle), Ok(()));
    assert!(r.release_thrown(&handle).is_err());
}

#[test]
fn a_limit_retires_the_realm_and_ends_its_generation() {
    for (f, limit, kind) in [
        (
            "spin",
            Limits {
                call_fuel: 100_000,
                ..Limits::default()
            },
            LimitKind::Fuel,
        ),
        (
            "grow",
            Limits {
                heap_bytes: 4 << 20,
                ..Limits::default()
            },
            LimitKind::Heap,
        ),
    ] {
        let mut r = realm(SOURCE, limit);
        let before = r.generation();
        assert_eq!(
            call(&mut r, f, &[], &[], &Shape::Unit),
            CallOutcome::Settled(Err(Failure::Limit(kind)))
        );
        assert!(r.is_retired());
        assert_ne!(r.generation(), before);
        assert!(matches!(
            call(&mut r, "add", &[Value::Number(1.0)], &[Shape::Number], &Shape::Number),
            CallOutcome::Settled(Err(Failure::Refused(Refusal { code, .. }))) if code == "Retired"
        ));
        assert!(r.snapshot().is_err());
    }
}

#[test]
fn a_completion_outside_the_generation_is_stale() {
    let mut r = realm(SOURCE, Limits::default());
    let g = r.generation();
    for (generation, request) in [(g, RequestId(1)), (Generation(g.0 + 1), RequestId(1))] {
        let turn = r.deliver(
            generation,
            request,
            Completion::Ok(HostValue::Null),
            &mut NoHost,
        );
        assert!(matches!(
            turn.failed,
            Some(Failure::Refused(Refusal { code, .. })) if code == "StaleCompletion"
        ));
    }
    // A call's record is not a request a host can complete.
    let turn = r.deliver(
        g,
        RequestId(1 << 60),
        Completion::Ok(HostValue::Null),
        &mut NoHost,
    );
    assert!(turn.failed.is_some());
    assert_eq!(r.step_task(&mut NoHost), TurnOutcome::default());
}

#[test]
fn an_image_restores_to_a_realm_that_answers_alike() {
    let mut r = realm(SOURCE, Limits::default());
    call(
        &mut r,
        "add",
        &[Value::Number(5.0)],
        &[Shape::Number],
        &Shape::Number,
    );
    let image = FloorRealm::encode_snapshot(&r.snapshot().unwrap());
    let again = FloorRealm::encode_snapshot(&r.snapshot().unwrap());
    assert_eq!(image.bytes, again.bytes);
    let mut restored = r
        .restore_in_session(&image, Limits::default(), None)
        .unwrap();
    assert!(restored.generation() > r.generation());
    let mut checkpoint = FloorRealm::from_checkpoint(&image, Limits::default()).unwrap();
    let mut fork = FloorRealm::fork(&r.snapshot().unwrap()).unwrap();
    for realm in [&mut r, &mut restored, &mut checkpoint, &mut fork] {
        assert_eq!(
            call(
                realm,
                "add",
                &[Value::Number(1.0)],
                &[Shape::Number],
                &Shape::Number
            ),
            CallOutcome::Settled(Ok(Value::Number(6.0)))
        );
    }
    // A function made before the image keeps its source text.
    let text = call(&mut r, "source", &[], &[], &Shape::String);
    assert_eq!(text, CallOutcome::Settled(Ok(Value::from("(x) => x + 1"))));
    for realm in [&mut restored, &mut checkpoint, &mut fork] {
        assert_eq!(call(realm, "source", &[], &[], &Shape::String), text);
    }
    let restored_image = FloorRealm::encode_snapshot(&restored.snapshot().unwrap());
    let original_image = FloorRealm::encode_snapshot(&r.snapshot().unwrap());
    assert_eq!(restored_image.bytes, original_image.bytes);
    // An image of another format, or one whose digest does not hold, is
    // refused.
    let mut forged = image.clone();
    forged.bytes[20] ^= 1;
    assert!(FloorRealm::from_checkpoint(&forged, Limits::default()).is_err());
    let other = EncodedSnapshot {
        bytes: b"EXJSIMAGE".to_vec(),
        digest: [0; 32],
    };
    assert!(FloorRealm::from_checkpoint(&other, Limits::default()).is_err());
}

#[test]
fn a_shared_buffer_is_kept_until_detached() {
    let mut r = realm(
        "export function sum(b) { let s = 0; for (const x of new Uint8Array(b)) s += x; return s; }",
        Limits::default(),
    );
    let h = r
        .share_buffer(std::sync::Arc::from(&[1u8, 2, 3][..]))
        .unwrap();
    assert_eq!(r.detach(h), Ok(()));
    assert!(r.detach(BufferHandle(h.0 + 1)).is_err());
}

#[test]
fn verified_bytes_load_as_the_artifact_does() {
    let m =
        exact_js_syntax::parse(SOURCE, exact_js_syntax::Mode::Module, &Default::default()).unwrap();
    let artifact = exact_js_compile::compile_artifact(&m).unwrap();
    let program = FloorRealm::verify_bytecode(&artifact.encode()).unwrap();
    assert_eq!(program.artifact().encode(), artifact.encode());
    let mut r = FloorRealm::new(Limits::default(), Default::default());
    r.load(program.clone()).unwrap();
    assert!(r.load(program).is_err());
    assert!(FloorRealm::verify_bytecode(b"EXJS").is_err());
}

/// A program that makes more names than the permanent area holds stops at
/// the heap limit (it aborted the process), and a record grown key by key
/// is not quadratic in its keys (20,000 keys took 9.6 s).
#[test]
fn a_program_of_many_names_stops_at_the_heap_limit() {
    let source =
        "export function grow(n) { const o = {}; for (let i = 0; i < n; i++) o['key' + i] = i; \
                  return Object.keys(o).length; }";
    let limits = Limits {
        call_fuel: 1 << 40,
        heap_bytes: 1 << 30,
        ..Limits::default()
    };
    let mut r = realm(source, limits);
    let t = std::time::Instant::now();
    assert_eq!(
        call(
            &mut r,
            "grow",
            &[Value::Number(100_000.0)],
            &[Shape::Number],
            &Shape::Number
        ),
        CallOutcome::Settled(Ok(Value::Number(100_000.0)))
    );
    assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    let mut r = realm(source, limits);
    assert_eq!(
        call(
            &mut r,
            "grow",
            &[Value::Number(1_500_000.0)],
            &[Shape::Number],
            &Shape::Number
        ),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap)))
    );
    assert!(r.is_retired());
}
