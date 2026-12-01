#![forbid(unsafe_code)]
//! Every route by which a program can reach a platform global links its unit,
//! and no other route does (LLP 1189 E7). Each program runs: a linked unit
//! answers its global, and an absent one is never needed.
#[allow(dead_code)]
#[path = "sdk/runner.rs"]
mod runner;

use exact_js_syntax::{analyze, Mode, Options};
use exact_js_vm::Realm;
use exact_js_vm_api::{platform, BuiltinUnit};

const GLOBALS: [(&str, BuiltinUnit, &str); 7] = [
    ("console", BuiltinUnit::Console, "object"),
    ("fetch", BuiltinUnit::Fetch, "function"),
    ("Headers", BuiltinUnit::Fetch, "function"),
    ("URL", BuiltinUnit::Url, "function"),
    ("TextEncoder", BuiltinUnit::TextEncoding, "function"),
    ("setTimeout", BuiltinUnit::Timers, "function"),
    ("WebSocket", BuiltinUnit::WebSocket, "function"),
];

/// (route, program, reaches): `G` is the global's name.
const ROUTES: [(&str, &str, bool); 12] = [
    ("bare name", "const value = G; return typeof value;", true),
    (
        "member of globalThis",
        "const value = globalThis.G; return typeof value;",
        true,
    ),
    (
        "optional member",
        "const value = globalThis?.G; return typeof value;",
        true,
    ),
    (
        "literal computed key",
        "const value = globalThis[\"G\"]; return typeof value;",
        true,
    ),
    (
        "constant key",
        "const k = \"G\"; const value = globalThis[k]; return typeof value;",
        true,
    ),
    (
        "constant through bindings",
        "const a = \"G\"; const k = a; const value = globalThis[k]; return typeof value;",
        true,
    ),
    (
        "destructuring",
        "const {G: v} = globalThis; return typeof v;",
        true,
    ),
    (
        "computed destructuring",
        "const k = \"G\"; const {[k]: v} = globalThis; return typeof v;",
        true,
    ),
    (
        "dynamic key",
        "const k = [\"G\"][0]; return typeof globalThis[k];",
        true,
    ),
    (
        "string only",
        "return \"G\".length > 0 ? \"string\" : \"\";",
        false,
    ),
    (
        "unrelated property",
        "const o = {G: 1}; return o.G === 1 ? \"string\" : \"\";",
        false,
    ),
    (
        "unrelated computed key",
        "const k = \"G\"; const o = {[k]: 1}; return o[k] === 1 ? \"string\" : \"\";",
        false,
    ),
];

#[test]
fn every_route_to_a_platform_global_links_its_unit_and_no_other_does() {
    let mut checked = 0;
    for (name, unit, kind) in GLOBALS {
        // The unit and the units it imports, among those this run grants: a
        // module imported from outside them is linked and names no unit.
        let selected = exact_js_platform::selected(unit as u32)
            .fold(0, |mask, unit| mask | unit.bit as u32)
            & platform::UNITS;
        for (route, program, reaches) in ROUTES {
            let operation = program.replace('G', name);
            let fixture = runner::Fixture {
                name: format!("{name} by {route}"),
                sha256: String::new(),
                operation,
                answer: format!("{:?}", if reaches { kind } else { "string" }),
                trace: String::new(),
                measure_only: false,
                seeded_unit: None,
            };
            let row = runner::run(&fixture, "export const available = true;");
            assert_eq!(row.stage, "equal", "{name} by {route}: {}", row.stop);
            let linked = row.units & platform::UNITS;
            if route == "dynamic key" {
                // An unknown key reaches every unit the host grants, and
                // the language units with them.
                assert_eq!(linked & selected, selected, "{name} by {route}");
                assert_ne!(row.units & BuiltinUnit::StructuredClone as u32, 0);
                checked += 1;
                continue;
            }
            let want = if reaches { selected } else { 0 };
            assert_eq!(linked, want, "{name} by {route}: linked units");
            checked += 1;
        }
    }
    assert_eq!(checked, GLOBALS.len() * ROUTES.len());
}

#[test]
fn a_dynamic_key_reaches_only_the_platform_units_the_manifest_grants() {
    let source = "export function f(k) { return globalThis[k]; }";
    for granted in [0, BuiltinUnit::Url as u32, platform::UNITS] {
        for computed in [
            None,
            Some(BuiltinUnit::Fetch as u32 | BuiltinUnit::Core as u32),
        ] {
            let options = Options {
                platform_units: granted,
                computed_global_units: computed,
                ..Default::default()
            };
            let units = analyze(source, Mode::Module, &options)
                .unwrap()
                .required_units;
            assert_eq!(
                units & platform::UNITS & !granted,
                0,
                "granted {granted:#x}, computed {computed:?}"
            );
        }
    }
}

#[test]
fn compiling_a_module_without_the_unit_it_reaches_is_refused_by_name() {
    let options = Options {
        platform_units: platform::UNITS,
        ..Default::default()
    };
    for source in [
        "export function f() { return fetch(\"https://fixture.invalid/\"); }",
        "const k = \"fetch\"; const {[k]: read} = globalThis; export function f() { return read; }",
    ] {
        let refusal = exact_js_compile::compile_and_verify::<Realm>(source, Mode::Module, &options)
            .err()
            .unwrap_or_else(|| panic!("{source}: compiled without its unit"));
        assert_eq!(refusal[0].code, "s2.platform-unit", "{source}");
        assert!(
            refusal[0].message.contains("exact:fetch"),
            "{}",
            refusal[0].message
        );
    }
    let unrelated = "const o = {fetch: 1}; export function f() { return o.fetch; }";
    assert!(
        exact_js_compile::compile_and_verify::<Realm>(unrelated, Mode::Module, &options).is_ok()
    );
}
