//! Observable uses of values whose allocation the compiler may defer (LLP 1189).
#[path = "support/eager_forms.rs"]
mod eager_forms;
use eager_forms::{compare, compare_under};
use exact_js_compile::Seeds;
use exact_js_vm::Realm;

/// What the newest form's realms run under: nothing, or in development a
/// seeded fault the family must refuse.
type Fault<'a> = &'a dyn Fn(&mut Realm);
fn sound(_: &mut Realm) {}

#[test]
fn closure_escape_routes_preserve_identity_after_return_and_restore() {
    escape_routes(0..11, &sound);
}

fn escape_routes(routes: std::ops::Range<usize>, fault: Fault) {
    let wrappers = [
        ("return f();", false),
        ("try { return f(); } finally {}", false),
        ("box.f = f; return f();", true),
        ("const saved = () => f; box.read = saved; return f();", true),
        ("throw f;", true),
        (
            "try { throw f; } catch (x) { box.f = x; } return f();",
            true,
        ),
        ("try { return f(); } finally { box.f = f; }", true),
        ("try { return 0; } finally { return f; }", true),
        ("box.args = arguments; return f();", true),
        (
            "const values = [...arguments]; box.f = values[0]; return f();",
            true,
        ),
        ("return { then() { return f; } };", true),
    ];
    for (wrapper, escapes) in &wrappers[routes] {
        for callback in [
            "() => ++x",
            "(unused = ++calls) => ++x",
            "() => (() => ++x)()",
        ] {
            for extra in ["", ", calls", ", ++calls", ", ++calls, ++calls"] {
                let source = format!(
                    r#"
let box = {{}}, calls = 0, prior;
function wrap(f) {{ {wrapper} }}
export function main() {{
    if (prior) return String(prior()) + '|' + calls;
    let x = 10;
    let result;
    try {{ result = wrap({callback}{extra}); }} catch (thrown) {{ result = thrown; }}
    if (result && result.then) result = result.then();
    prior = box.f || (box.read && box.read()) || (box.args && box.args[0]) ||
            (typeof result === 'function' ? result : undefined);
    const escaped = typeof prior === 'function';
    if (!escaped) prior = () => ++x;
    return String(escaped) + '|' + prior() + '|' + calls;
}}"#
                );
                let values = compare_under(&source, fault);
                assert_eq!(values[0].starts_with("true|"), *escapes, "{source}");
            }
        }
    }
}

#[test]
fn a_trailing_local_is_read_before_the_callback_runs() {
    for body in [
        "return f();",
        "calls += arguments.length; return f();",
        "calls += argument; return f();",
        "keep = f; return 4;",
    ] {
        for before in [true, false] {
            let call = "result = apply(() => ++calls, local);";
            let statements = if before {
                format!("{call} let local = 7;")
            } else {
                format!("let local = 7; {call}")
            };
            let source = format!(
                r#"
let calls = 0, keep;
function apply(f, argument) {{ {body} }}
export function main() {{
    let result;
    try {{ {statements} }} catch (e) {{ result = e.name; }}
    return [result, calls, keep && keep()].join('|');
}}"#
            );
            let values = compare(&source);
            if before {
                assert_eq!(values[0], "ReferenceError|0|");
            }
        }
    }
}

#[test]
fn arrays_constructors_and_field_storage_match_materialized_values() {
    constructors(&sound);
}

