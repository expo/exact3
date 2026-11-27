#![forbid(unsafe_code)]
//! Every method of Array.prototype in the registry is generic (ECMA-262
//! §23.1.3): it reads `length` and each element with Get and writes with Set.
//! Each is called on an array-like object, on an array whose middle element is
//! a hole filled through the prototype, and on an array whose middle element is
//! an accessor, and must answer, and leave the receiver, as it does on a plain
//! array holding the same values.
use exact_js_conformance::{Case, Expect};

#[derive(Clone, Copy, Debug)]
enum Receiver {
    ArrayLike,
    HoleThroughPrototype,
    Accessor,
}

const RECEIVERS: [Receiver; Receiver::Accessor as usize + 1] = [
    Receiver::ArrayLike,
    Receiver::HoleThroughPrototype,
    Receiver::Accessor,
];

impl Receiver {
    /// Declares `r` holding 3, 1, 2 the receiver's way, and `done()` that undoes
    /// anything the declaration changed outside `r`.
    fn prelude(self) -> &'static str {
        match self {
            Receiver::ArrayLike => "const r = {length: 3, 0: 3, 1: 1, 2: 2}; const done = () => {};",
            Receiver::HoleThroughPrototype => {
                "const r = [3, , 2]; Array.prototype[1] = 1; const done = () => { delete Array.prototype[1] };"
            }
            Receiver::Accessor => {
                "const r = [3, 0, 2]; let slot = 1;
                 Object.defineProperty(r, 1, {get() { return slot }, set(v) { slot = v }, enumerable: true, configurable: true});
                 const done = () => {};"
            }
        }
    }

    /// Whether the plain array is the right oracle for `method` on this receiver.
    fn compares(self, method: &str) -> bool {
        // An array-like is not spreadable for concat, and has no join of its own
        // for toString and toLocaleString to call.
        !matches!(
            (self, method),
            (
                Receiver::ArrayLike,
                "concat" | "toString" | "toLocaleString"
            )
        )
    }
}

/// The arguments each registry method is called with.
fn arguments(method: &str) -> &'static str {
    match method {
        "push" | "unshift" => "9, 8",
        "pop" | "shift" | "reverse" | "values" | "keys" | "entries" | "toString" | "toReversed"
        | "toLocaleString" => "",
        "slice" => "1",
        "splice" | "toSpliced" => "1, 1, 7",
        "concat" => "[5]",
        "indexOf" | "includes" | "lastIndexOf" => "1",
        "join" => "'-'",
        "map" => "(x, i) => x * 10 + i",
        "filter" => "x => x !== 3",
        "reduce" | "reduceRight" => "(a, x) => a * 10 + x, 0",
        "forEach" => "x => { seen.push(x) }",
        "find" | "findIndex" | "findLast" | "findLastIndex" => "x => x < 3",
        "some" => "x => x === 1",
        "every" => "x => x > 0",
        "flat" => "",
        "flatMap" => "x => [x, x + 1]",
        "sort" | "toSorted" => "(a, b) => a - b",
        "with" => "1, 4",
        "copyWithin" => "0, 1",
        "fill" => "6, 1, 2",
        other => panic!("no arguments declared for Array.prototype.{other}"),
    }
}

fn program(receiver: Receiver, method: &str) -> String {
    let args = arguments(method);
    format!(
        "function ser(v) {{
             if (v && typeof v === 'object' && typeof v.next === 'function') v = [...v];
             if (v === undefined) return 'u';
             return JSON.stringify(v);
         }}
         function call(r) {{
             const seen = [];
             let answer;
             try {{
                 const result = Array.prototype.{method}.call(r, {args});
                 answer = result === r ? 'this' : ser(result);
             }} catch (e) {{ answer = 'throw:' + e.name }}
             const after = [];
             for (let i = 0; i < r.length; i++) after.push(r[i]);
             return answer + ' ' + JSON.stringify(after) + ' ' + r.length + ' ' + seen.join();
         }}
         {prelude}
         const got = call(r);
         done();
         const want = call([3, 1, 2]);
         if (got !== want) throw new Error(got + ' / ' + want);
         return true;",
        prelude = receiver.prelude()
    )
}

