#![forbid(unsafe_code)]
use exact_js_compile::{compile_and_verify, compile_artifact};
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::*;
use std::process::Command;

#[test]
fn seeded_builtins_by_use() {
    let (a, p) = compile_and_verify::<Realm>(
        "export function main(){return new Uint8Array([17])[0]}",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    assert_ne!(a.required_units & BuiltinUnit::TypedArrays as u32, 0);
    let mut r = Realm::new(Default::default(), Default::default());
    assert!(
        matches!(r.load(p.clone()),Err(Failure::Refused(e)) if e.code=="builtin.unlinked" && e.message.contains("TypedArrays"))
    );
    let mut r = Realm::with_builtins(Default::default(), Default::default(), &TypedArrays);
    r.load(p).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Number(17.)))
    );
}

#[test]
fn seeded_normalization_is_selected_replayed_and_bounded_by_input() {
    let module = parse(
        "let text;
         export function setup(s) { text = s; }
         export function run(repeat) {
             const output = text.normalize('NFD');
             if (repeat) for (let i = 0; i < 24; i++) text.normalize('NFD');
             return output;
         }",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let artifact = compile_artifact(&module).unwrap();
    assert_ne!(artifact.required_units & BuiltinUnit::Normalize as u32, 0);
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let fresh = || Realm::new(Default::default(), Default::default());
    assert!(
        matches!(fresh().load(code.clone()), Err(Failure::Refused(e)) if e.code == "builtin.unlinked" && e.message == "Normalize")
    );
    for count in [64, 512] {
        let mut realm = fresh().with_normalizer(&exact_js_normalize::Unicode18);
        realm.load(code.clone()).unwrap();
        let high = "\u{315}".repeat(count);
        let low = "\u{300}".repeat(count);
        assert_eq!(
            realm.start_call(
                "setup",
                &[Value::str(&format!("q{high}{low}"))],
                &[Shape::String],
                &Shape::Unit,
                &mut LocalHost
            ),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let expected = CallOutcome::Settled(Ok(Value::str(&format!("q{low}{high}"))));
        assert_eq!(
            realm.start_call(
                "run",
                &[Value::Bool(false)],
                &[Shape::Bool],
                &Shape::String,
                &mut LocalHost
            ),
            expected
        );
        let snapshot = realm.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snapshot);
        assert!(fresh()
            .restore_in_session(&encoded, Limits::default(), None)
            .is_err());
        let bound = 64 * (2 * count as u64 + 1) + 1024;
        for repeat in [false, true] {
            let mut restored = realm
                .restore_in_session(&encoded, Limits::default(), None)
                .unwrap();
            let before = restored.fuel_spent();
            let time = std::time::Instant::now();
            assert_eq!(
                restored.start_call(
                    "run",
                    &[Value::Bool(repeat)],
                    &[Shape::Bool],
                    &Shape::String,
                    &mut LocalHost
                ),
                expected
            );
            let fuel = restored.fuel_spent() - before;
            println!(
                "{count} marks of each class, repeat {repeat}: {fuel} fuel in {:?}",
                time.elapsed()
            );
            assert_eq!(fuel <= bound, !repeat);
        }
    }
}
#[test]
fn seeded_a_supplied_normalizer_installs_nothing_the_mask_omits() {
    let source = "export function has() { return typeof ''['normal' + 'ize'] }";
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let mut units = artifact.required_units & !(BuiltinUnit::Normalize as u32);
    for (mask, answer) in [
        (units, "undefined"),
        (units | BuiltinUnit::Normalize as u32, "function"),
    ] {
        let mut artifact = compile_artifact(&module).unwrap();
        artifact.required_units = mask;
        units = mask;
        let code = verify_with_units(&artifact.encode(), u32::MAX).unwrap();
        let mut realm = Realm::new(Default::default(), Default::default())
            .with_normalizer(&exact_js_normalize::Unicode18);
        realm.load(code).unwrap();
        let has = realm.start_call("has", &[], &[], &Shape::String, &mut LocalHost);
        assert_eq!(
            has,
            CallOutcome::Settled(Ok(Value::str(answer))),
            "{mask:#x}"
        );
        let encoded = Realm::encode_snapshot(&realm.snapshot().unwrap());
        let bare = Realm::new(Default::default(), Default::default()).restore_in_session(
            &encoded,
            Limits::default(),
            None,
        );
        assert_eq!(
            bare.is_ok(),
            units & BuiltinUnit::Normalize as u32 == 0,
            "{mask:#x}"
        );
        if let Ok(mut restored) = bare {
            let again = restored.start_call("has", &[], &[], &Shape::String, &mut LocalHost);
            assert_eq!(again, CallOutcome::Settled(Ok(Value::str("undefined"))));
        }
    }
}

fn packages(root: &str, edges: &str) -> Vec<String> {
    let out = Command::new(env!("CARGO"))
        .args([
            "tree", "--locked", "--target", "all", "--prefix", "none", "--format", "{p}", "-e",
            edges, "-p", root,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}
#[test]
fn seeded_no_parser_in_release() {
    for root in ["exact-js-vm", "exact-js-builtins-core", "exact-js-bridge"] {
        for dep in packages(root, "normal,build") {
            assert!(
                !dep.starts_with("oxc_")
                    && !matches!(
                        dep.as_str(),
                        "exact-js-compile"
                            | "exact-js-platform"
                            | "exact-js-authoring"
                            | "exact-js-syntax"
                            | "exact-js-intl"
                            | "exact-js-typed-arrays"
                            | "exact-js-normalize"
                            | "exact-js-structured-clone"
                    ),
                "{root}: {dep}"
            )
        }
    }
}
#[test]
fn seeded_no_c() {
    for root in [
        "exact-js-vm",
        "exact-js-builtins-core",
        "exact-js-typed-arrays",
        "exact-js-bridge",
    ] {
        for dep in packages(root, "normal,build") {
            assert!(
                !matches!(dep.as_str(), "cc" | "bindgen" | "cmake") && !dep.ends_with("-sys"),
                "{root}: {dep}"
            )
        }
    }
}
