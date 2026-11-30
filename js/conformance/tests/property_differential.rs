//! A generated differential of the property path (LLP 1189 §12.4): each
//! program runs statement by statement in a realm that takes every remembered
//! answer and in one that refuses them all (`Realm::refuse_remembered`: a read
//! site's entry, the span's reads, a shape walk, a store, a computed key and
//! an `instanceof` check all miss), and after every statement both must give
//! the same answer with the effects it caused in order, or the same thrown
//! value by identity, and the same fuel, charged bytes and image digest. In
//! both, the work a statement does without fuel (`unpaid`) is at most one
//! batch (4,096 units) for each unit of fuel it spent (`1189/fuel`).
//!
//! The alphabet is what the remembered answers assume stays fixed:
//! definition, redefinition as an accessor (a getter, a setter alone, a
//! throwing getter, a getter that changes or reparents the object it is read
//! from) and back, deletion then addition (the same count),
//! `Object.setPrototypeOf` on any object and on every object of a chain,
//! `Symbol.hasInstance` on a constructor and on `Function.prototype`, a proxy,
//! a record view and a record view under a proxy in the chain, a class and
//! its subclass, a bound function, an arrow and a method with a `prototype`,
//! frozen and sealed objects, dictionary and shaped storage on both sides,
//! integer-like keys, keys of 0 bytes to a megabyte in reads and stores (256
//! and 257 bytes among them, defined and as transitions), a prototype that
//! leaves its chain before a collection, and reads repeated at the same sites
//! between the changes. `found` holds the programs that took the property
//! path as first written to a wrong answer, fuel or work, each reduced; the
//! blocking pass runs them, `SHORT` generated programs and the counted tests,
//! and the hourly pass (`EXACT_JS_DIFFERENTIAL=<programs>`, `--ignored`) runs
//! as many as it is given from a seed (`EXACT_JS_DIFFERENTIAL_SEED`).
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_conformance::LocalHost;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{LongNameWork, Realm, Seed};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape, Value};

const PRELUDE: &str = "let log = [];
const sy = Symbol('sy');
const L0 = '', L1 = 'n'.repeat(300), L2 = 'k'.repeat(5000);
const L4 = 'w'.repeat(256), L5 = 'w'.repeat(257);
function L3() { return 'm'.repeat(1 << 20); }
const E1 = new TypeError('getter');
const thrown = [E1];
function caught(e) {
    let n = thrown.indexOf(e);
    if (n < 0) { n = thrown.length; thrown.push(e); }
    return 'throw ' + n + ' ' + show(e && e.message);
}
function show(v) {
    if (typeof v === 'symbol') return v.toString();
    if (typeof v === 'number' && v !== v) return 'NaN';
    if (typeof v === 'string') return v.length > 24 ? 'str' + v.length : v;
    if (v !== null && (typeof v === 'object' || typeof v === 'function')) return typeof v;
    return String(v);
}
function F() {}
class C { constructor() { this.a = 1; } m() { return 'cm'; } get g() { return 'cg'; } }
class D extends C { constructor() { super(); this.b = 2; } }
function ra(x) { return x.a; }
function rb(x) { return x.b; }
function re(x) { return x.e; }
function rz(x) { return x.zz; }
function rf(x) { return x.f0; }
function rp(x) { return x.prototype; }
function rk(x, k) { return x[k]; }
function rk2(x, k) { return x[k]; }
function io(x, c) { return x instanceof c; }
function io2(x, c) { return x instanceof c; }
function sa(x, v) { x.a = v; }
function se(x, v) { x.e = v; }
function sk(x, k, v) { x[k] = v; }
let o0, o1, o2, o3, p0, p1, p2, c0, c1, c2, K3, ow;
";

/// A program: its setup's declarations, then its statements, each a call.
#[derive(Clone, Debug)]
struct Program {
    setup: Vec<String>,
    statements: Vec<String>,
}

