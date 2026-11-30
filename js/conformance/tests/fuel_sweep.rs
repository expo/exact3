#![forbid(unsafe_code)]
//! Every built-in identity the registry names, and every operator the compiler
//! emits for two operands, run with each parameter kind (a long string, a long
//! array, a large dictionary, a Map and a Set with long string keys) at two sizes
//! eightfold apart. Fuel is the count asserted: an operation whose time grows
//! with the input while its fuel does not does work it has not charged
//! (LLP 1189 E5). Time is recorded beside the counts to find such work; the
//! assertion is on fuel.
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_syntax::{parse, Mode};
use exact_js_value::Shape;
use exact_js_vm::{verify_with_units, Realm, TypedArrayProvider};
use exact_js_vm_api::*;
use exact_plan::Value;
use std::time::{Duration, Instant};

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {}

    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err("no host".into())
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    LongString,
    LongArray,
    LargeDictionary,
    MapLongKeys,
    SetLongKeys,
}

const KINDS: [Kind; Kind::SetLongKeys as usize + 1] = [
    Kind::LongString,
    Kind::LongArray,
    Kind::LargeDictionary,
    Kind::MapLongKeys,
    Kind::SetLongKeys,
];

impl Kind {
    /// The global holding this kind; `setup(n)` builds two of each, equal but distinct.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Kind::LongString => ("S", "S2"),
            Kind::LongArray => ("A", "A2"),
            Kind::LargeDictionary => ("D", "D2"),
            Kind::MapLongKeys => ("M", "M2"),
            Kind::SetLongKeys => ("T", "T2"),
        }
    }
}

const SETUP: &str = "
let S, S2, A, A2, D, D2, M, M2, T, T2, F, F2, B, B2, AB, DV, SB, BIG;
export function setup(n) {
    F = new Float64Array(n / 8).map((_, i) => i); F2 = F.slice();
    B = new BigInt64Array(n / 8).map((_, i) => BigInt(i)); B2 = B.slice();
    AB = new ArrayBuffer(n, {maxByteLength: 2 * n}); DV = new DataView(new ArrayBuffer(n));
    SB = new SharedArrayBuffer(n, {maxByteLength: 2 * n}); BIG = BigInt('1' + '0'.repeat(n / 64));
    S = 'k'.repeat(n); S2 = 'k'.repeat(n - 1) + 'k';
    A = []; A2 = [];
    for (let i = 0; i < n / 8; i++) { A.push(i); A2.push(i) }
    D = {}; D2 = {};
    for (let i = 0; i < n / 64; i++) { D['key' + i] = i; D2['key' + i] = i }
    M = new Map([[S + 'a', 1], [S + 'b', 2]]); M2 = new Map([[S2 + 'a', 1], [S2 + 'b', 2]]);
    T = new Set([S + 'a', S + 'b']); T2 = new Set([S2 + 'a', S2 + 'b']);
}
";

/// The object a registry group's members are installed on, or `None` for a
/// group whose unit this sweep does not link.
fn holder(group: &str) -> Option<&'static str> {
    Some(match group {
        "global" | "errors" | "Proxy" | "structured-clone" => "globalThis",
        "Object" => "Object",
        "object" | "object-proto" => "Object.prototype",
        "Array" | "array-keyed" => "Array",
        "array" => "Array.prototype",
        "String" => "String",
        "string" | "string-keyed" | "normalize" => "String.prototype",
        "Number" => "Number",
        "number" => "Number.prototype",
        "Math" => "Math",
        "JSON" => "JSON",
        "map" => "Map.prototype",
        "Map" => "Map",
        "set" => "Set.prototype",
        "weakMap" => "WeakMap.prototype",
        "weakSet" => "WeakSet.prototype",
        "Promise" | "promise-keyed" => "Promise",
        "promise" => "Promise.prototype",
        "Symbol" => "Symbol",
        "symbol" | "symbol-keyed" => "Symbol.prototype",
        "iterator" => "Object.getPrototypeOf([].values())",
        "Iterator" => "Iterator",
        "iterator-prototype" => "Iterator.prototype",
        "iterator-wrapper" => {
            "Object.getPrototypeOf(Iterator.from({next() {return {done: true}}}))"
        }
        "iterator-helper" => "Object.getPrototypeOf(Iterator.from([]).take(1))",
        "error-stack" => "Error.prototype",
        "function" | "function-keyed" => "Function.prototype",
        "boolean" => "Boolean.prototype",
        "generator" => "Object.getPrototypeOf(function* () {}).prototype",
        "async-generator" => "Object.getPrototypeOf(async function* () {}).prototype",
        "regexp" => "RegExp.prototype",
        "Reflect" => "Reflect",
        "Date" => "Date",
        "date" | "date-keyed" => "Date.prototype",
        "typed-array" => "Object.getPrototypeOf(Uint8Array.prototype)",
        "TypedArray" => "Object.getPrototypeOf(Uint8Array)",
        "typed-array-tag" => "Object.getPrototypeOf(Uint8Array.prototype)",
        "BigInt" => "BigInt",
        "bigint" => "BigInt.prototype",
        other => panic!("the sweep has no holder for registry group {other}"),
    })
}