#[test]
fn every_array_method_is_generic_over_its_receiver() {
    let mut failures = Vec::new();
    let mut compared = 0;
    let mut methods = Vec::new();
    for slot in 0u16..=255 {
        let Some(id) =
            exact_js_builtins_core::resolve("array", b"push").map(|push| push & 0xff00 | slot)
        else {
            break;
        };
        let Some(("array", name)) = exact_js_builtins_core::method(id) else {
            break;
        };
        methods.push(name);
    }
    for method in &methods {
        for receiver in RECEIVERS {
            if !receiver.compares(method) {
                continue;
            }
            let body = program(receiver, method);
            let case = Case {
                body: &body,
                expect: Expect::Truth,
            };
            compared += 1;
            if let Err(e) = case.run() {
                failures.push(format!("{method} on {receiver:?}: {e}"));
            }
        }
    }
    println!("compared {compared} calls over {} methods", methods.len());
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(methods.len() >= 35 && compared >= 3 * methods.len() - 3);
}

#[test]
fn seeded_a_method_that_skips_the_prototype_is_refused() {
    // Reading a hole as undefined instead of through the prototype answers
    // differently from the plain array.
    let body = program(Receiver::HoleThroughPrototype, "indexOf").replace(
        "Array.prototype[1] = 1;",
        "Array.prototype[1] = 1; r[1] = undefined;",
    );
    let case = Case {
        body: &body,
        expect: Expect::Truth,
    };
    assert!(case.run().is_err());
}

#[test]
fn seeded_flat_map_publishes_each_element_before_the_next_mapper() {
    use exact_js_compile::compile_artifact;
    use exact_js_conformance::LocalHost;
    use exact_js_syntax::{parse, Mode};
    use exact_js_vm::{verify_with_units, Realm};
    use exact_js_vm_api::{CallOutcome, Failure, JsRealm, Shape, Value};

    let source = "
        const target = {};
        let calls = 0;
        class A extends Array {
            static get [Symbol.species]() {
                return function C(n) {
                    if (n !== 0 || calls !== 0) throw Error('species');
                    return target;
                };
            }
        }
        const input = new A();
        for (let i = 0; i < SIZE; i++) input.push(i);
        delete input[1];
        const output = input.flatMap(function (value, index, original) {
            if (this !== target || original !== input || value !== index) throw Error('mapper');
            if (calls && Object.getOwnPropertyDescriptor(target, calls - 1).value !== (calls === 1 ? 0 : calls))
                throw Error('publication order');
            calls++;
            return value === 2 && SEED ? [value, value] : [value, ,];
        }, target);
        const of = Array.of.call(function C(n) { return {length: n + 10}; }, 6, 7);
        return calls === SIZE - 1 && output === target && !Object.hasOwn(target, 'length') &&
            Object.getOwnPropertyDescriptor(target, calls - 1).value === SIZE - 1 &&
            !Object.hasOwn(target, String(calls)) &&
            of.length === 2 && of[0] === 6 && of[1] === 7;
    ";
    for size in [8, 64] {
        for seed in [false, true] {
            let script = source
                .replace("SIZE", &size.to_string())
                .replace("SEED", &seed.to_string());
            let module = parse(
                &format!("export function run() {{ {script} }}"),
                Mode::Module,
                &Default::default(),
            )
            .unwrap();
            let artifact = compile_artifact(&module).unwrap();
            let bytecode = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
            let mut realm = Realm::new(Default::default(), Default::default())
                .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
                .with_normalizer(&exact_js_normalize::Unicode18);
            realm.load(bytecode).unwrap();
            let started = std::time::Instant::now();
            let before = realm.fuel_spent();
            let result = realm.start_call("run", &[], &[], &Shape::Bool, &mut LocalHost);
            println!(
                "flatMap length {size}, seed {seed}: {} fuel in {:?}",
                realm.fuel_spent() - before,
                started.elapsed()
            );
            if seed {
                assert!(
                    matches!(result, CallOutcome::Settled(Err(Failure::Thrown(e))) if e.text == "Error: publication order")
                );
            } else {
                assert_eq!(result, CallOutcome::Settled(Ok(Value::Bool(true))));
            }
        }
    }
}
