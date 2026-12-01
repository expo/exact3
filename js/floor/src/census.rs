//! The names of `js/vm`'s built-in members, read once a realm from a
//! `js/vm` realm with every unit, so that a member the floor lacks is
//! refused where `js/vm` has it, rather than read as absent.
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use std::collections::HashSet;

/// Each group the floor names its built-ins by, and the record `js/vm`
/// holds that group's members on.
const PROBE: &str = r#"
const WELL_KNOWN = ["asyncIterator", "hasInstance", "isConcatSpreadable", "iterator", "match",
  "matchAll", "replace", "search", "species", "split", "toPrimitive", "toStringTag", "unscopables"];
export function names() {
  const it = typeof Iterator === "undefined" ? undefined : Iterator;
  const roots = [
    ["array", Array.prototype], ["Array", Array], ["object", Object.prototype], ["Object", Object],
    ["function", Function.prototype], ["Function", Function], ["string", String.prototype],
    ["String", String], ["number", Number.prototype], ["Number", Number],
    ["boolean", Boolean.prototype], ["Boolean", Boolean], ["symbol", Symbol.prototype],
    ["Symbol", Symbol], ["bigint", BigInt.prototype], ["BigInt", BigInt], ["map", Map.prototype],
    ["Map", Map], ["set", Set.prototype], ["Set", Set], ["weakMap", WeakMap.prototype],
    ["WeakMap", WeakMap], ["weakSet", WeakSet.prototype], ["WeakSet", WeakSet],
    ["promise", Promise.prototype], ["Promise", Promise], ["date", Date.prototype], ["Date", Date],
    ["regexp", RegExp.prototype], ["RegExp", RegExp], ["arrayBuffer", ArrayBuffer.prototype],
    ["ArrayBuffer", ArrayBuffer], ["typed-array", Object.getPrototypeOf(Uint8Array.prototype)],
    ["Math", Math], ["JSON", JSON], ["Reflect", Reflect],
    ["generator", Object.getPrototypeOf(function* () {}).prototype],
    ["Iterator", it], ["iterator", it && it.prototype], ["Error", Error], ["error", Error.prototype],
    ["TypedArray", Object.getPrototypeOf(Uint8Array)], ["DataView", DataView],
    ["dataView", DataView.prototype],
  ];
  let out = "";
  for (const [g, o] of roots) {
    if (o == null) continue;
    for (const k of Object.getOwnPropertyNames(o)) out += g + "." + k + "\n";
    for (const d of WELL_KNOWN) {
      const desc = Object.getOwnPropertyDescriptor(o, Symbol[d]);
      if (desc === undefined) continue;
      out += g + ".@@" + d + "\n";
      if (typeof desc.value === "string") out += g + ".@@" + d + "=" + desc.value + "\n";
    }
  }
  return out;
}
"#;

struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {}
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err("no host".into())
    }
}

/// `group.name` for every built-in member `js/vm` has with every unit;
/// `group.@@name` for a well-known symbol's, and `group.@@name=text` too
/// where its value is text.
pub fn vm_member_names() -> HashSet<Vec<u8>> {
    use exact_js_bigint::{BigIntTypedArrays, BigInts};
    let module = exact_js_syntax::parse(PROBE, exact_js_syntax::Mode::Module, &Default::default())
        .expect("the probe parses");
    let artifact = exact_js_compile::compile_artifact(&module).expect("the probe compiles");
    let verified = exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units)
        .expect("the probe verifies");
    let mut r = Realm::with_builtins(Default::default(), Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_normalizer(&exact_js_normalize::Unicode18)
        .with_intl(&exact_js_intl::EN)
        .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES);
    r.load(verified).expect("the probe loads");
    let _ = r.start_call("__init__", &[], &[], &Shape::Unit, &mut Quiet);
    match r.start_call("names", &[], &[], &Shape::String, &mut Quiet) {
        CallOutcome::Settled(Ok(v)) => v
            .as_str()
            .map(|s| s.lines().map(|l| l.as_bytes().to_vec()).collect())
            .unwrap_or_default(),
        _ => HashSet::new(),
    }
}