/// An expression for the member `name` of `holder`.
fn member(holder: &str, name: &str) -> String {
    if let Some(symbol) = name
        .strip_prefix("get [Symbol.")
        .and_then(|s| s.strip_suffix(']'))
    {
        format!("Object.getOwnPropertyDescriptor({holder}, Symbol.{symbol}).get")
    } else if let Some(symbol) = name
        .strip_prefix("[Symbol.")
        .and_then(|s| s.strip_suffix(']'))
    {
        format!("{holder}[Symbol.{symbol}]")
    } else if let Some((access, property)) = name
        .split_once(' ')
        .filter(|(access, _)| matches!(*access, "get" | "set"))
    {
        format!("Object.getOwnPropertyDescriptor({holder}, {property:?}).{access}")
    } else {
        format!("{holder}[{name:?}]")
    }
}

/// Operators, each over `x` and `y`.
const OPERATORS: &[&str] = &[
    "x === y",
    "x == y",
    "x !== y",
    "x < y",
    "x <= y",
    "x > y",
    "x >= y",
    "x + y",
    "`${x}${y}`",
    "+x",
    "-x",
    "x * y",
    "x - y",
    "x & y",
    "x in y",
    "y[x]",
    "x instanceof Object",
    "typeof x",
    "!x",
    "x ?? y",
    "[...x]",
    "({...x})",
    "String(x)",
    "x[0]",
    "Array.prototype.at.call(x, -1)",
    "x.length",
    "delete x.key0",
    "Object.keys(x)",
    "JSON.stringify(x)",
    "{ for (const k in x) {} }",
    "{ for (const k of x) {} }",
    "{ const {key0, ...r} = x }",
    "{ switch (x) { case y: break } }",
];

struct Row {
    name: String,
    kind: &'static str,
    fuel: [u64; 2],
    time: [Duration; 2],
}

fn realm(source: &str, n: usize) -> Result<Realm, String> {
    let m = parse(source, Mode::Module, &Default::default()).map_err(|e| format!("{e:?}"))?;
    let artifact = compile_artifact(&m).map_err(|e| format!("{e:?}"))?;
    let program = verify_with_units(&artifact.encode(), artifact.required_units)
        .map_err(|e| format!("{e:?}"))?;
    let limits = Limits {
        call_fuel: 1 << 40,
        task_fuel: 1 << 40,
        ..Limits::default()
    };
    let mut realm = Realm::with_builtins(limits, Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts);
    if artifact.required_units & BuiltinUnit::Normalize as u32 != 0 {
        realm = realm.with_normalizer(&exact_js_normalize::Unicode18);
    }
    if artifact.required_units & BuiltinUnit::StructuredClone as u32 != 0 {
        realm = realm.with_structured_clone(&exact_js_structured_clone::StructuredClone);
    }
    if artifact.required_units & BuiltinUnit::RegExpProperties as u32 != 0 {
        realm = realm.with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES);
    } else if artifact.required_units & BuiltinUnit::RegExp as u32 != 0 {
        realm = realm.with_regexp(&exact_js_regexp::RegExp);
    }
    realm.load(program).map_err(|e| format!("{e:?}"))?;
    let arg = [Value::Number(n as f64)];
    match realm.start_call("setup", &arg, &[Shape::Number], &Shape::Unit, &mut Local) {
        CallOutcome::Settled(Ok(_)) => Ok(realm),
        other => Err(format!("setup answered {other:?}")),
    }
}

const SIZES: [usize; 2] = [8 << 10, 64 << 10];

/// The rows of a sweep: a name and, per kind, the statement it runs.
type Plan = Vec<(String, Vec<String>)>;

