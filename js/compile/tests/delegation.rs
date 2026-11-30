//! `yield*` over the realm's own generators answers as the generic route:
//! a throw, a return and a throw sent through, re-entry, an inner generator
//! completed from outside, depth, native callers, `done` reads of a result
//! passed up through several generators, and a `next` that is not the
//! realm's own.
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, Host, HostArg, HostValue, JsRealm, Limits, RequestId};
use exact_plan::Value;

struct Local;

impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

const SOURCE: &str = r#"

export function innerThrowCaughtByOuter() {
    const log = [];
    function* inner() { yield 1; throw new Error("boom"); }
    function* outer() { try { yield* inner(); } catch (e) { log.push("caught " + e.message); yield 9; } }
    const g = outer();
    for (const v of g) log.push(v);
    return log.join(",");
}
export function returnWhileDelegating() {
    const log = [];
    function* inner() { try { yield 1; yield 2; } finally { log.push("inner finally"); } }
    function* outer() { try { const r = yield* inner(); log.push("r " + r); } finally { log.push("outer finally"); } }
    const g = outer();
    log.push(g.next().value);
    const r = g.return(7);
    log.push(r.value + " " + r.done);
    log.push(JSON.stringify(g.next()));
    return log.join(",");
}
export function throwWhileDelegating() {
    const log = [];
    function* inner() { try { yield 1; } catch (e) { log.push("inner caught " + e); yield 5; } return 6; }
    function* outer() { const r = yield* inner(); log.push("r " + r); yield r + 1; }
    const g = outer();
    log.push(g.next().value);
    log.push(g.throw("x").value);
    log.push(g.next().value);
    log.push(JSON.stringify(g.next()));
    return log.join(",");
}
export function reentry() {
    const log = [];
    let g;
    function* inner() { try { g.next(); } catch (e) { log.push(e instanceof TypeError); } yield 1; }
    function* outer() { yield* inner(); }
    g = outer();
    log.push(g.next().value);
    return log.join(",");
}
export function innerCompletedOutside() {
    const log = [];
    const i = (function* () { yield 1; yield 2; })();
    function* outer() { const r = yield* i; log.push("r " + r); yield 3; }
    const g = outer();
    log.push(g.next().value);
    log.push(JSON.stringify(i.return(4)));
    log.push(JSON.stringify(g.next()));
    return log.join(",");
}
export function deepThrowCaughtInMiddle() {
    const log = [];
    function* g0() { yield 1; throw "deep"; }
    function* g1() { try { yield* g0(); } catch (e) { log.push("g1 " + e); yield 2; } return "g1done"; }
    function* g2() { const r = yield* g1(); log.push("g2 " + r); yield 3; }
    function* g3() { yield* g2(); }
    for (const v of g3()) log.push(v);
    return log.join(",");
}
export function spreadAndFrom() {
    function* inner(n) { for (let k = 0; k < n; k++) yield k; return "end"; }
    function* outer() { const r = yield* inner(3); yield r; }
    function* top() { yield* outer(); yield* outer(); }
    return [...top()].join(",") + "|" + Array.from(outer()).join(",");
}
export function doneGetterCounts() {
    let reads = 0;
    const it = { i: 0, [Symbol.iterator]() { return this; },
      next() { const n = this.i++; return { get done() { reads++; return n >= 2; }, value: n }; } };
    function* inner() { return yield* it; }
    function* mid() { return yield* inner(); }
    function* outer() { return yield* mid(); }
    const out = [];
    for (const v of outer()) out.push(v);
    return out.join(",") + " reads " + reads;
}
export function replacedNext() {
    const log = [];
    function* inner() { yield 1; yield 2; }
    const i = inner();
    i.next = function (v) { log.push("own next " + v); return { value: "x", done: log.length > 2 }; };
    function* outer() { const r = yield* i; log.push("r " + r); }
    for (const v of outer()) log.push(v);
    return log.join(",");
}
export function prototypeNextReplacedLater() {
    const log = [];
    const G = Object.getPrototypeOf(function* () {}).prototype;
    const original = G.next;
    function* inner() { yield 1; yield 2; yield 3; }
    function* outer() { yield* inner(); }
    const g = outer();
    log.push(g.next().value);
    G.next = function (v) { log.push("patched"); return original.call(this, v); };
    log.push(g.next().value);
    log.push(g.next().value);
    G.next = original;
    log.push(JSON.stringify(g.next()));
    return log.join(",");
}
export function sendValuesThrough() {
    const log = [];
    function* inner() { let x = yield "a"; log.push("in " + x); x = yield "b"; log.push("in " + x); return x * 2; }
    function* outer() { const r = yield* inner(); log.push("out " + r); return r + 1; }
    const g = outer();
    log.push(g.next("ignored").value);
    log.push(g.next(10).value);
    const last = g.next(20);
    log.push(last.value + " " + last.done);
    return log.join(",");
}
export function delegateToStartedAndNew() {
    const log = [];
    const shared = (function* () { let k = 0; while (true) yield k++; })();
    shared.next();
    function* outer() { for (let n = 0; n < 2; n++) { yield* (function* () { yield shared.next().value; })(); } }
    for (const v of outer()) log.push(v);
    function* take() { yield* shared; }
    const t = take();
    log.push(t.next().value, t.next().value, shared.next().value, t.next().value);
    return log.join(",");
}
export function returnWithoutFinallyThroughDepth() {
    const log = [];
    function* g0() { try { yield 1; } finally { log.push("f0"); } }
    function* g1() { try { yield* g0(); } finally { log.push("f1"); } }
    function* g2() { yield* g1(); log.push("never"); }
    const g = g2();
    g.next();
    log.push(JSON.stringify(g.return("r")));
    log.push(JSON.stringify(g.next()));
    return log.join(",");
}

