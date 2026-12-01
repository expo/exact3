//! Generic array, typed-array and collection calls whose lengths, indexes
//! and cursors sit on both sides of 2^31, 2^32 and 2^53. The replay example
//! prints one line per call (answer, fuel, image digest) natively and on
//! wasm32, and both must equal the pinned lines.
use exact_js_conformance::LocalHost;
use exact_js_syntax::{Mode, Options};
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};

const LENGTHS: [&str; 8] = [
    "2 ** 31 - 1",
    "2 ** 31",
    "2 ** 31 + 1",
    "2 ** 32 - 1",
    "2 ** 32",
    "2 ** 32 + 1",
    "2 ** 53 - 1",
    "2 ** 53",
];

const CALLS: [&str; 30] = [
    "Array.prototype.push.call(o)",
    "Array.prototype.push.call(o, 1) + '|' + o[L]",
    "Array.prototype.pop.call(o) + '|' + o.length",
    "Array.prototype.at.call(o, -1)",
    "Array.prototype.indexOf.call(o, 'a', L - 3)",
    "Array.prototype.lastIndexOf.call(o, 'b')",
    "Array.prototype.includes.call(o, 'a', -2)",
    "Array.prototype.findLast.call(o, x => x === 'a')",
    "Array.prototype.findLastIndex.call(o, x => x !== undefined)",
    "Array.prototype.reduceRight.call(o, (a, x) => a + x, '')",
    "Array.prototype.fill.call(o, 0, -1) && o[L - 1]",
    "Array.prototype.copyWithin.call(o, -1, -2) && o[L - 1]",
    "Array.prototype.slice.call(o, -2).join()",
    "Array.prototype.splice.call(o, -1, 1).join() + '|' + o.length",
    "Array.prototype.with.call(o, -1, 0).length",
    "Array.prototype.toSpliced.call(o, 0, 0).length",
    "Array.prototype.unshift.call(o)",
    "Array.prototype.keys.call(o).next().value",
    "Array.prototype.entries.call(o).next().value.join()",
    "Array.prototype.join.call(o)",
    "Array.from(o).length",
    "Math.max.apply(null, o)",
    "String.raw({raw: o})",
    "new Uint8Array(4).fill(1, L).join()",
    "new Uint8Array(4).at(L)",
    "new Uint8Array(4).indexOf(0, L - 3 > 3 ? 3 : 0)",
    "new Uint8Array(4).subarray(L).length",
    "new Uint8Array(4).set([1], L)",
    "Uint8Array.from(o).length",
    "new Set([L, L - 1]).has(L - 1) + '|' + new Map([[L, 1]]).get(L)",
];

const LIMITS: Limits = Limits {
    heap_bytes: 8 << 20,
    call_fuel: 200_000,
    task_fuel: 200_000,
    snapshot_holder_bytes: 8 << 20,
};

/// One line per call: its name, answer, fuel and the final image digest.
pub fn lines(schedule: super::Schedule) -> String {
    let mut out = String::new();
    for (l, length) in LENGTHS.iter().enumerate() {
        for (c, call) in CALLS.iter().enumerate() {
            let source = format!(
                "export function run() {{\n  const L = {length};\n  const o = {{length: L}};\n  o[L - 1] = 'a';\n  o[L - 2] = 'b';\n  try {{ return String({call}); }} catch (e) {{ return 'throw ' + e.name; }}\n}}\n"
            );
            let module =
                exact_js_syntax::parse(&source, Mode::Module, &Options::default()).unwrap();
            let artifact = schedule
                .artifact(&module)
                .unwrap_or_else(|e| panic!("{call}: {e:?}"));
            let code = Realm::verify_bytecode(&artifact.encode()).unwrap();
            let mut realm = Realm::with_builtins(LIMITS, Default::default(), &TypedArrays);
            realm.load(code).unwrap();
            let answer = match realm.start_call("run", &[], &[], &Shape::String, &mut LocalHost) {
                CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
                CallOutcome::Settled(Err(failure)) => format!("{failure:?}"),
                CallOutcome::Pending(_) => "pending".into(),
            };
            // A realm a trap retired has no image; its line says so.
            let digest: String = match realm.snapshot() {
                Ok(snapshot) => Realm::encode_snapshot(&snapshot)
                    .digest
                    .iter()
                    .take(8)
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
                Err(refusal) => refusal.code,
            };
            out += &format!(
                "target/{l}.{c}\t{}\t{}\t{digest}\n",
                answer.replace(['\t', '\n'], " "),
                realm.fuel_spent()
            );
        }
    }
    out
}