/// Runs every row's statement for every kind at both sizes, each in a fork of
/// one realm set up once per size, so no row sees another's effects. With
/// `catch`, a row's exception is its result; without it, a row that throws is
/// an error.
fn measure(plan: &Plan, catch: bool) -> (Vec<Row>, Vec<String>) {
    let mut source = String::from(SETUP);
    for (index, (_, bodies)) in plan.iter().enumerate() {
        for (kind, body) in bodies.iter().enumerate() {
            source += &if catch {
                format!("export function r{index}_{kind}() {{ try {{ {body} }} catch (e) {{}} }}\n")
            } else {
                format!("export function r{index}_{kind}() {{ {body}; }}\n")
            };
        }
    }
    let mut readings = vec![Vec::new(); plan.len()];
    let mut errors = Vec::new();
    for n in SIZES {
        let live = match realm(&source, n) {
            Ok(realm) => realm,
            Err(e) => return (vec![], vec![e]),
        };
        let snapshot = live.snapshot().unwrap();
        // The first forks of a snapshot pay the allocator's warm-up, a
        // constant that is not the work of the row they run; they are not
        // timed.
        for _ in 0..3 {
            let mut warm = Realm::fork(&snapshot).unwrap();
            let _ = warm.start_call("r0_0", &[], &[], &Shape::Unit, &mut Local);
        }
        for (index, (name, bodies)) in plan.iter().enumerate() {
            for kind in 0..bodies.len() {
                let mut realm = Realm::fork(&snapshot).unwrap();
                let before = realm.fuel_spent();
                let start = Instant::now();
                let export = format!("r{index}_{kind}");
                let outcome = realm.start_call(&export, &[], &[], &Shape::Unit, &mut Local);
                let time = start.elapsed();
                // A limit is a refusal the realm is right to make; the row is
                // still measured.
                if !matches!(
                    outcome,
                    CallOutcome::Settled(Ok(_)) | CallOutcome::Settled(Err(Failure::Limit(_)))
                ) {
                    errors.push(format!(
                        "{name} {} at {n}: {outcome:?}",
                        label(bodies, kind)
                    ));
                }
                readings[index].push((realm.fuel_spent() - before, time));
            }
        }
    }
    let mut rows = Vec::new();
    for (index, (name, bodies)) in plan.iter().enumerate() {
        let r = &readings[index];
        let count = bodies.len();
        if r.len() != 2 * count {
            continue;
        }
        for kind in 0..count {
            let (small, large) = (r[kind], r[count + kind]);
            rows.push(Row {
                name: name.clone(),
                kind: label(bodies, kind),
                fuel: [small.0, large.0],
                time: [small.1, large.1],
            });
        }
    }
    (rows, errors)
}

/// The parameter kind of a row's `kind`th body: one per kind, or a single
/// body over the unit receivers.
fn label(bodies: &[String], kind: usize) -> &'static str {
    const NAMES: [&str; 5] = [
        "LongString",
        "LongArray",
        "LargeDictionary",
        "MapLongKeys",
        "SetLongKeys",
    ];
    if bodies.len() == KINDS.len() {
        NAMES[kind]
    } else {
        ["UnitReceiver", "UnitReceiver64"][kind]
    }
}

/// Measures the flagged rows of `rows` once more, in realms of their own, and
/// keeps each reading's shorter time: a fresh fork's first call can pay the
/// allocator for memory an earlier row freed, a constant that is not the
/// row's work. A row stays flagged only if its excess repeats.
fn remeasure_flagged(plan: &Plan, rows: Vec<Row>, catch: bool) -> Vec<Row> {
    let flagged: std::collections::BTreeSet<String> = rows
        .iter()
        .filter(|row| uncharged(row))
        .map(|row| row.name.clone())
        .collect();
    if flagged.is_empty() {
        return rows;
    }
    let subset: Plan = plan
        .iter()
        .filter(|(name, _)| flagged.contains(name))
        .cloned()
        .collect();
    let mut again = Vec::new();
    for chunk in subset.chunks(16) {
        again.extend(measure(&chunk.to_vec(), catch).0);
    }
    rows.into_iter()
        .map(|mut row| {
            if let Some(other) = again
                .iter()
                .find(|other| other.name == row.name && other.kind == row.kind)
            {
                row.time = [
                    row.time[0].min(other.time[0]),
                    row.time[1].min(other.time[1]),
                ];
            }
            row
        })
        .collect()
}

/// A row whose time grows at least fourfold, to at least 100 µs, while its
/// fuel grows less than twofold, has done uncharged work proportional to its input.
fn uncharged(row: &Row) -> bool {
    let [t1, t8] = row.time.map(|t| t.as_secs_f64());
    let [f1, f8] = row.fuel.map(|f| f as f64);
    t8 >= 1e-4 && t8 >= 4. * t1 && f8 < 2. * f1
}

