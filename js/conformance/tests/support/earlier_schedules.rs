//! Programs encoded by the compiler of each earlier schedule that a program
//! may name: schedule 7 and schedule 8, as `encode` wrote them, schedule 9,
//! as `encode_for_authoring` did, and schedule 10, the compiled forms'
//! (LLP 1189 §12.5), as `encode` wrote them while that schedule was the
//! newest. `images/earlier-schedules.tsv` holds each program's bytes as that
//! compiler wrote them, with the answer, fuel, charge and image digest of its
//! first call; `record` writes those lines from the tree it is built in.
use exact_js_conformance::LocalHost;
use exact_js_value::Shape;
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{CallOutcome, JsRealm};
use sha2::{Digest, Sha256};

/// Each program's name, the export its call makes, and its source.
pub const PROGRAMS: [(&str, &str, &str); 2] = [
    (
        "collator",
        "locale",
        "export function locale() { return new Intl.Collator('en-GB').resolvedOptions().locale; }",
    ),
    (
        "forms",
        "main",
        r#"const out = [];
function made(x) { const k = x * 2; let r = 0; const f = () => k + x; r = 1; return [f, () => r]; }
class Base { a = 1; b = 'b'; ['c' + 1] = 3; #d = 4; static s = 5; get d() { return this.#d; } }
class Sub extends Base { e = this.a + 1; f = [1, 2]; constructor() { super(); this.g = 7; } }
function* gen() { yield 1; yield 2; }
export function main() {
  const [f, g] = made(3);
  out.push(f(), g());
  const fs = [];
  for (let i = 0; i < 3; i++) fs.push(() => i);
  for (const h of fs) out.push(h());
  for (const x of [1, , 3]) out.push(String(x));
  const m = new Map([[1, 'a'], [2, 'b']]);
  for (const [k, v] of m) { out.push(k + v); if (k === 1) m.set(3, 'c'); }
  for (const k of m.keys()) { out.push(k); break; }
  for (const v of new Set([4, 5])) out.push(v);
  for (const c of 'xy') out.push(c);
  for (const y of gen()) out.push(y);
  let closed = 0;
  const it = { [Symbol.iterator]() { let n = 0; return { next: () => ({ done: n > 2, value: n++ }), return() { closed++; return {}; } }; } };
  for (const z of it) { if (z === 1) break; out.push(z); }
  const s = new Sub();
  out.push(JSON.stringify(s), s.d, Sub.s);
  const sym = Symbol('k');
  const src = { get v() { return 9; }, [sym]: 1 };
  const o = { ...src, ...s, ...[6, 7], ...null, ...'pq', w: 8 };
  out.push(JSON.stringify(o), o[sym], closed);
  out.push(['b', 'a'].sort(new Intl.Collator('en').compare).join(''));
  return out.join(',');
}"#,
    ),
];

/// What a program's first call left: its answer, fuel, charge and the digest
/// of the image taken after it.
pub type Reading = (String, u64, usize, String);

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// The first call of `export` in a realm with the regional collation data,
/// typed arrays and regular expressions, from `bytes` as they were encoded.
pub fn reading(bytes: &[u8], export: &str) -> Reading {
    let units = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let mut realm = Realm::with_builtins(
        Default::default(),
        Default::default(),
        &exact_js_typed_arrays::TypedArrays,
    )
    .with_intl(&exact_js_intl::EN_AND_GB)
    .with_regexp(&exact_js_regexp::RegExp);
    realm
        .load(verify_with_units(bytes, units).unwrap())
        .unwrap();
    let answer = match realm.start_call(export, &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        other => format!("{other:?}"),
    };
    let image = Realm::encode_snapshot(&realm.snapshot().unwrap());
    let digest = hex(&Sha256::digest(&image.bytes));
    (answer, realm.fuel_spent(), realm.charged_bytes(), digest)
}

/// The fixture's lines: name, schedule, export, answer, fuel, charge, image
/// digest and the program's bytes, tab-separated, as the tree this is built
/// in writes them; the fixture is the tree of schedules 8 and 9's compiler.
#[allow(dead_code)]
pub fn record() -> String {
    let mut lines = String::new();
    for (name, export, source) in PROGRAMS {
        let graph =
            exact_js_syntax::modules::link("app.mjs", source, &Default::default(), |_, _| None)
                .unwrap();
        let artifact = exact_js_compile::compile_graph_with_provenance(&graph, &[])
            .unwrap()
            .0;
        let mut seventh = artifact.encode();
        seventh[8..12].copy_from_slice(&7u32.to_le_bytes());
        for bytes in [seventh, artifact.encode(), artifact.encode_for_authoring()] {
            let schedule = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
            let (answer, fuel, charge, digest) = reading(&bytes, export);
            lines += &format!(
                "{name}\t{schedule}\t{export}\t{answer}\t{fuel}\t{charge}\t{digest}\t{}\n",
                hex(&bytes)
            );
        }
    }
    lines
}