impl Program {
    fn source(&self) -> String {
        let mut out = String::from(PRELUDE);
        out.push_str("const S = [\n(rec, big) => {\n");
        for line in &self.setup {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("return 'ok'; },\n");
        for statement in &self.statements {
            out.push_str("(rec, big) => { ");
            out.push_str(statement);
            out.push_str(" },\n");
        }
        out.push_str(
            "];\nexport function main(i, rec, big) { const f = S[i]; let a; \
             try { a = show(f(rec, big)); } catch (e) { a = caught(e); } \
             return a + '#' + log.splice(0).join(','); }\n",
        );
        out
    }
}

/// What a statement left: its answer or outcome, fuel, charge and digest.
type Reading = (String, u64, usize, [u8; 32]);

fn fields(n: usize) -> (Vec<Value>, Vec<(String, Shape)>) {
    let mut values = vec![
        Value::Number(42.0),
        Value::str("rb"),
        Value::Bool(true),
        Value::str(&"r".repeat(1000)),
    ];
    let mut shapes = vec![
        ("a".to_owned(), Shape::Number),
        ("b".to_owned(), Shape::String),
        ("e".to_owned(), Shape::Bool),
        ("f0".to_owned(), Shape::String),
    ];
    for i in 0..n {
        values.push(Value::Number(i as f64));
        shapes.push((format!("k{i}"), Shape::Number));
    }
    (values, shapes)
}

/// The work a realm has done without fuel: the bytes hashed to find names'
/// atoms, and the bytes compared and copied for names over 256 bytes in
/// shape transitions, less one allowance, named and nothing wider: the
/// base's own share (`LongNameWork::awaited`), for each transition by such a
/// name its length, the copy a new node retains or the comparison that finds
/// the edge (LLP 1189, an awaited defect priced under the next fuel
/// schedule), taken statement by statement. A transition runs between two
/// fuel checks, so what a statement's long names do beyond that share is
/// held to one batch whatever fuel the statement spent.
fn unpaid(realm: &Realm) -> [u64; 3] {
    let long = realm.long_name_work();
    [
        realm.hashed_name_bytes(),
        long.compared + long.copied,
        long.awaited,
    ]
}

struct Run {
    readings: Vec<Reading>,
    /// Statements that did more unpaid work than their fuel pays for.
    unpaid: Vec<String>,
}

fn run(code: &exact_js_vm::VerifiedBytecode, statements: usize, refuse: bool) -> Run {
    let limits = Limits {
        call_fuel: 200_000_000,
        ..Limits::default()
    };
    let mut realm = Realm::with_builtins(limits, Default::default(), &TypedArrays);
    if refuse {
        realm.refuse_remembered();
    }
    realm.load(code.clone()).unwrap();
    let (small, small_shapes) = fields(2);
    let (large, large_shapes) = fields(64);
    let shapes = [
        Shape::Number,
        Shape::Record(small_shapes),
        Shape::Record(large_shapes),
    ];
    let mut out = Run {
        readings: vec![],
        unpaid: vec![],
    };
    for i in 0..=statements {
        let args = [
            Value::Number(i as f64),
            Value::Record(small.clone().into()),
            Value::Record(large.clone().into()),
        ];
        let (fuel, hashed) = (realm.fuel_spent(), unpaid(&realm));
        let answer = match realm.start_call("main", &args, &shapes, &Shape::String, &mut LocalHost)
        {
            CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
            other => format!("{other:?}"),
        };
        let fuel = realm.fuel_spent() - fuel;
        let [h, w, a] = unpaid(&realm);
        let (hashed, long) = (h - hashed[0], (w - hashed[1]).saturating_sub(a - hashed[2]));
        if hashed + long > 4096 * fuel.max(1) || long > 4096 {
            out.unpaid.push(format!(
                "statement {i} hashed {hashed} bytes and compared or copied {long} bytes of long \
                 names beyond the base's share, unpaid, for {fuel} fuel"
            ));
        }
        let digest = match realm.snapshot() {
            Ok(snapshot) => Realm::encode_snapshot(&snapshot).digest,
            Err(_) => [0; 32],
        };
        out.readings
            .push((answer, fuel, realm.charged_bytes(), digest));
        if realm.is_retired() {
            break;
        }
    }
    out
}

/// The first difference between the two realms, or work a statement did
/// not pay for, if any.
fn failure(program: &Program) -> Option<String> {
    let source = program.source();
    let code = match compile_and_verify::<Realm>(&source, Mode::Module, &Default::default()) {
        Ok((_, code)) => code,
        Err(e) => panic!("{e:?}\n{source}"),
    };
    let on = run(&code, program.statements.len(), false);
    let off = run(&code, program.statements.len(), true);
    if let Some(unpaid) = on.unpaid.first().or(off.unpaid.first()) {
        return Some(format!("unpaid work: {unpaid}"));
    }
    for (i, (a, b)) in on.readings.iter().zip(&off.readings).enumerate() {
        if a != b {
            let (da, db) = (&a.3[..4], &b.3[..4]);
            return Some(format!(
                "statement {i}: remembered ({:?}, fuel {}, charge {}, digest {da:02x?}) against \
                 refused ({:?}, fuel {}, charge {}, digest {db:02x?})",
                a.0, a.1, a.2, b.0, b.1, b.2
            ));
        }
    }
    (on.readings.len() != off.readings.len()).then(|| "one realm retired early".to_owned())
}

/// The smallest program found by dropping statements and declarations one at
/// a time while it still fails.
fn reduce(mut program: Program) -> Program {
    loop {
        let mut smaller = false;
        for i in (0..program.statements.len()).rev() {
            let mut candidate = program.clone();
            candidate.statements.remove(i);
            if failure(&candidate).is_some() {
                program = candidate;
                smaller = true;
            }
        }
        for i in (0..program.setup.len()).rev() {
            let mut candidate = program.clone();
            candidate.setup.remove(i);
            if failure(&candidate).is_some() {
                program = candidate;
                smaller = true;
            }
        }
        if !smaller {
            return program;
        }
    }
}

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const PROTOS: &[&str] = &[
    "{e: 'pe', b: 'pb'}",
    "(() => { const p = {a: 'pa', q: 0, b: 'pb', e: 'pe'}; delete p.q; return p; })()",
    "(() => { const p = {}; for (let i = 0; i < 70; i++) p['k' + i] = i; p.e = 'pe'; return p; })()",
    "C.prototype",
    "D.prototype",
    "Object.prototype",
    "new Proxy({e: 'xe'}, {})",
    "Object.create(big)",
    "big",
    "rec",
    "Object.freeze({e: 'fe', b: 'fb'})",
    "Function.prototype",
    "Object.create(null)",
    "new Proxy(rec, {})",
];

const OBJECTS: &[&str] = &[
    "{a: 1, b: 2, e: 5}",
    "{a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7}",
    "Object.create($P)",
    "(() => { const x = Object.create($P); x.a = 1; return x; })()",
    "(() => { const x = {a: 1, q: 0, b: 2, e: 5}; delete x.q; return x; })()",
    "new C()",
    "new D()",
    "Object.freeze({a: 1, e: 5})",
    "Object.seal({a: 1, e: 5})",
    "Object.create(null)",
    "new Proxy({a: 'xa'}, {})",
    "new F()",
    "Object.create(F.prototype)",
    "new Proxy(big, {})",
    "{0: 'i0', 1: 'i1', a: 1}",
    "new String('xy')",
];

const CONSTRUCTORS: &[&str] = &[
    "F",
    "C",
    "D",
    "F.bind(null)",
    "(() => { const A = () => {}; Object.defineProperty(A, 'prototype', {value: $P, writable: true, configurable: true}); return A; })()",
    "(() => { const m = ({ m() {} }).m; Object.defineProperty(m, 'prototype', {value: $P, writable: true, configurable: true}); return m; })()",
    "(() => { const f = Object.keys; Object.defineProperty(f, 'prototype', {value: $P, writable: true, configurable: true}); return f; })()",
    "(() => { function G() {} G.x = 1; G.y = 2; delete G.x; return G; })()",
    "new Proxy(F, {})",
    "Object",
    "Array",
];

const OBJECT_VARS: &[&str] = &["o0", "o1", "o2", "o3"];
const PROTO_VARS: &[&str] = &["p0", "p1", "p2"];
const CTOR_VARS: &[&str] = &["c0", "c1", "c2"];
const NAMES: &[&str] = &[
    "'a'",
    "'b'",
    "'e'",
    "'zz'",
    "'prototype'",
    "'0'",
    "1",
    "L4",
    "L5",
];
const COMPUTED: &[&str] = &[
    "'a'",
    "'e'",
    "String.fromCharCode(98)",
    "'z' + 'z'",
    "'prototype'",
    "L0",
    "L1",
    "L2",
    "sy",
    "Symbol.iterator",
    "Symbol.hasInstance",
    "'f0'",
    "'0'",
    "1",
    "'4294967295'",
    "L4",
    "L5",
];
const VALUES: &[&str] = &["7", "'v'", "p0", "p1", "o0", "undefined", "null"];
const READS: &[&str] = &["ra", "rb", "re", "rz", "rf", "rp"];

/// A prototype of 8 KB more than its keys, and what collects once it is
/// garbage: a megabyte made and dropped in 64 KB strings. The source makes no
/// `WeakRef` (the compiler emits none), so the charge stands in for one.
const LEAVING: &str = "Object.create({e: 'we', a: 'wa', w: 'q'.repeat(8192)})";
const COLLECT: &str = "for (let i = 0; i < 16; i++) 'q'.repeat(1 << 16); return 'gc';";

fn generate(rng: &mut Rng) -> Program {
    let mut setup = vec![];
    for var in PROTO_VARS {
        setup.push(format!("{var} = {};", rng.pick(PROTOS)));
    }
    for var in OBJECT_VARS {
        let p = rng.pick(PROTO_VARS);
        setup.push(format!("{var} = {};", rng.pick(OBJECTS).replace("$P", p)));
    }
    for var in CTOR_VARS {
        let p = rng.pick(PROTO_VARS);
        setup.push(format!(
            "{var} = {};",
            rng.pick(CONSTRUCTORS).replace("$P", p)
        ));
    }
    let count = 4 + rng.below(12);
    let mut statements: Vec<String> = vec![];
    // The symbol registry exists from the first `instanceof`; a check is
    // remembered only once it does.
    if rng.below(2) == 0 {
        statements.push("return io({}, Object);".to_owned());
    }
    let mut reads: Vec<String> = vec![];
    for _ in 0..count {
        let any = |rng: &mut Rng| -> String {
            match rng.below(5) {
                0 | 1 => rng.pick(OBJECT_VARS).to_owned(),
                2 => rng.pick(PROTO_VARS).to_owned(),
                3 => rng.pick(CTOR_VARS).to_owned(),
                _ => rng
                    .pick(&["Function.prototype", "Object.prototype", "rec", "big"])
                    .to_owned(),
            }
        };
        let read = |rng: &mut Rng| -> String {
            let target = any(rng);
            match rng.below(4) {
                0 => format!("return {}({target});", rng.pick(READS)),
                1 => {
                    let key = if rng.below(40) == 0 {
                        "K3"
                    } else {
                        rng.pick(COMPUTED)
                    };
                    format!("return {}({target}, {key});", rng.pick(&["rk", "rk2"]))
                }
                _ => format!(
                    "return {}({target}, {});",
                    rng.pick(&["io", "io2"]),
                    rng.pick(CTOR_VARS)
                ),
            }
        };
        let statement = match rng.below(14) {
            0..=3 => {
                let r = read(rng);
                reads.push(r.clone());
                r
            }
            4 | 5 if !reads.is_empty() => reads[rng.below(reads.len())].clone(),
            4 | 5 => read(rng),
            6 => format!(
                "Object.defineProperty({}, {}, {{value: {}, writable: true, enumerable: true, \
                 configurable: true}}); return 'd';",
                any(rng),
                rng.pick(NAMES),
                rng.pick(VALUES)
            ),
            7 => {
                let n = statements.len();
                let body = match rng.below(6) {
                    0 => format!("get() {{ log.push('g{n}'); return {}; }}", rng.pick(VALUES)),
                    1 => format!("set(v) {{ log.push('s{n}'); }}"),
                    2 => "get() { throw new TypeError('getter'); }".to_owned(),
                    3 => "get() { throw E1; }".to_owned(),
                    // A getter that changes the object it is read from.
                    4 => format!(
                        "get() {{ log.push('m{n}'); delete this.a; this.zz = {}; this[{}] = 1; \
                         return 'gm'; }}",
                        rng.pick(VALUES),
                        rng.pick(COMPUTED)
                    ),
                    _ => format!(
                        "get() {{ log.push('p{n}'); try {{ Object.setPrototypeOf(this, {}); }} \
                         catch (e) {{ log.push('x'); }} return 'gp'; }}",
                        rng.pick(&["p0", "p1", "p2", "null", "C.prototype"])
                    ),
                };
                format!(
                    "Object.defineProperty({}, {}, {{{body}, configurable: true}}); return 'acc';",
                    any(rng),
                    rng.pick(NAMES)
                )
            }
            8 => {
                let target = any(rng);
                let deleted = rng.pick(&["'a'", "'b'", "'e'", "'y'", "'length'", "'zz'"]);
                if rng.below(2) == 0 {
                    format!(
                        "delete {target}[{deleted}]; {target}[{}] = {}; return 'da';",
                        rng.pick(COMPUTED),
                        rng.pick(VALUES)
                    )
                } else {
                    format!(
                        "delete {target}[{deleted}]; Object.defineProperty({target}, {}, {{value: \
                         {}, writable: true, configurable: true}}); return 'dd';",
                        rng.pick(COMPUTED),
                        rng.pick(&["7", "p0", "() => false", "() => true"])
                    )
                }
            }
            9 => match rng.below(3) {
                0 => format!(
                    "Object.setPrototypeOf({}, {}); return 'sp';",
                    any(rng),
                    rng.pick(&["p0", "p1", "p2", "o0", "null", "C.prototype", "F.prototype"])
                ),
                // Every object of a chain gets a new prototype in front of
                // its old one.
                _ => format!(
                    "let x = {}; while (x !== null) {{ const q = Object.getPrototypeOf(x); \
                     if (q === null) break; try {{ Object.setPrototypeOf(x, Object.create(q)); }} \
                     catch (e) {{ log.push('x'); }} x = q; }} return 'sc';",
                    any(rng)
                ),
            },
            10 => {
                let target = rng.pick(&["c0", "c1", "c2", "Function.prototype", "p0"]);
                // A deletion first leaves the key count as it was.
                let deleted = match rng.below(3) {
                    0 => format!(
                        "delete {target}[{}]; ",
                        rng.pick(&["'y'", "'length'", "'e'"])
                    ),
                    _ => String::new(),
                };
                if rng.below(3) == 0 {
                    format!("delete {target}[Symbol.hasInstance]; return 'dh';")
                } else {
                    format!(
                        "{deleted}Object.defineProperty({target}, Symbol.hasInstance, {{value: () \
                         => {}, configurable: true}}); return 'h';",
                        rng.pick(&["true", "false"])
                    )
                }
            }
            11 => format!(
                "Object.{}({}); return 'f';",
                rng.pick(&["freeze", "seal", "preventExtensions"]),
                any(rng)
            ),
            12 => format!(
                "{}.prototype = {}; return 'pa';",
                rng.pick(CTOR_VARS),
                rng.pick(&["p0", "p1", "p2", "o0"])
            ),
            _ => match rng.below(3) {
                0 => format!(
                    "{}({}, {}); return 's';",
                    rng.pick(&["sa", "se"]),
                    any(rng),
                    rng.pick(VALUES)
                ),
                1 => format!(
                    "sk({}, {}, {}); return 's';",
                    any(rng),
                    if rng.below(20) == 0 {
                        "K3"
                    } else {
                        rng.pick(COMPUTED)
                    },
                    rng.pick(VALUES)
                ),
                _ => format!("delete {}[{}]; return 'del';", any(rng), rng.pick(COMPUTED)),
            },
        };
        statements.push(statement);
    }
    // A prototype only remembered entries could still hold once the chain
    // leaves it, then a collection (`COLLECT`): the charge after shows
    // whether anything kept it.
    if rng.below(6) == 0 {
        setup.push(format!("ow = {LEAVING};"));
        let at = rng.below(statements.len() + 1);
        statements.insert(
            at,
            "const v = re(ow) + rk(ow, 'a') + re(ow); Object.setPrototypeOf(ow, null); return v;"
                .to_owned(),
        );
        statements.push(COLLECT.to_owned());
    }
    if statements.iter().any(|s| s.contains("K3")) {
        setup.push("K3 = L3();".to_owned());
    }
    Program { setup, statements }
}

fn program(setup: &[&str], statements: &[&str]) -> Program {
    Program {
        setup: setup.iter().map(|s| s.to_string()).collect(),
        statements: statements.iter().map(|s| s.to_string()).collect(),
    }
}

/// Programs the property path as first written got wrong, reduced.
fn found() -> Vec<(&'static str, Program)> {
    vec![
        (
            "a getter redefining a remembered constructor's `prototype`",
            program(
                &[
                    "p0 = {};",
                    "c0 = (() => { const A = () => {}; Object.defineProperty(A, 'prototype', {value: p0, writable: true, configurable: true}); return A; })();",
                    "o0 = Object.create(p0);",
                ],
                &[
                    "return io(o0, Object);",
                    "return io(o0, c0);",
                    "Object.defineProperty(c0, 'prototype', {get() { log.push('g'); return p0; }, configurable: true}); return 'acc';",
                    "return io(o0, c0);",
                ],
            ),
        ),
        (
            "a setter alone in a remembered constructor's `prototype`",
            program(
                &[
                    "c0 = Object.keys; Object.defineProperty(c0, 'prototype', {set(v) {}});",
                    "o0 = {};",
                ],
                &["return io(o0, Object);", "return io(o0, c0);", "return io(o0, c0);"],
            ),
        ),
        (
            "a dictionary constructor given `Symbol.hasInstance` for a deleted key",
            program(
                &[
                    "c0 = (() => { function G() {} G.x = 1; G.y = 2; delete G.x; return G; })();",
                    "o0 = new c0();",
                ],
                &[
                    "return io(o0, c0);",
                    "delete c0.y; Object.defineProperty(c0, Symbol.hasInstance, {value: () => false, configurable: true}); return 'h';",
                    "return io(o0, c0);",
                ],
            ),
        ),
        (
            "a dictionary `Function.prototype` whose deletion and addition move `@@hasInstance`",
            program(
                &[
                    "Function.prototype.x = 1; Function.prototype.y = 2; delete Function.prototype.x;",
                    "o0 = new F();",
                ],
                &[
                    "return io(o0, Object);",
                    "return io(o0, F);",
                    "delete Function.prototype.apply; Function.prototype.z = 3; return 'da';",
                    "return io(o0, F);",
                ],
            ),
        ),
        (
            "a remembered computed read of a record view's field",
            program(&[], &["return rk(rec, 'a') + rk(rec, 'a');", "return rk(rec, 'a');"]),
        ),
        (
            "a dictionary prototype backed by a record view",
            program(
                &["o0 = Object.create(big);"],
                &["return rf(o0).length + rf(o0).length;"],
            ),
        ),
        (
            "a megabyte computed key on an empty object",
            program(
                &["o0 = Object.create(null);", "K3 = L3();"],
                &["for (let i = 0; i < 20; i++) rk(o0, K3); return 'r';"],
            ),
        ),
        (
            "a megabyte key stored on two empty objects",
            program(
                &["K3 = L3();"],
                &[
                    "const a = {}; sk(a, K3, 1); return 'n';",
                    "const b = {}; sk(b, K3, 2); return 'h';",
                ],
            ),
        ),
    ]
}

const SHORT: usize = 20;

fn generated(seed: u64, programs: usize) -> Vec<String> {
    let mut rng = Rng(seed);
    let mut failures = vec![];
    for n in 0..programs {
        let program = generate(&mut rng);
        if failure(&program).is_some() {
            let reduced = reduce(program);
            failures.push(format!(
                "program {n} of seed {seed}: {}\nsetup:\n{}\nstatements:\n{}",
                failure(&reduced).unwrap_or_default(),
                reduced.setup.join("\n"),
                reduced.statements.join("\n")
            ));
        }
    }
    failures
}

#[test]
fn remembered_answers_match_refused_ones_after_every_statement() {
    let mut failures = vec![];
    for (name, program) in found() {
        if let Some(failure) = failure(&program) {
            failures.push(format!("{name}: {failure}"));
        }
    }
    failures.extend(generated(1, SHORT));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
#[ignore = "the hourly pass"]
fn many_generated_programs_match_refused_ones() {
    let programs = std::env::var("EXACT_JS_DIFFERENTIAL")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(2_000);
    let seed = std::env::var("EXACT_JS_DIFFERENTIAL_SEED")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(2);
    let failures = generated(seed, programs);
    eprintln!(
        "{programs} programs from seed {seed}, {} failing",
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A read of an empty-shaped object answers before its name is looked up
/// for an atom: the first reads of two names of different lengths, after a
/// third has warmed the call, hash the same bytes.
#[test]
fn an_empty_shape_answers_before_its_name_is_hashed() {
    let long = "q".repeat(200);
    let source = format!(
        "const o = Object.create(null);
export function warm() {{ return String(o.w); }}
export function short() {{ return String(o.q); }}
export function long() {{ return String(o.{long}); }}"
    );
    let (_, code) =
        compile_and_verify::<Realm>(&source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::with_builtins(Limits::default(), Default::default(), &TypedArrays);
    realm.load(code).unwrap();
    let mut hashed = |name: &str| {
        let before = realm.hashed_name_bytes();
        let outcome = realm.start_call(name, &[], &[], &Shape::String, &mut LocalHost);
        assert!(
            matches!(outcome, CallOutcome::Settled(Ok(_))),
            "{outcome:?}"
        );
        realm.hashed_name_bytes() - before
    };
    hashed("warm");
    assert_eq!(hashed("short"), hashed("long"));
}

/// Remembering a computed read takes the place the metered walk handed
/// back and reads no holder again: the read of the last key of a 5,000-key
/// dictionary prototype reads its entries as often as in a realm that
/// remembers nothing, and once remembered reads none.
#[test]
fn remembering_a_computed_read_reads_no_entry_the_walk_did_not() {
    // A shaped object names the last key, so it has an atom to remember.
    let keys: String = (0..4999).map(|i| format!("\"k{i}\": {i}, ")).collect();
    let source = format!(
        "const p = JSON.parse('{{{keys}\"last\": 4999}}');
const named = {{last: 0}};
const r = Object.create(p); r.a1 = 1;
export function warm() {{ return 'w'; }}
export function read() {{ const k = 'last'; return '' + r[k] + named.last; }}"
    );
    let (_, code) =
        compile_and_verify::<Realm>(&source, Mode::Module, &Default::default()).unwrap();
    let limits = Limits {
        call_fuel: 1_000_000_000,
        ..Limits::default()
    };
    let mut realm = Realm::with_builtins(limits, Default::default(), &TypedArrays);
    realm.load(code).unwrap();
    realm.start_call("warm", &[], &[], &Shape::String, &mut LocalHost);
    let snapshot = realm.snapshot().unwrap();
    let entries = |realm: &mut Realm| {
        let mut out = vec![];
        for _ in 0..2 {
            let before = realm.counts().dictionary_entries.get();
            let outcome = realm.start_call("read", &[], &[], &Shape::String, &mut LocalHost);
            assert!(
                matches!(&outcome, CallOutcome::Settled(Ok(v)) if v.text() == "49990"),
                "{outcome:?}"
            );
            out.push(realm.counts().dictionary_entries.get() - before);
        }
        (out, realm.counts().keyed_hits.get())
    };
    let mut walking = Realm::fork(&snapshot).unwrap();
    walking.seed(Seed::KeyedWalk);
    let (walked, _) = entries(&mut walking);
    let (remembered, hits) = entries(&mut realm);
    assert_eq!(hits, 1, "the second read is remembered");
    assert_eq!(
        walked,
        [5000, 5000],
        "the walk reads every entry to the last"
    );
    assert_eq!(remembered, [5000, 0], "remembering reads no entry again");
}

/// A store that adds a property by a megabyte name probes the long-name
/// edges in place and copies the name once, into the node that retains it,
/// and the same store on another empty object finds the edge by one
/// comparison and copies nothing. The base copies the name twice on each
/// (2,097,152 bytes, measured by allocation) for the same 70 fuel and
/// compares it no less; its share, the name's length a transition, is LLP
/// 1189's awaited defect. A key built to probe the edges, as the path first
/// did (`Seed::LongEdgeKey`), is refused.
#[test]
fn a_long_name_store_copies_and_compares_no_more_than_the_base() {
    const MIB: u64 = 1 << 20;
    const BASE_COPIED: u64 = 2 * MIB;
    const BASE_FUEL: u64 = 70;
    let source = "const k = 'm'.repeat(1 << 20);
export function warm() { return 'w'; }
export function store() { const o = {}; o[k] = 1; return 's'; }";
    let (_, code) = compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let stores = |seed: bool| {
        let limits = Limits {
            call_fuel: 50_000_000,
            ..Limits::default()
        };
        let mut realm = Realm::new(limits, Default::default());
        if seed {
            realm.seed(Seed::LongEdgeKey);
        }
        realm.load(code.clone()).unwrap();
        realm.start_call("warm", &[], &[], &Shape::String, &mut LocalHost);
        let mut out = vec![];
        for _ in 0..2 {
            let (before, fuel) = (realm.long_name_work(), realm.fuel_spent());
            let outcome = realm.start_call("store", &[], &[], &Shape::String, &mut LocalHost);
            assert!(
                matches!(outcome, CallOutcome::Settled(Ok(_))),
                "{outcome:?}"
            );
            let after = realm.long_name_work();
            out.push((
                LongNameWork {
                    compared: after.compared - before.compared,
                    copied: after.copied - before.copied,
                    awaited: after.awaited - before.awaited,
                },
                realm.fuel_spent() - fuel,
            ));
        }
        out
    };
    let work = |compared, copied| LongNameWork {
        compared,
        copied,
        awaited: MIB,
    };
    let readings = stores(false);
    assert_eq!(
        readings,
        [(work(0, MIB), BASE_FUEL), (work(MIB, 0), BASE_FUEL)]
    );
    for (reading, _) in &readings {
        assert!(reading.compared + reading.copied <= BASE_COPIED);
        assert!(reading.compared + reading.copied <= reading.awaited);
    }
    for (reading, _) in stores(true) {
        assert!(
            reading.compared + reading.copied > reading.awaited,
            "{reading:?}"
        );
    }
}

/// A prototype that leaves its object's chain after remembered reads named
/// it is collected: after a collection the charge is its 8 KB less than when
/// the chain keeps it, in the realm that remembers as in the one that
/// refuses.
#[test]
fn a_prototype_only_remembered_reads_name_is_collected() {
    let charge = |leave: bool, refuse: bool| {
        let program = program(
            &[&format!("ow = {LEAVING};")],
            &[
                &format!(
                    "const v = re(ow) + rk(ow, 'a') + re(ow); \
                     if ({leave}) Object.setPrototypeOf(ow, null); return v;"
                ),
                COLLECT,
            ],
        );
        let (_, code) =
            compile_and_verify::<Realm>(&program.source(), Mode::Module, &Default::default())
                .unwrap();
        let readings = run(&code, 2, refuse).readings;
        assert_eq!(readings[1].0, "wewawe#");
        readings[2].2
    };
    for refuse in [false, true] {
        let (left, kept) = (charge(true, refuse), charge(false, refuse));
        assert!(kept >= left + 8192, "{left} left against {kept} kept");
    }
}