fn sweep(filter: impl Fn(&str) -> bool) -> (Vec<Row>, Vec<String>) {
    let mut plan: Plan = Vec::new();
    for group in 0u16..=255 {
        if exact_js_builtins_core::method(group << 8).is_none() {
            continue;
        }
        for slot in 0u16..=255 {
            let Some((group_name, name)) = exact_js_builtins_core::method(group << 8 | slot) else {
                break;
            };
            let Some(holder) = holder(group_name) else {
                continue;
            };
            let label = format!("{group_name}.{name}");
            // Internal helpers the compiler emits have no name a program can
            // reach; the BigInt constructor belongs to a unit this sweep does
            // not link.
            if name.starts_with('\0') || name == "BigInt" || !filter(&label) {
                continue;
            }
            let f = member(holder, name);
            // The receiver and first argument of one kind, then the receiver of
            // one kind with a long string first among the arguments.
            for (suffix, form) in [("", "{x}, {y}, {x}"), (" (S)", "{x}, S2, {y}")] {
                let bodies = KINDS
                    .iter()
                    .map(|kind| {
                        let (x, y) = kind.names();
                        let receiver = if group_name == "error-stack" {
                            format!("new Error({x})")
                        } else {
                            x.to_owned()
                        };
                        let args = form
                            .replacen("{x}", &receiver, 1)
                            .replace("{x}", x)
                            .replace("{y}", y);
                        format!("const f = {f}; if (typeof f === 'function') f.call({args})")
                    })
                    .collect();
                plan.push((format!("{label}{suffix}"), bodies));
            }
        }
    }
    for op in OPERATORS {
        if !filter(op) {
            continue;
        }
        let bodies = KINDS
            .iter()
            .map(|kind| {
                let (x, y) = kind.names();
                format!("const x = {x}, y = {y}; {op}")
            })
            .collect();
        plan.push((op.to_string(), bodies));
    }
    // A module of a few rows keeps each fork small.
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for chunk in plan.chunks(16) {
        let (r, e) = measure(&chunk.to_vec(), true);
        rows.extend(r);
        errors.extend(e);
    }
    (remeasure_flagged(&plan, rows, true), errors)
}

#[test]
#[ignore = "hourly: runs every registry identity at two sizes"]
fn every_operation_charges_work_that_grows_with_its_input() {
    let (rows, errors) = sweep(|_| true);
    let mut flagged = Vec::new();
    for row in &rows {
        let line = format!(
            "{} {} fuel={}/{} time={:?}/{:?}",
            row.name, row.kind, row.fuel[0], row.fuel[1], row.time[0], row.time[1]
        );
        println!("{line}");
        if uncharged(row) {
            flagged.push(line);
        }
    }
    println!(
        "{} rows, {} errors, {} flagged",
        rows.len(),
        errors.len(),
        flagged.len()
    );
    assert!(errors.is_empty(), "{errors:#?}");
    assert!(rows.len() >= 3000, "only {} rows ran", rows.len());
    assert!(
        flagged.is_empty(),
        "uncharged work:\n{}",
        flagged.join("\n")
    );
}

#[test]
#[ignore = "run with SWEEP_FILTER=<prefix> to sweep one family"]
fn one_family_charges_work_that_grows_with_its_input() {
    let prefix = std::env::var("SWEEP_FILTER").unwrap_or_default();
    let (rows, errors) = sweep(|label| label.starts_with(&prefix));
    for row in &rows {
        println!(
            "{} {} fuel={}/{} time={:?}/{:?} flagged={}",
            row.name,
            row.kind,
            row.fuel[0],
            row.fuel[1],
            row.time[0],
            row.time[1],
            uncharged(row)
        );
    }
    assert!(errors.is_empty(), "{errors:#?}");
}

#[test]
fn seeded_uncharged_string_work_is_flagged() {
    // A row whose time grows with its input and whose fuel stays flat is refused.
    let row = Row {
        name: "seed".into(),
        kind: "LongString",
        fuel: [10, 10],
        time: [Duration::from_micros(40), Duration::from_micros(320)],
    };
    assert!(uncharged(&row));
    // A real operation whose work grows with its receiver: `charAt` copies
    // the receiver's code units, and its fuel grows with them.
    let fuel = |n: usize| {
        let source =
            format!("const S = 'k'.repeat({n}); export function run() {{ return S.charAt(0) }}");
        let mut realm = realm(&format!("{source} export function setup(n) {{}}"), n).unwrap();
        let before = realm.fuel_spent();
        let outcome = realm.start_call("run", &[], &[], &Shape::String, &mut Local);
        assert!(
            matches!(outcome, CallOutcome::Settled(Ok(_))),
            "{outcome:?}"
        );
        realm.fuel_spent() - before
    };
    let (small, large) = (fuel(SIZES[0]), fuel(SIZES[1]));
    assert!(large >= 4 * small, "charAt fuel {small} then {large}");
}

