//! macOS app-source selection through the same compiler used for a native build.
use exact_macos::{admit_plan, build::compile_app_plan};
use std::{fs, path::Path};

#[test]
fn seeded_ibex_admission_requires_compilable_code_and_an_unambiguous_carrier() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/data");
    let (plan, _) = compile_app_plan(&fixture).unwrap();
    if !has_ts_tools() {
        let refusal = admit_plan(&plan, &fixture, false).unwrap_err();
        assert!(refusal[0].message.contains("EXACT_TS_TOOLS_DIR"));
        return;
    }
    admit_plan(&plan, &fixture, false).expect("accept app.ts data fixture");
    let dir = tempfile::tempdir().unwrap();
    let check = || admit_plan(&plan, dir.path(), false);
    assert!(check().is_err(), "do not launch with unanswered calls");
    let src = dir.path().join("app.ts");
    fs::write(&src, "export function countLetters(").unwrap();
    assert!(check().is_err());
    fs::write(&src, "export function wrongName() { return 1; }").unwrap();
    assert!(check().unwrap_err()[0].message.contains("countLetters"));
    fs::copy(fixture.join("app.ts"), &src).unwrap();
    check().unwrap();
    assert!(admit_plan(&plan, dir.path(), true).is_err());
    fs::write(
        dir.path().join("app.json"),
        r#"{"host":{"macos":{"store":true}}}"#,
    )
    .unwrap();
    assert!(check().is_err());
}

#[test]
fn seeded_mac_uses_one_carrier_only_for_app_sources() {
    use exact_macos::{
        build::{emit_links, preview_recipe_args},
        MacosAppConfig,
    };
    let config = MacosAppConfig::defaults_for("sample");
    for (fixture, expected) in [("hello", false), ("web-fixture/data", true)] {
        let app = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps")
            .join(fixture);
        let plan = compile_app_plan(&app).unwrap().0;
        if !expected {
            assert!(
                exact_macos::calls::compile(&plan, &app, &config, false, false)
                    .unwrap()
                    .is_none()
            );
            assert!(exact_macos::calls::watch_inputs(&app).is_empty());
        }
        for release in [true, false] {
            let (selected, args) = preview_recipe_args(&plan, &config, release).unwrap();
            let (header, swift) = emit_links(&selected);
            assert_eq!(args.iter().any(|a| a.contains("ibex-carrier")), expected);
            assert_eq!(header.contains("exact_mac_calls_pump"), expected);
            assert_eq!(swift.contains("MacCalls.start("), expected);
            assert_eq!(swift.contains("app.ibc"), expected);
            if expected {
                assert!(!selected.no_std);
            }
        }
    }
}

fn has_ts_tools() -> bool {
    match exact_js_ts_build::Tools::resolve() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("native TypeScript integration needs the pinned tools: {e}");
            false
        }
    }
}

fn evaluate(plan: &exact_plan::Plan, bytes: Vec<u8>) -> f64 {
    use exact_plan::Value;
    let mut carrier =
        exact_js_ibex::IbexAppCarrier::from_bytes(&plan.encode(), bytes, Default::default())
            .unwrap();
    let args = Value::list(vec!["hello".into()]).to_bytes();
    let reply = carrier.invoke_bytes("countLetters", &args).unwrap().0;
    Value::from_bytes(&reply).unwrap().as_number().unwrap()
}

