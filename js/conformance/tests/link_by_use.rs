#![forbid(unsafe_code)]
use exact_js_compile::compile_and_verify;
use exact_js_conformance::LocalHost;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::Realm;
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
    for root in ["exact-js-vm", "exact-js-builtins-core"] {
        for dep in packages(root, "normal,build") {
            assert!(
                !dep.starts_with("oxc_")
                    && !matches!(
                        dep.as_str(),
                        "exact-js-compile" | "exact-js-syntax" | "exact-js-typed-arrays"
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