/// The statement that makes a unit identity succeed over the size-n receivers
/// `F` and `B` (as `@X`, with `@Y` its copy, element `@V` and a missing
/// element `@W`), `AB`,
/// `DV`, `SB`, `A`, `S` and `BIG`; `None` for an identity without one, which
/// fails the coverage check.
fn unit_body(holder: &str, name: &str) -> Option<&'static str> {
    Some(match (holder, name) {
        ("typed", "slice") => "@X.slice(1)",
        ("typed", "subarray") => "@X.subarray(1)",
        ("typed", "fill") => "@X.fill(@V)",
        ("typed", "set") => "@X.set(@Y)",
        ("typed", "length") => "@X.length",
        ("typed", "byteLength") => "@X.byteLength",
        ("typed", "byteOffset") => "@X.byteOffset",
        ("typed", "buffer") => "@X.buffer",
        ("typed", "at") => "@X.at(-1)",
        ("typed", "copyWithin") => "@X.copyWithin(0, 1)",
        ("typed", "every") => "if (!@X.every(() => true)) throw 0",
        ("typed", "filter") => "@X.filter(() => true)",
        ("typed", "find") => "@X.find(() => false)",
        ("typed", "findIndex") => "@X.findIndex(() => false)",
        ("typed", "findLast") => "@X.findLast(() => false)",
        ("typed", "findLastIndex") => "@X.findLastIndex(() => false)",
        ("typed", "forEach") => "@X.forEach(() => {})",
        ("typed", "includes") => "@X.includes(@W)",
        ("typed", "indexOf") => "@X.indexOf(@W)",
        ("typed", "join") => "@X.join()",
        ("typed", "lastIndexOf") => "@X.lastIndexOf(@W)",
        ("typed", "map") => "@X.map((x) => x)",
        ("typed", "reduce") => "@X.reduce((a) => a)",
        ("typed", "reduceRight") => "@X.reduceRight((a) => a)",
        ("typed", "reverse") => "@X.reverse()",
        ("typed", "some") => "@X.some(() => false)",
        ("typed", "sort") => "@X.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))",
        ("typed", "toReversed") => "@X.toReversed()",
        ("typed", "toSorted") => "@X.toSorted((a, b) => (a < b ? -1 : a > b ? 1 : 0))",
        ("typed", "toString") => "@X.toString()",
        ("typed", "with") => "@X.with(0, @V)",
        ("typed-array", "toLocaleString") => "@X.toLocaleString()",
        ("typed-array", "values") => "for (const v of @X.values()) {}",
        ("typed-array", "keys") => "for (const v of @X.keys()) {}",
        ("typed-array", "entries") => "for (const v of @X.entries()) {}",
        ("data", "getUint8") => "DV.getUint8(0)",
        ("data", "setUint8") => "DV.setUint8(0, 1)",
        ("data", "getInt8") => "DV.getInt8(0)",
        ("data", "setInt8") => "DV.setInt8(0, -1)",
        ("data", "getInt16") => "DV.getInt16(0)",
        ("data", "setInt16") => "DV.setInt16(0, -1)",
        ("data", "getUint16") => "DV.getUint16(0)",
        ("data", "setUint16") => "DV.setUint16(0, 1)",
        ("data", "getFloat16") => "DV.getFloat16(0)",
        ("data", "setFloat16") => "DV.setFloat16(0, 1.5)",
        ("data", "getBigInt64") => "DV.getBigInt64(0)",
        ("data", "setBigInt64") => "DV.setBigInt64(0, -1n)",
        ("data", "getBigUint64") => "DV.getBigUint64(0)",
        ("data", "setBigUint64") => "DV.setBigUint64(0, 1n)",
        ("data", "getInt32") => "DV.getInt32(0)",
        ("data", "setInt32") => "DV.setInt32(0, 1)",
        ("data", "getUint32") => "DV.getUint32(0)",
        ("data", "setUint32") => "DV.setUint32(0, 1)",
        ("data", "getFloat32") => "DV.getFloat32(0)",
        ("data", "setFloat32") => "DV.setFloat32(0, 1)",
        ("data", "getFloat64") => "DV.getFloat64(0)",
        ("data", "setFloat64") => "DV.setFloat64(0, 1)",
        ("data", "byteLength") => "DV.byteLength",
        ("data", "byteOffset") => "DV.byteOffset",
        ("data", "buffer") => "DV.buffer",
        ("buffer", "slice") => "AB.slice(0)",
        ("buffer", "byteLength") => "AB.byteLength",
        ("buffer", "resize") => "AB.resize(AB.byteLength + 8)",
        ("buffer", "maxByteLength") => "AB.maxByteLength",
        ("buffer", "resizable") => "AB.resizable",
        ("buffer", "detached") => "AB.detached",
        ("buffer", "transfer") => "AB.transfer()",
        ("buffer", "transferToFixedLength") => "AB.transferToFixedLength()",
        ("buffer-static", "isView") => "ArrayBuffer.isView(F)",
        ("shared", "grow") => "SB.grow(SB.byteLength + 8)",
        ("shared", "growable") => "SB.growable",
        ("shared", "maxByteLength") => "SB.maxByteLength",
        ("shared", "byteLength") => "SB.byteLength",
        ("constructor", "ArrayBuffer") => "new ArrayBuffer(A.length * 8)",
        ("constructor", "SharedArrayBuffer") => "new SharedArrayBuffer(A.length * 8)",
        ("constructor", "DataView") => "new DataView(AB)",
        ("constructor", "BigInt64Array" | "BigUint64Array") => "new C(B)",
        ("constructor", _) => "new C(A)",
        ("Iterator", "from") => "Iterator.from(A).toArray()",
        ("Iterator", "concat") => {
            "Iterator.concat(A.values().take(8), A.values().take(8)).toArray()"
        }
        ("Iterator", "zip") => "Iterator.zip([A.values().take(8), A.values().take(8)]).toArray()",
        ("Iterator", "zipKeyed") => {
            "Iterator.zipKeyed({x: A.values().take(8), y: A.values().take(8)}).toArray()"
        }
        ("iterator-prototype", "toArray") => "A.values().toArray()",
        ("iterator-prototype", "reduce") => "A.values().reduce((a) => a)",
        ("iterator-prototype", "every") => "if (!A.values().every(() => true)) throw 0",
        ("iterator-prototype", "some") => "A.values().some(() => false)",
        ("iterator-prototype", "find") => "A.values().find(() => false)",
        ("iterator-prototype", "forEach") => "A.values().forEach(() => {})",
        ("iterator-prototype", "map") => "A.values().map((x) => x).toArray()",
        ("iterator-prototype", "filter") => "A.values().filter(() => true).toArray()",
        ("iterator-prototype", "take") => "A.values().take(A.length).toArray()",
        ("iterator-prototype", "drop") => "A.values().drop(1).toArray()",
        ("iterator-prototype", "flatMap") => "A.values().flatMap((x) => [x]).toArray()",
        ("iterator-prototype", "includes") => "A.values().take(8).includes(-1)",
        ("iterator-prototype", "join") => "A.values().take(8).join(',')",
        ("iterator-prototype", "chunks") => "A.values().take(8).chunks(4).toArray()",
        ("iterator-prototype", "windows") => "A.values().take(8).windows(4).toArray()",
        ("normalize", "normalize") => "S.normalize('NFC')",
        ("structured-clone", "structuredClone") => "structuredClone([S, A, D, M, T, F, AB, DV])",
        ("TypedArray", "from") => "Int32Array.from(A); BigInt64Array.from(B)",
        ("TypedArray", "of") => "Int32Array.of(...A); BigInt64Array.of(...B)",
        ("TypedArray", "get [Symbol.species]") => {
            "if (Float64Array[Symbol.species] !== Float64Array) throw 0"
        }
        ("typed-array-tag", "get [Symbol.toStringTag]") => {
            "if (F[Symbol.toStringTag] !== 'Float64Array') throw 0"
        }
        ("promise-keyed", "get [Symbol.species]") => {
            "if (Promise[Symbol.species] !== Promise) throw 0"
        }
        ("iterator-wrapper", "next") => "Iterator.from({next() { return {done: true} }}).next()",
        ("Map", "groupBy") => "Map.groupBy(A, x => x % 2)",
        ("Math", "sumPrecise") => "Math.sumPrecise(A)",
        ("iterator-wrapper", "return") => {
            "Iterator.from({next() { return {done: true} }}).return()"
        }
        ("iterator-helper", "next") => "A.values().map((x) => x).next()",
        ("iterator-helper", "return") => "A.values().map((x) => x).return()",
        ("error-stack", "get stack") => "if (typeof new Error(S).stack !== 'string') throw 0",
        ("error-stack", "set stack") => {
            "{ const e = new Error(S); e.stack = S; if (e.stack !== S) throw 0 }"
        }
        ("BigInt", "asIntN") => "BigInt.asIntN(64, BIG)",
        ("BigInt", "asUintN") => "BigInt.asUintN(64, BIG)",
        ("bigint", "toString") => "BIG.toString()",
        ("bigint", "valueOf") => "BIG.valueOf()",
        ("bigint", "toLocaleString") => "BIG.toLocaleString()",
        ("global", "encodeURI") => "encodeURI(S)",
        ("global", "encodeURIComponent") => "encodeURIComponent(S)",
        ("global", "decodeURI") => "decodeURI(S)",
        ("global", "decodeURIComponent") => "decodeURIComponent(S)",
        _ => return None,
    })
}