fn constructors(fault: Fault) {
    for arity in [0, 1, 3, 4, 5, 8, 9, 24] {
        let args = (0..arity)
            .map(|i| format!("{{i:{i}}}"))
            .collect::<Vec<_>>()
            .join(",");
        for conversion in [
            "new Child(ARGS)",
            "Reflect.construct(Child,[ARGS])",
            "new (Child.bind(null,ARGS))()",
        ] {
            for action in [
                "return a.length",
                "a.reverse(); return a.pop()?.i",
                "const b=a; a.push({i:91}); return b.pop().i",
            ] {
                let source = format!(
                    r#"
let saved;
class Base {{
    #field = 17;
    x = 1; y = 2; z = 3; p = 4; q = 5;
    constructor(...v) {{ this.args = v; this.r = v.length; this.s = this.#field; }}
}}
class Child extends Base {{}}
function test(a) {{ {action}; }}
export function main() {{
    if (saved) return String(test(saved.args)) + '|' + saved.s + '|' + saved.r;
    const empty = [];
    const len = empty.length;
    const o = {};
    saved = o; empty.push(o);
    return String(len) + '|' + (empty[0] === saved) + '|' + saved.r;
}}"#,
                    conversion.replace("ARGS", &args)
                );
                compare_under(&source, fault);
            }
        }
    }
}

#[test]
fn forwarding_preserves_the_exact_depth_of_a_caught_failure() {
    for wrapper in ["return f();", "try { return f(); } finally {}"] {
        for call in [
            "step()",
            "forward(() => step())",
            "forward(() => forward(() => step()))",
        ] {
            let source = format!(
                r#"
function forward(f) {{ {wrapper} }}
export function main() {{
    let depth = 0, cleanups = 0;
    function step() {{
        depth++;
        try {{ return {call}; }} finally {{ cleanups++; }}
    }}
    try {{ step(); }} catch (e) {{ return e.name + ':' + depth + ':' + cleanups; }}
    return 'missed the limit';
}}"#
            );
            assert!(compare(&source)[0].starts_with("RangeError:"));
        }
    }
}

#[test]
fn first_array_identity_and_reassignment_match_eager_construction() {
    first_arrays(&sound);
}

fn first_arrays(fault: Fault) {
    for binding in ["const", "let"] {
        for observe in [
            "const b = a; a.push(1); return b === a && b.length === 1;",
            "const o = {a}; a.push(2); return o.a === a && o.a[0] === 2;",
            "function nested() { return a; } return nested() === a;",
            "try { throw a; } catch(e) { return e === a; }",
            "try { return a.length; } finally { keep = a; }",
            "function f() { return arguments[0]; } return f(a) === a;",
            "a = null; return a.length;",
            "return [a.length, a.length, a.length].join();",
        ] {
            let source = format!(
                r#"
let keep;
function run() {{ {binding} a = []; {observe} }}
export function main() {{
    if (keep) {{ keep.push(9); return '' + keep[0]; }}
    try {{ return String(run()); }} catch (e) {{ return e.name; }}
}}"#
            );
            compare_under(&source, fault);
        }
    }
}

#[test]
fn array_pop_preserves_the_receiver_across_image_boundaries() {
    pops(&sound);
}

fn pops(fault: Fault) {
    for length in [
        0, 1, 2, 3, 4, 7, 8, 15, 16, 31, 32, 511, 512, 513, 769, 1025,
    ] {
        for prepare in [
            "",
            "delete a[a.length - 1];",
            "Object.freeze(a);",
            "Object.seal(a);",
            "if (a.length) Object.defineProperty(a,a.length-1,{get(){log += 'g'; return 19;}});",
            "if (a.length) { delete a[a.length-1]; const p = Object.create(Array.prototype); p[a.length-1]=17; Object.setPrototypeOf(a,p); }",
        ] {
            let source = format!(r#"
let a, log = '';
export function main() {{
    if (!a) {{
        a = Array.from({{length:{length}}}, (_,i)=>i);
        {prepare}
        return '' + a.length;
    }}
    try {{
        const popped = a.pop();
        return [popped, a.length, Object.keys(a).length, log].join('|');
    }} catch (e) {{ return e.name + '|' + a.length + log; }}
}}"#);
            compare_under(&source, fault);
        }
    }
}

#[test]
fn bounded_native_and_bound_argument_copies_keep_their_full_window() {
    windows(&sound);
}

fn windows(fault: Fault) {
    for n in [0, 1, 2, 7, 8, 9, 10, 17] {
        let args = (0..n)
            .map(|i| format!("{{id:{i}}}"))
            .collect::<Vec<_>>()
            .join(",");
        for bound in ["", ",{id:97}", ",{id:97},{id:98}"] {
            let source = format!(
                r#"
let saved;
function collect() {{ return [this.tag, Array.from(arguments, v => v.id).join('/')].join(':'); }}
export function main() {{
    if (saved) return saved.call({{tag:'other'}}, {args});
    saved = collect.bind({{tag:'bound'}}{bound});
    return [Array.of({args}).length,saved({args})].join('|');
}}"#
            );
            compare_under(&source, fault);
        }
    }
}

#[test]
fn packed_fields_keep_their_order_across_storage_boundaries() {
    packed_fields(&sound);
}

fn packed_fields(fault: Fault) {
    for width in [0, 1, 3, 4, 5, 6, 8, 16, 63, 64, 65] {
        let fields = (0..width)
            .map(|i| format!("k{i}:{}", 3 * i + 1))
            .collect::<Vec<_>>()
            .join(",");
        for construct in [
            "literal",
            "Object.assign(Object.create({ inherited: 1 }), literal)",
            "Object.assign(new C(), literal)",
            "Object.assign([], literal)",
            "Object.assign(function() {}, literal)",
            "Object.assign(new Map(), literal)",
        ] {
            let source = format!(
                r#"
let saved;
class C {{}}
export function main() {{
    const literal = {{{fields}}};
    if (!saved) saved = {construct};
    const result = [];
    for (let i = 0; i < {width}; i++) {{
        const k = 'k' + i;
        result.push(saved[k]);
        saved[k]++;
    }}
    return result.join(',');
}}"#
            );
            let readings = compare_under(&source, fault);
            for (turn, actual) in readings.iter().enumerate() {
                let expected = (0..width)
                    .map(|i| (3 * i + 1 + turn).to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                assert_eq!(actual, &expected, "{source}");
            }
        }
    }
}

#[test]
fn a_depth_error_keeps_the_forwarding_wrapper_in_its_stack() {
    depth_stacks(&sound);
}

fn depth_stacks(fault: Fault) {
    for wrapper in ["return f();", "try { return f(); } finally {}"] {
        for start in ["step", "one", "two"] {
            let source = format!(
                r#"
function forward(f) {{ {wrapper} }}
function step() {{ return forward(() => step()); }}
function one() {{ return step(); }}
function two() {{ return one(); }}
export function main() {{
    try {{ {start}(); }} catch (e) {{
        return e.stack.split('\n').slice(1).map(line => line.split(' (pc ')[0]).join('|');
    }}
    return 'missed the limit';
}}"#
            );
            // The program counters are offsets into different bytecode. The frames
            // for the same source functions must appear in the same order.
            assert_eq!(compare_under(&source, fault)[0].split('|').count(), 32);
        }
    }
}

/// The answer of `main` and the fuel its call spent, as fuel schedule 11
/// compiles `source`, once a call of `ready` has initialized the module. A
/// call that spends this much completes under any budget of as much.
fn spent(source: &str) -> (String, u64) {
    spent_with(source, &sound, Seeds::default())
}

/// The answer of `main` and the fuel it spends, compiled with `seeds`
/// where a build has them, in a realm `fault` has seeded.
fn spent_with(source: &str, fault: Fault, seeds: Seeds) -> (String, u64) {
    use exact_js_conformance::LocalHost;
    use exact_js_vm::Realm;
    use exact_js_vm_api::{CallOutcome, JsRealm, Shape};
    let source = format!("{source}\nexport function ready() {{ return 'ready'; }}");
    let module =
        exact_js_syntax::parse(&source, exact_js_syntax::Mode::Module, &Default::default())
            .unwrap();
    #[cfg(debug_assertions)]
    let artifact = exact_js_compile::compile_artifact_seeded(&module, seeds);
    #[cfg(not(debug_assertions))]
    let artifact = {
        let _ = seeds;
        exact_js_compile::compile_artifact(&module)
    };
    let bytes = artifact.unwrap().encode();
    let call = |realm: &mut Realm, export: &str| match realm.start_call(
        export,
        &[],
        &[],
        &Shape::String,
        &mut LocalHost,
    ) {
        CallOutcome::Settled(Ok(v)) => v.text().to_owned(),
        other => format!("{other:?}"),
    };
    let mut realm = Realm::new(Default::default(), Default::default());
    fault(&mut realm);
    realm.load(Realm::verify_bytecode(&bytes).unwrap()).unwrap();
    assert_eq!(call(&mut realm, "ready"), "ready");
    let before = realm.fuel_spent();
    let answer = call(&mut realm, "main");
    (answer, realm.fuel_spent() - before)
}

#[test]
fn a_string_after_a_spread_is_charged_after_the_spread_runs() {
    // The getter throws before the megabyte string is loaded, so the call
    // reaches the catch having spent less than the string's bytes: a budget
    // that covers the catch and not the string is enough.
    let tail = "s".repeat(1 << 20);
    for names in ["", "n: 1, "] {
        let source = format!(
            r#"
const source = {{ a: 1, get b() {{ throw 5; }} }};
export function main() {{
    try {{ return String(Object.keys({{ ...source, {names}tail: "{tail}" }}).length); }}
    catch (e) {{ return 'caught ' + e; }}
}}"#
        );
        let (answer, fuel) = spent(&source);
        assert_eq!(answer, "caught 5", "{names}");
        assert!(fuel < 1 << 20, "{names}: {fuel}");
    }
}

#[test]
fn a_spread_literal_costs_no_more_than_the_spread_and_definitions_it_replaces() {
    spread_costs(&sound, Seeds::default());
}

fn spread_costs(fault: Fault, seeds: Seeds) {
    // The form, for literal values, against the spread and the definitions
    // the compiler emits for the same values held in a binding: the same
    // answer for no more fuel, from a source with fields and from one with
    // none, for names of each length an atom takes and one past it, alone
    // and before other names.
    let long = "k".repeat(257);
    let (twelve, sixteen, longest) = ("t".repeat(12), "s".repeat(16), "l".repeat(256));
    let sources = [
        "{}",
        "Object.create({a: 1})",
        "{a: 1, b: 1, c: 1, d: 1, e: 1, f: 1, g: 1, h: 1}",
        "{a: 1, b: 1, c: 1, d: 1, e: 1, f: 1, g: 1, h: 1, get i() { return 1; }}",
        "{a: 1}",
        "[1, 2]",
        "new Proxy({a: 1}, {})",
        "Object.freeze({a: 1, b: 2})",
        "(() => { const o = {a: 1, b: 2, c: 3}; delete o.b; return o; })()",
    ];
    let names = [
        vec!["z"],
        vec!["a"],
        vec![long.as_str()],
        vec![twelve.as_str()],
        vec![sixteen.as_str()],
        vec![longest.as_str()],
        vec!["a", sixteen.as_str(), longest.as_str()],
        vec!["y", "z"],
        vec!["y", long.as_str()],
        vec!["p", "q", "r", "s", "t", "u", "v", "w", "x"],
    ];
    let mut more = Vec::new();
    for source in sources {
        for names in &names {
            let program = |value: &str| {
                let fields: Vec<String> = names
                    .iter()
                    .map(|name| format!("'{name}': {value}"))
                    .collect();
                format!(
                    r#"
const source = {source};
function make(held) {{ return {{ ...source, {} }}; }}
export function main() {{ const o = make(2); return JSON.stringify(o).length + '|' + Object.keys(o).length; }}"#,
                    fields.join(", ")
                )
            };
            let (form, ordinary) = (program("2"), program("held"));
            let (answer, replaced) = spent_with(&ordinary, fault, seeds);
            let (formed, fused) = spent_with(&form, fault, seeds);
            assert_eq!(formed, answer, "{form}");
            if fused > replaced {
                let lengths: Vec<usize> = names.iter().map(|name| name.len()).collect();
                more.push(format!(
                    "{source} with names of {lengths:?} bytes: the form spends {fused}, the instructions it replaces {replaced}"
                ));
            }
        }
    }
    assert!(more.is_empty(), "{}", more.join("\n"));
}

#[test]
fn a_spread_that_throws_costs_no_more_than_the_spread_it_replaces() {
    // The replaced sequence loads a literal's values after its spread, so
    // a spread that throws never pays for them: nor may the form.
    let sources = [
        "{ a: 1, get b() { throw 5; } }",
        "new Proxy({ a: 1 }, { ownKeys() { throw 6; } })",
        "new Proxy({ a: 1 }, { getOwnPropertyDescriptor() { throw 7; } })",
    ];
    for source in sources {
        for count in [1, 2, 3, 9, 64] {
            let program = |value: &str| {
                let fields: Vec<String> = (0..count).map(|i| format!("n{i}: {value}")).collect();
                format!(
                    r#"
const source = {source};
function make(held) {{ try {{ return {{ ...source, {} }}; }} catch (e) {{ return e; }} }}
export function main() {{ return String(make(2)); }}"#,
                    fields.join(", ")
                )
            };
            let (form, ordinary) = (program("2"), program("held"));
            let (answer, replaced) = spent(&ordinary);
            let (formed, fused) = spent(&form);
            assert_eq!(formed, answer, "{form}");
            assert!(
                fused <= replaced,
                "the form spends {fused}, the instructions it replaces {replaced}\n{form}"
            );
        }
    }
}

/// Each fault is seen to fail: seeded into the realms of the newest form,
/// the family named for it stops, and each escape route alone refuses a
/// callee marked without its proof.
#[cfg(debug_assertions)]
#[test]
fn each_seeded_fault_is_refused_by_its_family() {
    use exact_js_vm::Seed;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let refuses = |family: &dyn Fn(Fault), seed: Seed| {
        let fault = move |realm: &mut Realm| realm.seed(seed);
        let stopped = catch_unwind(AssertUnwindSafe(|| family(&fault))).is_err();
        assert!(stopped, "{seed:?} is accepted");
    };
    for route in 2..11 {
        refuses(
            &|fault| escape_routes(route..route + 1, fault),
            Seed::ForwardUnproven,
        );
    }
    refuses(&windows, Seed::NativeWindowCut);
    refuses(&pops, Seed::PopKeepsLength);
    refuses(&constructors, Seed::DeliveryArgumentDropped);
    refuses(
        &|fault| spread_costs(fault, Seeds::default()),
        Seed::SpreadNameBytes,
    );
    let splits = Seeds {
        spread_splits: true,
        ..Seeds::default()
    };
    let stopped = catch_unwind(AssertUnwindSafe(|| spread_costs(&sound, splits))).is_err();
    assert!(
        stopped,
        "a spread's instruction that splits a run is accepted"
    );
    refuses(&packed_fields, Seed::SlotAppendedUndefined);
    refuses(&packed_fields, Seed::PackedSlotUndefined);
    refuses(&first_arrays, Seed::ArrayRemade);
    refuses(&depth_stacks, Seed::WrapperSkippedAtLimit);
}
