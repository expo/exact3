//! What `structuredClone` makes of every kind of object a realm has (LLP
//! 1189 §6.1). The kinds are the VM's own enumerations: the handle kinds,
//! with an ordinary object and an instance divided by what marks them. Each
//! kind has a row: how a script comes to hold one, if any does, and the
//! outcome HTML's serialization or LLP 1189 gives it. The rows are two
//! matches without a default arm, so a kind added to either enumeration has
//! no row, and this target does not build, until it is given its outcome.
//!
//! A double of the unit answers what a value is instead of its clone, so a
//! row is known to hold the kind it names before the unit is asked for it.
#![forbid(unsafe_code)]
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_graph;
use exact_js_conformance::LocalHost;
use exact_js_structured_clone::StructuredClone;
use exact_js_syntax::modules::{link, Source};
use exact_js_vm::{
    verify_with_units, BuiltinResult as Run, CloneContext, CloneKind, CloneMark as M,
    CloneProvider, HandleKind as K, JsValue as V, Realm,
};
use exact_js_vm_api::{BuiltinUnit, CallOutcome, JsRealm, Limits, Shape};
use exact_plan::Value;

#[derive(Clone, Copy, Debug)]
enum Held {
    /// An expression a script evaluates to one.
    Script(&'static str),
    /// The argument of the call, a record of the host that nothing has
    /// written.
    Argument,
    /// No value a compiled script holds is one.
    Never,
}
use Held::{Argument, Never, Script};

#[derive(Clone, Copy, Debug)]
enum Outcome {
    /// The clone is the value.
    Itself,
    /// A new object whose `Object.prototype.toString` tag this is.
    Clones(&'static str),
    /// A new object under `Object.prototype`.
    Plain,
    /// `DataCloneError`, whose message names this.
    Refused(&'static str),
}
use Outcome::{Clones, Itself, Plain, Refused};

/// The row of a handle kind, or `None` for the two a mark divides.
fn of_kind(kind: K) -> Option<(Held, Outcome)> {
    Some(match kind {
        K::Object | K::Instance => return None,
        K::Array => (Script("[1, , 3]"), Clones("Array")),
        K::String => (Script("'text'"), Itself),
        K::BigInt => (Script("10n ** 30n"), Itself),
        K::Symbol => (Script("Symbol('s')"), Refused("a symbol")),
        K::PrimitiveBox => (Script("Object(1.5)"), Clones("Number")),
        K::Date => (Script("new Date(5)"), Clones("Date")),
        K::ArrayBuffer => (Script("new ArrayBuffer(4)"), Clones("ArrayBuffer")),
        K::TypedArray => (Script("new Uint8Array(2)"), Clones("Uint8Array")),
        K::Map => (Script("new Map([[1, 2]])"), Clones("Map")),
        K::Set => (Script("new Set([1])"), Clones("Set")),
        K::WeakMap => (Script("new WeakMap()"), Refused("a weak collection")),
        K::WeakSet => (Script("new WeakSet()"), Refused("a weak collection")),
        // The compiler emits neither of the two, which bytecode can make.
        K::WeakRef => (Never, Refused("a weak reference")),
        K::FinalizationRegistry => (Never, Refused("a finalization registry")),
        K::Promise => (Script("Promise.resolve(1)"), Refused("a promise")),
        K::Proxy => (Script("new Proxy({}, {})"), Refused("a proxy")),
        K::ModuleNamespace => (Script("namespace"), Refused("a module namespace")),
        K::Iterator => (Script("[1].values()"), Refused("an iterator")),
        K::Generator => (Script("(function* () {})()"), Refused("a generator")),
        K::AsyncGenerator => (Script("(async function* () {})()"), Refused("a generator")),
        K::Closure => (Script("() => 1"), Refused("a function")),
        K::Class => (Script("class {}"), Refused("a function")),
        K::BoundFn => (Script("(() => 1).bind(null)"), Refused("a function")),
        K::BuiltinFn => (Script("structuredClone"), Refused("a function")),
        K::NativeFn => (
            Script("Proxy.revocable({}, {}).revoke"),
            Refused("a function"),
        ),
        K::RecordView => (Never, Refused("a host record")),
        K::Cell
        | K::Getter
        | K::Slots
        | K::Enumeration
        | K::Suspended
        | K::IteratorRecord
        | K::AsyncRequest => (Never, Refused("a record of the realm")),
    })
}

/// The row of an ordinary object or instance with each mark.
fn of_mark(mark: M) -> (Held, Outcome) {
    match mark {
        M::Plain => (Script("({ a: 1 })"), Plain),
        M::HostRecord => (Argument, Refused("a host record")),
        M::Error => (Script("new RangeError('m')"), Clones("Error")),
        M::RegExp => (Script("/a/g"), Clones("RegExp")),
        M::Arguments => (
            Script("(function () { return arguments; })(1)"),
            Refused("an arguments object"),
        ),
        M::Intl => (
            Script("new Intl.NumberFormat('en')"),
            Refused("an Intl object"),
        ),
        M::RegExpStringIterator => (Script("'a'.matchAll(/a/g)"), Refused("an iterator")),
        M::WrappedIterator => (
            Script("Iterator.from({ next() { return { done: true }; } })"),
            Refused("an iterator"),
        ),
        M::IteratorHelper => (Script("[1].values().map((x) => x)"), Refused("an iterator")),
        // The VM writes no slot its table does not list, so no script holds
        // one; the seam's own test marks an object so and asks.
        M::Unlisted => (Never, Refused("an object with an internal slot")),
    }
}

/// Further members of kinds that have more than one.
const ALSO: &[(K, Option<M>, &str, Outcome)] = &[
    (
        K::Instance,
        Some(M::Plain),
        "new (class { #hidden = 1; shown = 2; })()",
        Plain,
    ),
    (
        K::Instance,
        Some(M::Plain),
        "new (class { #method() { return 1; } get #got() { return 2; } set #got(v) {} static #held = 3; shown = 4; })()",
        Plain,
    ),
    (
        K::PrimitiveBox,
        None,
        "Object(Symbol('s'))",
        Refused("a symbol object"),
    ),
    (K::PrimitiveBox, None, "Object(10n)", Clones("BigInt")),
    (
        K::Proxy,
        None,
        "new Proxy(() => 1, {})",
        Refused("a function"),
    ),
    (
        K::TypedArray,
        None,
        "new DataView(new ArrayBuffer(2))",
        Clones("DataView"),
    ),
    (
        K::Instance,
        Some(M::IteratorHelper),
        "Iterator.concat([1])",
        Refused("an iterator"),
    ),
    (
        K::Instance,
        Some(M::IteratorHelper),
        "Iterator.zip([[1]])",
        Refused("an iterator"),
    ),
    (
        K::Instance,
        Some(M::Error),
        "new (class extends TypeError { #code = 1; })('m')",
        Clones("Error"),
    ),
];

/// The double: `100 * kind + mark` of the value, the mark 99 for a kind
/// that has none and the answer -1 for a value that is no handle. With a
/// second argument the first is the code of a kind, and the answer is what
/// the seam makes of a handle of that kind, which no script could pass.
struct Probe;

impl CloneProvider for Probe {
    fn install(&self, realm: &mut Realm, global: V) -> Run<()> {
        realm.define_structured_clone(global)
    }

    fn call(&self, cx: &mut CloneContext<'_>, args: &[V]) -> Run<V> {
        cx.call(args, |cx, value, unheld| {
            if unheld != V::UNDEFINED {
                let code = value.as_number().unwrap() as usize;
                let kind = CloneContext::handle_kinds().nth(code).unwrap();
                return match cx.kind(V::handle(kind, u32::MAX))? {
                    CloneKind::Refused(what) => Err(cx.refuse(what)),
                    _ => Ok(V::int(-1)),
                };
            }
            let Some((kind, _)) = value.reference() else {
                return Ok(V::int(-1));
            };
            let mark = match kind {
                K::Object | K::Instance => cx.mark(value)? as i32,
                _ => 99,
            };
            Ok(V::int(100 * kind as i32 + mark))
        })
    }
}

fn code(kind: K, mark: Option<M>) -> String {
    (100 * kind as i32 + mark.map_or(99, |mark| mark as i32)).to_string()
}

fn run(body: &str, provider: &'static dyn CloneProvider) -> String {
    let source = format!(
        "import * as namespace from './main.js';
         export function main(record) {{ {body} }}"
    );
    let graph = link("main.js", &source, &Default::default(), |_, name| {
        Some(Source {
            name: name.strip_prefix("./")?.into(),
            text: source.clone(),
        })
    })
    .unwrap();
    let artifact = compile_graph(&graph, &[]).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let mut realm = Realm::with_builtins(Limits::default(), Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
        .with_structured_clone(provider);
    if artifact.required_units & BuiltinUnit::Intl as u32 != 0 {
        realm = realm.with_intl(&exact_js_intl::EN);
    }
    realm.load(code).unwrap();
    let record = Value::record(vec![Value::Number(4.)]);
    let shape = Shape::Record(vec![("field".into(), Shape::Number)]);
    match realm.start_call("main", &[record], &[shape], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        other => format!("{other:?}"),
    }
}

/// What the unit made of the value of `expression`, rendered as `expected`
/// renders an outcome.
fn cloned(expression: &str) -> String {
    run(
        &format!(
            "const s = {expression}; let c;
             try {{ c = structuredClone(s); }} catch (e) {{ return e.name + ': ' + e.message; }}
             if (c === s) return 'itself';
             if (Object.getPrototypeOf(c) === Object.prototype) return 'plain';
             return 'clone ' + Object.prototype.toString.call(c);"
        ),
        &StructuredClone,
    )
}

fn expected(outcome: Outcome) -> String {
    match outcome {
        Itself => "itself".into(),
        Plain => "plain".into(),
        Clones(tag) => format!("clone [object {tag}]"),
        Refused(what) => format!("DataCloneError: {what} could not be cloned"),
    }
}

/// The rows that do not hold, each with what was answered.
fn wrong() -> (usize, Vec<String>) {
    let mut rows: Vec<(K, Option<M>, Held, Outcome)> = Vec::new();
    for kind in CloneContext::handle_kinds() {
        if let Some((held, outcome)) = of_kind(kind) {
            rows.push((kind, None, held, outcome));
        }
    }
    for mark in M::ALL {
        let (held, outcome) = of_mark(mark);
        // An object literal is an object and what a class or a built-in
        // makes is an instance; the double says which this one is.
        rows.push((K::Object, Some(mark), held, outcome));
    }
    let kinds = rows.len();
    for &(kind, mark, expression, outcome) in ALSO {
        rows.push((kind, mark, Script(expression), outcome));
    }
    let mut wrong = Vec::new();
    for (kind, mark, held, outcome) in rows {
        let name = format!("{kind:?} {mark:?} {held:?}");
        let expression = match held {
            Script(expression) => expression,
            Argument => "record",
            Never => {
                // A mark's own `Never` is the seam's test's; a kind's is asked
                // of the seam through the double, by a handle of the kind.
                if mark.is_none() {
                    let answer = run(
                        &format!(
                            "try {{ return String(structuredClone({}, true)); }} catch (e) {{ return e.name + ': ' + e.message; }}",
                            kind as u8
                        ),
                        &Probe,
                    );
                    if answer != expected(outcome) {
                        wrong.push(format!("{name}: {answer}"));
                    }
                }
                continue;
            }
        };
        let is = run(
            &format!("return String(structuredClone({expression}));"),
            &Probe,
        );
        let ordinary =
            mark.map(|mark| [code(K::Object, Some(mark)), code(K::Instance, Some(mark))]);
        let held_as_named = match &ordinary {
            Some(either) if !ALSO.iter().any(|row| row.2 == expression) => either.contains(&is),
            _ => is == code(kind, mark),
        };
        assert!(held_as_named, "{name}: the double answers {is}");
        let answer = cloned(expression);
        if answer != expected(outcome) {
            wrong.push(format!("{name}: {answer}"));
        }
    }
    (kinds, wrong)
}

#[test]
fn every_kind_of_object_has_the_outcome_serialization_gives_it() {
    let (kinds, wrong) = wrong();
    // 35 handle kinds, two of them divided by 10 marks.
    assert_eq!(CloneContext::handle_kinds().count(), 35);
    assert_eq!(kinds, 33 + 10);
    assert!(
        wrong.is_empty(),
        "{} rows of {kinds} kinds and {} further members:\n{}",
        wrong.len(),
        ALSO.len(),
        wrong.join("\n")
    );
}

/// The seeds: the harness tells a clone from a refusal and a plain object
/// from any other, which is what a walk that took an unlisted kind as a
/// plain object answered for an iterator helper.
#[test]
fn seeded_a_kind_taken_as_a_plain_object_is_told_apart() {
    assert_eq!(cloned("({ a: 1 })"), expected(Plain));
    assert_ne!(expected(Plain), expected(Refused("an iterator")));
    assert_ne!(expected(Plain), expected(Clones("Object")));
    assert_eq!(cloned("Object.create(null)"), expected(Plain));
    assert_eq!(
        cloned("Object.assign(Object.create({}), { a: 1 })"),
        expected(Plain)
    );
    // The double tells an object from an instance and one mark from another.
    assert_ne!(
        code(K::Object, Some(M::Plain)),
        code(K::Instance, Some(M::Plain))
    );
    assert_ne!(
        code(K::Instance, Some(M::Plain)),
        code(K::Instance, Some(M::IteratorHelper))
    );
}