/// Core registry groups whose identities the units added; each has a
/// succeeding row.
const UNIT_GROUPS: &[&str] = &[
    "typed-array",
    "Iterator",
    "iterator-prototype",
    "iterator-wrapper",
    "iterator-helper",
    "normalize",
    "structured-clone",
    "TypedArray",
    "typed-array-tag",
    "promise-keyed",
    "Map",
    "error-stack",
    "BigInt",
    "bigint",
];
const URI: &[&str] = &[
    "encodeURI",
    "encodeURIComponent",
    "decodeURI",
    "decodeURIComponent",
];

/// Every provider identity (the numeric and 64-bit typed-array units) and
/// every identity of the unit groups of the core registry, each as a row with
/// a receiver that makes it succeed; and the identities that have none.
fn unit_plan() -> (Plan, Vec<String>) {
    let mut plan: Plan = Vec::new();
    let mut missing = Vec::new();
    let mut add = |holder: &str, name: &str, bodies: Vec<String>| {
        plan.push((format!("{holder}.{name}"), bodies));
    };
    let typed = |body: &str| {
        vec![
            body.replace("@Y", "F2")
                .replace("@X", "F")
                .replace("@V", "1")
                .replace("@W", "-1"),
            body.replace("@Y", "B2")
                .replace("@X", "B")
                .replace("@V", "1n")
                .replace("@W", "-1n"),
        ]
    };
    let provider = &BigIntTypedArrays;
    for (id, holder) in [(0u16, "buffer"), (1, "data"), (2, "typed"), (13, "shared")] {
        for member in provider.prototype_members(id) {
            let name = std::str::from_utf8(member.name).unwrap();
            match unit_body(holder, name) {
                Some(body) if holder == "typed" => add(holder, name, typed(body)),
                Some(body) => add(holder, name, vec![body.to_owned()]),
                None => missing.push(format!("{holder}.{name}")),
            }
        }
    }
    for member in provider.constructor_members(0) {
        let name = std::str::from_utf8(member.name).unwrap();
        match unit_body("buffer-static", name) {
            Some(body) => add("buffer-static", name, vec![body.to_owned()]),
            None => missing.push(format!("ArrayBuffer.{name}")),
        }
    }
    for id in 0u16..=255 {
        let Some(name) = provider.constructor_name(id) else {
            continue;
        };
        let name = std::str::from_utf8(name).unwrap();
        let body = unit_body("constructor", name).unwrap().replace('C', name);
        add("constructor", name, vec![body]);
    }
    for group in 0u16..=255 {
        for slot in 0u16..=255 {
            let Some((group_name, name)) = exact_js_builtins_core::method(group << 8 | slot) else {
                break;
            };
            let unit = UNIT_GROUPS.contains(&group_name)
                || group_name == "global" && URI.contains(&name)
                || (group_name, name) == ("Math", "sumPrecise");
            if !unit {
                continue;
            }
            match unit_body(group_name, name) {
                Some(body) if group_name == "typed-array" => add(group_name, name, typed(body)),
                Some(body) => add(group_name, name, vec![body.to_owned()]),
                None => missing.push(format!("{group_name}.{name}")),
            }
        }
    }
    (plan, missing)
}