#[test]
fn seeded_mac_checks_imports_and_runs_a_shared_package_in_ibex() {
    if !has_ts_tools() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("apps/letters");
    let package = root.path().join("node_modules/@shared/math");
    fs::create_dir_all(app.join("src")).unwrap();
    let local = app.join("node_modules/@shared/offset");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("index.ts"), "export const offset = 1;").unwrap();
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"@shared/math","exports":"./index.ts"}"#,
    )
    .unwrap();
    let dependency = package.join("index.ts");
    fs::write(
        &dependency,
        "export const plus = (a: number, b: number) => a + b;",
    )
    .unwrap();
    fs::write(
        app.join("app.ts"),
        "export { countLetters } from './src/count';",
    )
    .unwrap();
    fs::write(app.join("unused.ts"), "deliberate syntax error").unwrap();
    let helper = app.join("src/count.ts");
    fs::write(
        &helper,
        r#"
import type { TypeScriptSources } from "../app.contract";
import { plus } from "@shared/math";
import { offset } from "@shared/offset";
declare const process: { env: { NODE_ENV: string } };
export const countLetters: TypeScriptSources["countLetters"] =
  text => plus(text.length, process.env.NODE_ENV === "production" ? 2 : offset);
"#,
    )
    .unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/data");
    let (plan, _) = compile_app_plan(&dir).unwrap();
    let config = exact_macos::MacosAppConfig::defaults_for("letters");
    let build = |release| exact_macos::calls::compile(&plan, &app, &config, false, release);
    assert_eq!(evaluate(&plan, build(false).unwrap().unwrap()), 6.);
    assert_eq!(evaluate(&plan, build(true).unwrap().unwrap()), 7.);
    fs::write(
        &dependency,
        "export const plus = (a: number, b: number) => a + b + 10;",
    )
    .unwrap();
    assert_eq!(evaluate(&plan, build(true).unwrap().unwrap()), 17.);
    let override_dir = app.join("node_modules/@shared/math");
    fs::create_dir_all(&override_dir).unwrap();
    fs::write(
        override_dir.join("index.ts"),
        "export const plus = (a: number, b: number) => a + b + 20;",
    )
    .unwrap();
    assert_eq!(evaluate(&plan, build(false).unwrap().unwrap()), 26.);
    fs::remove_dir_all(&override_dir).unwrap();
    fs::write(
        &dependency,
        "export const plus = (a: number, b: number): number => 'bad';",
    )
    .unwrap();
    let refusal = build(true).unwrap_err();
    let actual_file = dependency.canonicalize().unwrap();
    assert!(
        refusal.contains(&format!("{}(1,", actual_file.display())),
        "{refusal}"
    );
    fs::write(
        &helper,
        "export const countLetters = (text: string) => text;",
    )
    .unwrap();
    for release in [false, true] {
        let err = build(release).unwrap_err();
        assert!(
            err.contains("contract-ts-typecheck") && err.contains("app.ts"),
            "{err}"
        );
    }
    fs::write(
        &helper,
        "export function countLetters(x: string) { const n: number = x; return n; }",
    )
    .unwrap();
    let err = admit_plan(&plan, &app, false).unwrap_err();
    assert!(err[0].message.contains("src/count.ts(1,"), "{err:?}");
}

#[test]
fn seeded_mixed_store_and_typescript_must_partition_the_plan() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path();
    let plan = contract::compile(
        r#"component App:
  resource read = loadNote() as shape string
  resource count = countLetters("word") as shape number
  view:
    column:
      text read
      text `${count}`
"#,
    )
    .unwrap();
    let mut config = exact_macos::MacosAppConfig::defaults_for("letters");
    config.store = true;
    let build = |config: &exact_macos::MacosAppConfig| {
        exact_macos::calls::compile(&plan, app, config, false, true)
    };
    fs::write(app.join("store.rs"), "").unwrap();
    assert_eq!(build(&config).unwrap(), None);
    config.store_sources = vec!["loadNote".to_owned()];
    assert!(build(&config).unwrap_err().contains("countLetters"));
    let ts = app.join("app.ts");
    fs::write(
        &ts,
        "export function countLetters(text: string) { return text.length; }",
    )
    .unwrap();
    for invalid in [vec![], vec!["wrong"], vec!["loadNote", "countLetters"]] {
        let mut bad = config.clone();
        bad.store_sources = invalid.into_iter().map(String::from).collect();
        assert!(build(&bad).unwrap_err().contains("storeSources"));
    }
    if !has_ts_tools() {
        return;
    }
    assert_eq!(evaluate(&plan, build(&config).unwrap().unwrap()), 5.);
    fs::write(
        &ts,
        r#"import type { TypeScriptSources } from "./app.contract";
export function countLetters(text: string) { return text.length; }
type MustBeNative = TypeScriptSources["loadNote"];"#,
    )
    .unwrap();
    let err = build(&config).unwrap_err();
    assert!(
        err.contains("contract-ts-typecheck") && err.contains("loadNote"),
        "{err}"
    );
    fs::write(ts, "export function countLetters(text: string) { return text.length; } export function loadNote(){return 'mine';}").unwrap();
    let err = build(&config).unwrap_err();
    assert!(
        err.contains("contract-ts-exports") && err.contains("loadNote"),
        "{err}"
    );
}
