//! A generated family of calls through frames (LLP 1189 §12.4, stage F1):
//! callees of every parameter count called with fewer, as many and more
//! arguments, as a function and as a method, in a tail position, in a loop,
//! under `try`/`finally`, with nested calls among the arguments, reading
//! `arguments` after a parameter is assigned, with rest parameters, throwing
//! through frames, recursing, suspending as a generator or an async function
//! and capturing their parameters in closures. Each runs in a realm whose
//! method calls begin the callee's window at the receiver (schedule 8) and in
//! one seeded to copy every call's arguments into a fresh window, and both
//! must give the same answer or error, the same fuel and the same charge at
//! the turn's end; then each realm's image restores and the restored realm
//! answers and spends as the live one does. Under collection stress
//! (`EXACT_JS_GC_STRESS=1`, a collection at every allocation) it runs one
//! case in ten, rotating through the forms, and each form runs.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_conformance::LocalHost;
use exact_js_syntax::Mode;
use exact_js_vm::{Realm, Seed};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};

const CALLEES: &str = "let log = '', caught = 0;
function c0() { return 7; }
function c1(a) { return a; }
function c3(a, b, c) { return [a, b, c].join(); }
function cargs(a, b) { a = 9; return arguments.length + ':' + Array.prototype.join.call(arguments) + ':' + a; }
function crest(a, ...r) { return a + '|' + r.join(); }
function cthrow(a) { try { if (a) throw new Error('t' + a); return 'n'; } finally { log += 'f'; } }
function crec(n) { return n ? 1 + crec(n - 1) : 0; }
function cnest(a, b) { return c1(a) + c1(b); }
function cwide(a) { let p = 1, q = 2, r = 3, t = 4, u = 5, v = 6, w = 7; return a + p + q + r + t + u + v + w; }
function cafter(a, b) { cwide(1); return arguments.length + ':' + arguments[0] + ':' + arguments[1] + ':' + a; }
function cclose(a, b) { return () => a + b; }
function* cgen(a) { yield a; return a + 1; }
async function casync(a) { await 0; log += 'a' + a; return a; }
const obj = { k: 10, m(a, b) { return this.k + a + b; }, c0, c1, c3, cargs, cafter, crest, cthrow, crec, cnest };
";

/// A call expression to `callee` with `argc` arguments, as a function or a method.
fn call(callee: &str, argc: usize, method: bool) -> String {
    let args: Vec<String> = (0..argc)
        .map(|i| match i {
            1 => "c1(2)".to_owned(),
            3 => "(log += 'x', 4)".to_owned(),
            _ => (i + 1).to_string(),
        })
        .collect();
    let args = args.join(", ");
    match callee {
        "cclose" => format!("cclose({args})()"),
        "cgen" => format!("[...cgen({args})].join()"),
        "casync" => format!("(casync({args}) instanceof Promise)"),
        "crec" => format!("crec({})", if argc == 0 { "" } else { "40" }),
        "m" => format!("obj.m({args})"),
        _ if method => format!("obj.{callee}({args})"),
        _ => format!("{callee}({args})"),
    }
}

const FORMS: &[&str] = &[
    "return C;",
    "const v = C; return v;",
    "let s = ''; for (let i = 0; i < 2; i++) s += C; return s;",
    "try { return C; } catch (e) { caught = 1; return e.message; } finally { log += 'F'; }",
    "return String(C) + c1(C);",
];

fn module(form: &str, call: &str) -> String {
    format!(
        "{CALLEES}
function wrap() {{ {} }}
export function main() {{
    log = '';
    let r;
    caught = 0;
    try {{ r = wrap(); }} catch (e) {{ return 'thrown ' + log + '|' + e.constructor.name + ':' + e.message; }}
    return (caught ? 'caught ' : 'returned ') + log + '=' + String(r);
}}",
        form.replace('C', call)
    )
}

/// The answer, fuel and turn-end charge of `main`, then of `main` again in
/// the realm restored from the image taken after it, and the registers the
/// live call copied.
fn readings(source: &str, seed: Option<Seed>) -> ([(String, u64, usize); 2], u64) {
    let (_, code) = compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let limits = Limits {
        call_fuel: 10_000_000,
        ..Limits::default()
    };
    let mut realm = Realm::new(limits, Default::default());
    if let Some(seed) = seed {
        realm.seed(seed);
    }
    realm.load(code).unwrap();
    realm.reset_counts();
    let run = |realm: &mut Realm| {
        let before = realm.fuel_spent();
        let answer = match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
            CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
            other => format!("{other:?}"),
        };
        (answer, realm.fuel_spent() - before, realm.charged_bytes())
    };
    let live = run(&mut realm);
    let copied = realm.counts().copied_registers.get();
    let image = Realm::encode_snapshot(&realm.snapshot().unwrap());
    let mut restored = Realm::from_checkpoint(&image, limits).unwrap();
    if let Some(seed) = seed {
        restored.seed(seed);
    }
    let again = run(&mut restored);
    assert_eq!(again, run(&mut realm), "restored and live differ: {source}");
    ([live, again], copied)
}