#[test]
fn every_unit_identity_has_a_succeeding_row() {
    let (plan, missing) = unit_plan();
    assert!(missing.is_empty(), "identities without a row: {missing:?}");
    // The numeric and 64-bit typed prototypes, DataView, both buffers, the
    // constructors and the unit groups of the core registry.
    assert!(plan.len() >= 100, "only {} rows", plan.len());
}

#[test]
#[ignore = "hourly: runs every unit identity at two sizes and fails a row that throws"]
fn every_operation_of_the_units_succeeds_and_charges_its_work() {
    let (plan, missing) = unit_plan();
    assert!(missing.is_empty(), "identities without a row: {missing:?}");
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for chunk in plan.chunks(16) {
        let (r, e) = measure(&chunk.to_vec(), false);
        rows.extend(r);
        errors.extend(e);
    }
    let rows = remeasure_flagged(&plan, rows, false);
    let mut flagged = Vec::new();
    for row in &rows {
        let line = format!(
            "{} {} fuel={}/{} time={:?}/{:?}",
            row.name, row.kind, row.fuel[0], row.fuel[1], row.time[0], row.time[1]
        );
        println!("{line}");
        if uncharged(row) {
            flagged.push(line);
        }
    }
    let bodies: usize = plan.iter().map(|(_, b)| b.len()).sum();
    println!(
        "{} rows, {} errors, {} flagged",
        rows.len(),
        errors.len(),
        flagged.len()
    );
    assert!(
        errors.is_empty(),
        "rows that did not succeed:\n{}",
        errors.join("\n")
    );
    assert_eq!(rows.len(), bodies, "every row ran at both sizes");
    assert!(
        flagged.is_empty(),
        "uncharged work:\n{}",
        flagged.join("\n")
    );
}

