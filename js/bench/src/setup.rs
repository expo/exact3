use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::Realm;
use exact_js_vm_api::*;

/// The design's 64 MiB heap unless `EXACT_JS_HEAP_MIB` names another; call
/// fuel well above what any workload spends, so fuel never stops a reading.
pub(crate) fn limits() -> Limits {
    let mib = std::env::var("EXACT_JS_HEAP_MIB").map_or(64, |s| s.parse().unwrap());
    Limits {
        heap_bytes: mib << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    }
}
pub(crate) fn package_realm(units: u32) -> Realm {
    use exact_js_bigint::{BigIntTypedArrays, BigInts};
    let has = |u: BuiltinUnit| units & u as u32 != 0;
    let inputs = SessionInputs::default();
    let mut r = match (has(BuiltinUnit::TypedArrays), has(BuiltinUnit::BigInt)) {
        (true, true) => Realm::with_builtins(limits(), inputs, &BigIntTypedArrays),
        (true, false) => Realm::with_builtins(limits(), inputs, &TypedArrays),
        (false, _) => Realm::new(limits(), inputs),
    };
    if has(BuiltinUnit::BigInt) {
        r = r.with_bigint_provider(&BigInts);
    }
    if has(BuiltinUnit::Normalize) {
        r = r.with_normalizer(&exact_js_normalize::Unicode18);
    }
    if has(BuiltinUnit::Intl) {
        r = r.with_intl(&exact_js_intl::EN);
    }
    if has(BuiltinUnit::RegExp) {
        r = r.with_regexp(if has(BuiltinUnit::RegExpProperties) {
            &exact_js_regexp::REGEXP_WITH_PROPERTIES
        } else {
            &exact_js_regexp::RegExp
        });
    }
    r
}
