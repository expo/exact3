//! A synchronous generator's `yield*` at its delegation points (LLP 1189,
//! fuel schedule 11) answers as the iterator record's route of earlier
//! schedules does: over an array, a value with no iterator method, an
//! iterator method that returns no object, a hand-written iterator and a
//! generator, with the iterator's `next`, `throw` or `return` replaced
//! before the delegation starts or while it is suspended, resumed by
//! `next`, `return` and `throw`, live and from a restored and a forked image.
#[path = "support/eager_forms.rs"]
mod eager_forms;
use eager_forms::compare;

#[test]
fn suspended_delegation_matches_the_original_protocol() {
    let subjects = [
        "[1, 2]",
        "Object.assign([1, 2], { [Symbol.iterator]: undefined })",
        "({ [Symbol.iterator]() { return 4; } })",
        "({ [Symbol.iterator]() { return it; } })",
        "(function* () { try { yield 1; yield 2; } finally { log += 'F'; } })()",
    ];
    for subject in subjects {
        for change in [
            "",
            "it.next = () => 42;",
            "it.throw = v => ({ value: v, done: false });",
            "it.return = function(v) { log += this === it; return { value: v, done: false }; };",
            "Object.defineProperty(it, 'throw', {get() { log += 'T'; throw 8; }});",
            "it.return = () => 17;",
        ] {
            for (before, after) in [(change, ""), ("", change)] {
                for resume in ["next", "return", "throw"] {
                    let source = format!(
                        r#"
let log = '', g, n = 0;
const it = {{ next(v) {{ log += arguments.length; return {{ value: ++n, done: n > 2 }}; }} }};
function* gen() {{ try {{ return yield* {subject}; }} finally {{ log += 'f'; }} }}
export function main() {{
    try {{
        if (!g) {{ {before} g = gen(); return JSON.stringify(g.next()) + log; }}
        {after}
        return JSON.stringify(g.{resume}(5)) + log;
    }} catch (e) {{ return String(e) + log; }}
}}"#
                    );
                    compare(&source);
                }
            }
        }
    }
}

/// `main`'s answer and the fuel its call spends once `ready` has
/// initialized the module, in the newest form or the record's route.
fn spent(source: &str, general: bool) -> (String, u64) {
    use exact_js_conformance::LocalHost;
    use exact_js_vm::Realm;
    use exact_js_vm_api::{CallOutcome, JsRealm, Shape};
    let source = format!("{source}\nexport function ready() {{ return 'ready'; }}");
    let module =
        exact_js_syntax::parse(&source, exact_js_syntax::Mode::Module, &Default::default())
            .unwrap();
    let bytes = if general {
        exact_js_compile::compile_artifact_with_helpers(&module)
            .unwrap()
            .encode_for_authoring()
    } else {
        exact_js_compile::compile_artifact(&module)
            .unwrap()
            .encode()
    };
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
    realm.load(Realm::verify_bytecode(&bytes).unwrap()).unwrap();
    assert_eq!(call(&mut realm, "ready"), "ready");
    let before = realm.fuel_spent();
    let answer = call(&mut realm, "main");
    (answer, realm.fuel_spent() - before)
}

/// A throw out of a delegated generator pays to restore the generator that
/// delegated before that generator's catch runs. The call is deterministic
/// and ends there, so the debit can keep a catch from running only under a
/// budget smaller than the call's fuel: the call must spend no more than
/// the record's route does, whatever the delegating generators hold live
/// and however deep the delegation, so any budget that reaches the catch
/// by that route reaches it here.
#[test]
fn a_delegated_throw_reaches_its_catch_within_the_budget_of_the_record_route() {
    let mut margins = Vec::new();
    for live in [0usize, 1, 7, 31, 120] {
        for depth in 1..=3 {
            for inner in ["throw 1;", "yield 0; throw 1;"] {
                let held: Vec<String> = (0..live).map(|i| format!("h{i}")).collect();
                let declared: String = held.iter().map(|h| format!("let {h} = a; ")).collect();
                let sum = held.join(" + ");
                let middles: String = (1..depth)
                    .map(|d| {
                        format!(
                            "function* g{d}(a) {{ {declared} yield* g{}(a); return 0 {} {sum}; }}\n",
                            d - 1,
                            if live == 0 { "" } else { "+" }
                        )
                    })
                    .collect();
                let source = format!(
                    r#"
function* g0(a) {{ {inner} }}
{middles}function* outer(a) {{
    {declared}
    try {{ yield* g{}(a); }} catch (e) {{ return [e, {sum}].join(); }}
}}
export function main() {{
    const g = outer(1);
    return [g.next(), g.next(), g.next()].map(r => r.value + ':' + r.done).join('|');
}}"#,
                    depth - 1
                );
                let (answer, form) = spent(&source, false);
                let (expected, route) = spent(&source, true);
                assert_eq!(answer, expected, "{source}");
                assert!(answer.contains("1"), "{answer}");
                assert!(
                    form <= route,
                    "the delegation spends {form}, the record's route {route}\n{source}"
                );
                margins.push((live, depth, form, route));
            }
        }
    }
    println!("live registers, depth, fuel, the record route's fuel: {margins:?}");
}

/// However deep a chain of delegations, a completion resumes the generator
/// that delegated in one step, a yield and the next resumption pay for the
/// generators they pass, and an error made inside reads its stack from the
/// nearest of them: none spends more than the record's route does.
#[test]
fn a_deep_delegation_spends_no_more_than_the_record_route() {
    for depth in [5, 100, 1000] {
        let programs = [
            format!(
                "function* f(n) {{ return n ? 1 + (yield* f(n - 1)) : 0; }}
export function main() {{ return String(f({depth}).next().value); }}"
            ),
            format!(
                "function* leaf() {{ for (let i = 0; i < 20; i++) yield i; return 7; }}
function* wrap(g) {{ return yield* g; }}
export function main() {{
    let g = leaf(), sum = 0;
    for (let i = 0; i < {depth}; i++) g = wrap(g);
    for (const v of g) sum += v;
    return String(sum);
}}"
            ),
            format!(
                "function* leaf() {{ let lines = 0; for (let i = 0; i < 20; i++) lines += new Error('e').stack.split('\\n').length; yield lines; }}
function* wrap(g) {{ return yield* g; }}
export function main() {{
    let g = leaf();
    for (let i = 0; i < {depth}; i++) g = wrap(g);
    return String(g.next().value);
}}"
            ),
        ];
        for source in programs {
            let (answer, form) = spent(&source, false);
            let (expected, route) = spent(&source, true);
            assert_eq!(answer, expected, "{source}");
            assert!(
                form <= route,
                "depth {depth}: the delegation spends {form}, the record's route {route}\n{source}"
            );
            println!("depth {depth}: {form} against {route}");
        }
    }
}