#[test]
fn seeded_a_unit_row_that_throws_is_an_error() {
    // The same measurement refuses a row whose operation throws on its receiver.
    let plan: Plan = vec![("seed".into(), vec!["F.with(F.length, 1)".into()])];
    let (rows, errors) = measure(&plan, false);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("RangeError"), "{errors:?}");
    assert_eq!(rows.len(), 1);
}

#[test]
fn seeded_an_excess_that_does_not_repeat_is_cleared() {
    // A cheap row given an excess its second reading does not repeat is
    // measured again for real and cleared; one that repeats stays flagged.
    let plan: Plan = vec![("seed".into(), vec!["F.length".into()])];
    let (mut rows, errors) = measure(&plan, false);
    assert!(errors.is_empty(), "{errors:?}");
    rows[0].time[1] = rows[0].time[0] * 40 + Duration::from_millis(5);
    assert!(uncharged(&rows[0]));
    let cleared = remeasure_flagged(&plan, rows, false);
    assert!(!uncharged(&cleared[0]), "{:?}", cleared[0].time);
}

/// Coverage credit comes from execution: every registry identity a program
/// can name is called by a case here, and a development build's realm
/// records that it ran. The internal helpers the compiler emits, which no
/// program can name, are reported and not credited.
#[cfg(debug_assertions)]
#[test]
fn every_nameable_registry_identity_ran_in_a_case() {
    let mut cases = Vec::new();
    let mut internal = Vec::new();
    for group in 0u16..=255 {
        if exact_js_builtins_core::method(group << 8).is_none() {
            continue;
        }
        for slot in 0u16..=255 {
            let id = group << 8 | slot;
            let Some((group_name, name)) = exact_js_builtins_core::method(id) else {
                break;
            };
            let identity = exact_js_builtins_core::identity(id).unwrap();
            if name.starts_with('\0') {
                internal.push(format!("{group_name}.{}", name.trim_start_matches('\0')));
                continue;
            }
            let Some(holder) = holder(group_name) else {
                continue;
            };
            let receiver = if group_name == "error-stack" {
                "new Error('e')"
            } else {
                "x"
            };
            let label = format!("{group_name}.{name}");
            // Identities a program reaches by another path than their
            // registry group's holder.
            let f = match label.as_str() {
                "regexp.RegExp" => "RegExp".to_owned(),
                "regexp.[Symbol.species]" => {
                    "Object.getOwnPropertyDescriptor(RegExp, Symbol.species).get".to_owned()
                }
                "regexp.match" | "regexp.matchAll" | "regexp.search" => {
                    format!("String.prototype.{name}")
                }
                "regexp.next" => "Object.getPrototypeOf('a'.matchAll(/a/g)).next".to_owned(),
                "Proxy.revocable" => "Proxy.revocable".to_owned(),
                "function.throwTypeError" => {
                    "(function () { return Object.getOwnPropertyDescriptor(arguments, 'callee').get })()"
                        .to_owned()
                }
                _ if name.is_empty() => holder.to_owned(),
                _ => member(holder, name),
            };
            let index = cases.len();
            let call = format!(
                "try {{ const f = {f}; if (typeof f === 'function') f.call({receiver}, y, x); else skipped.push({index}); }} catch (e) {{}}"
            );
            cases.push((identity, label, call));
        }
    }
    let mut missing = Vec::new();
    let mut values = Vec::new();
    for chunk in cases.chunks(64) {
        let body: String = chunk.iter().map(|(_, _, call)| call.as_str()).collect();
        let source = format!(
            "export function setup(n) {{}}
             export function main() {{
                 const x = [1, 2, 3], y = 'ab', skipped = [];
                 const symbols = [Symbol.iterator, Symbol.species, Symbol.toStringTag];
                 {body} return skipped.join();
             }}"
        );
        let mut realm = realm(&source, 8).unwrap();
        let ran = realm.start_call("main", &[], &[], &Shape::String, &mut Local);
        let CallOutcome::Settled(Ok(skipped)) = ran else {
            panic!("{ran:?}");
        };
        let skipped: Vec<usize> = skipped
            .text()
            .split(',')
            .filter_map(|i| i.parse().ok())
            .collect();
        for ((group, operation), label, _) in chunk {
            let index = cases.iter().position(|(_, l, _)| l == label).unwrap();
            if realm.executed(*group, *operation) {
                continue;
            }
            if skipped.contains(&index) {
                values.push(label.clone());
            } else {
                missing.push(label.clone());
            }
        }
    }
    println!(
        "{} of {} nameable identities ran; {} name a value that is not a function ({}); \
         {} internal helpers are not credited: {}",
        cases.len() - missing.len() - values.len(),
        cases.len(),
        values.len(),
        values.join(", "),
        internal.len(),
        internal.join(", ")
    );
    assert!(missing.is_empty(), "no executed case: {missing:?}");
}