"#;

#[test]
fn delegation_answers_as_the_generic_route() {
    let (_, program) =
        compile_and_verify::<Realm>(SOURCE, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    let cases = [
        ("innerThrowCaughtByOuter", "1,caught boom,9"),
        (
            "returnWhileDelegating",
            r#"1,inner finally,outer finally,7 true,{"done":true}"#,
        ),
        (
            "throwWhileDelegating",
            r#"1,inner caught x,5,r 6,7,{"done":true}"#,
        ),
        ("reentry", "true,1"),
        (
            "innerCompletedOutside",
            r#"1,{"value":4,"done":true},r undefined,{"value":3,"done":false}"#,
        ),
        ("deepThrowCaughtInMiddle", "1,g1 deep,2,g2 g1done,3"),
        ("spreadAndFrom", "0,1,2,end,0,1,2,end|0,1,2,end"),
        ("doneGetterCounts", "0,1 reads 9"),
        (
            "replacedNext",
            "own next undefined,x,own next undefined,r x",
        ),
        (
            "prototypeNextReplacedLater",
            r#"1,patched,2,patched,3,{"done":true}"#,
        ),
        ("sendValuesThrough", "a,in 10,b,in 20,out 40,41 true"),
        ("delegateToStartedAndNew", "1,2,3,4,5,6"),
        (
            "returnWithoutFinallyThroughDepth",
            r#"f0,f1,{"value":"r","done":true},{"done":true}"#,
        ),
    ];
    let wrong: Vec<_> = cases
        .iter()
        .filter_map(|&(name, expected)| {
            let outcome = realm.start_call(name, &[], &[], &Shape::String, &mut Local);
            (outcome != CallOutcome::Settled(Ok(Value::str(expected))))
                .then(|| format!("{name}: {outcome:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A delegation chain suspended in an image continues from each restored
/// realm as from the original: its point's index and live registers are
/// all the image holds of each generator.
#[test]
fn a_suspended_delegation_chain_continues_from_an_image() {
    const CHAIN: &str = r#"
        const log = [];
        function* g0() {
            let k = 0;
            try {
                while (true) {
                    const sent = yield k;
                    k += sent;
                }
            } finally {
                log.push("f0");
            }
        }
        function* g1() { return yield* g0(); }
        function* g2() {
            try { yield* g1(); } catch (e) { yield "caught " + e; }
        }
        const it = g2();
        export function step() { return String(it.next(2).value); }
        export function fail() { return String(it.throw("t").value); }
        export function finish() { return JSON.stringify(it.return(5)) + log.join(","); }
    "#;
    let (_, program) =
        compile_and_verify::<Realm>(CHAIN, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    let check = |realm: &mut Realm, name: &str, expected: &str| {
        let outcome = realm.start_call(name, &[], &[], &Shape::String, &mut Local);
        assert_eq!(
            outcome,
            CallOutcome::Settled(Ok(Value::str(expected))),
            "{name}"
        );
    };
    check(&mut realm, "step", "0");
    check(&mut realm, "step", "2");
    let snapshot = realm.snapshot().unwrap();
    let image = Realm::encode_snapshot(&snapshot);
    let restored = [
        Realm::from_checkpoint(&image, Default::default()).unwrap(),
        realm
            .restore_in_session(&image, Default::default(), None)
            .unwrap(),
        Realm::fork(&snapshot).unwrap(),
    ];
    for mut r in std::iter::once(realm).chain(restored) {
        check(&mut r, "step", "4");
        check(&mut r, "fail", "caught t");
        check(&mut r, "finish", r#"{"value":5,"done":true}f0"#);
    }
}

/// Generators delegating for running frames count toward the frame limit
/// as the frames the generic route would stack: re-entering a parked chain
/// near the limit throws where that route's call would, inside the
/// generator that made it.
#[test]
fn delegation_meets_the_frame_limit_where_the_generic_route_would() {
    const DEPTH: &str = r#"
        function* g(n) {
            if (n === 0) {
                while (true) yield 0;
            }
            try {
                yield* g(n - 1);
            } catch (e) {
                yield e instanceof RangeError ? "range at " + n : "other";
            }
        }
        const it = g(100);
        it.next();
        function deep(k) { return k === 0 ? it.next().value : deep(k - 1); }
        export function probe() {
            const out = [];
            for (const k of [9850, 9890, 9895, 9899, 9901, 9950, 9999, 20000]) {
                try {
                    out.push(String(deep(k)));
                } catch (e) {
                    out.push("caught " + (e instanceof RangeError));
                }
            }
            return out.join(",");
        }
    "#;
    let (_, program) =
        compile_and_verify::<Realm>(DEPTH, Mode::Module, &Default::default()).unwrap();
    let limits = Limits {
        call_fuel: 100_000_000,
        ..Limits::default()
    };
    let mut realm = Realm::new(limits, Default::default());
    realm.load(program).unwrap();
    let outcome = realm.start_call("probe", &[], &[], &Shape::String, &mut Local);
    assert_eq!(
        outcome,
        CallOutcome::Settled(Ok(Value::str(
            "0,0,0,range at 3,range at 5,range at 54,caught true,caught true",
        )))
    );
}