/// The cases, those whose call throws (out of the wrapper or into its
/// `catch`), those whose readings under `seed` differ from the copying
/// realm's, and the registers each side copied.
fn family(seed: Option<Seed>) -> (usize, usize, Vec<String>, u64, u64) {
    let callees = [
        "c0", "c1", "c3", "cargs", "cafter", "crest", "cthrow", "crec", "cnest", "cclose", "cgen",
        "casync", "m",
    ];
    let (mut cases, mut errors, mut differ) = (0, 0, vec![]);
    let (mut in_windows, mut in_copies) = (0, 0);
    let stride = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        10
    } else {
        1
    };
    let mut index = 0;
    let mut per_form = [0; FORMS.len()];
    for callee in callees {
        for argc in 0..5 {
            for method in [false, true] {
                if method && matches!(callee, "cclose" | "cgen" | "casync" | "m") {
                    continue;
                }
                index += 1;
                for (f, form) in FORMS.iter().enumerate() {
                    // One case in `stride`, the form rotating from one
                    // callee and count to the next.
                    if (index + f) % stride != 0 {
                        continue;
                    }
                    per_form[f] += 1;
                    let source = module(form, &call(callee, argc, method));
                    let ((windows, a), (copies, b)) = (
                        readings(&source, seed),
                        readings(&source, Some(Seed::FrameCopy)),
                    );
                    in_windows += a;
                    in_copies += b;
                    cases += 1;
                    errors += usize::from(!windows[0].0.starts_with("returned "));
                    if windows != copies {
                        differ.push(format!(
                            "{callee} {argc} {method} {form}: {windows:?} against {copies:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        per_form.iter().all(|&n| n * stride >= 50),
        "forms run {per_form:?}"
    );
    (cases, errors, differ, in_windows, in_copies)
}

#[test]
fn seeded_calls_through_windows_match_calls_through_copies() {
    let (cases, errors, differ, windows, copies) = family(None);
    eprintln!(
        "{cases} cases, {errors} end in an error, {} differ; registers copied {windows} against {copies}",
        differ.len()
    );
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        assert!(
            cases >= 50 && errors > 0 && errors < cases,
            "{errors} of {cases}"
        );
        return;
    }
    assert!(
        cases >= 400 && errors >= 20 && errors + 100 <= cases,
        "{errors} of {cases}"
    );
    // The windows are taken: the family's calls copy fewer registers.
    assert!(2 * windows < copies, "{windows} against {copies}");
    // A window that drops the arguments it must keep is refused.
    let (_, _, differ, _, _) = family(Some(Seed::WindowDropsArguments));
    eprintln!(
        "dropped arguments: {} differ, first {:?}",
        differ.len(),
        differ.first()
    );
    assert!(!differ.is_empty());
}

/// Recursion to 9,990 frames answers, and past 10,000 throws the same
/// `RangeError` after the same `finally` blocks, through windows as through
/// copies, with the same fuel; the windows copy no register a frame.
#[test]
fn seeded_the_depth_limit_holds_through_windows() {
    let source = "let unwound = 0;
function r(k) { try { return k ? 1 + r(k - 1) : 0; } finally { unwound++; } }
export function main() {
    unwound = 0;
    const deep = r(9990);
    let error = '';
    try { r(20000); } catch (e) { error = e.constructor.name + ':' + e.message; }
    return deep + '|' + error + '|' + unwound;
}";
    let mut seen = vec![];
    for seed in [None, Some(Seed::FrameCopy)] {
        let (_, code) =
            compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
        let limits = Limits {
            call_fuel: 100_000_000,
            ..Limits::default()
        };
        let mut realm = Realm::new(limits, Default::default());
        if let Some(seed) = seed {
            realm.seed(seed);
        }
        realm.load(code).unwrap();
        realm.reset_counts();
        let answer = match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
            CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
            other => format!("{other:?}"),
        };
        let copied = realm.counts().copied_registers.get();
        eprintln!(
            "{seed:?}: {answer}, fuel {}, copied {copied}, collector fuel {}, collections {}",
            realm.fuel_spent(),
            realm.counts().collector_fuel.get(),
            realm.counts().collections.get()
        );
        seen.push((answer, realm.fuel_spent(), copied));
    }
    assert!(seen[0].0.starts_with("9990|RangeError:"), "{:?}", seen[0]);
    assert_eq!((&seen[0].0, seen[0].1), (&seen[1].0, seen[1].1));
    assert!(seen[0].2 < 16 && seen[1].2 > 20_000, "{seen:?}");
}
