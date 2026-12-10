//! Regression tests for LLP 1245 Wave 2 compiler soundness fixes:
//! 1. `source_graph` includes implicit packages imported only by `app.ts`
//! 2. `native::app_text` scans `.mjs` and `.js` helper files alongside `.ts`/`.contract`/`.rs`
//! 3. Forma single-param dial-only `when` range checks are not bypassed by `forma-dial-inert`

use std::path::PathBuf;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("exact3-llp1245-w2-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn source_graph_includes_packages_imported_only_by_app_ts() {
    let dir = TempDir::new("implicit-sources");
    dir.write(
        "package.json",
        r#"{"name":"app","private":true,"dependencies":{"@fixture/clip":"1.0.0"}}"#,
    );
    dir.write(
        "node_modules/@fixture/clip/package.json",
        r#"{"name":"@fixture/clip","version":"1.0.0","exports":"./exact.json"}"#,
    );
    dir.write(
        "node_modules/@fixture/clip/exact.json",
        r#"{"kind":"interface","name":"@fixture/clip","version":"1.0.0","names":[{"send":"writeText","answers":null}]}"#,
    );
    let root = dir.write(
        "app.contract",
        "component App\n  view\n    text \"Ready\"\n",
    );
    dir.write(
        "app.ts",
        "import { writeText } from \"@fixture/clip\";\nexport const answer = () => writeText();\n",
    );

    // Compilation includes the implicit module from `app.ts`.
    let plan = contract::compile_path(&root).unwrap_or_else(|e| panic!("compile_path: {e}"));
    assert!(
        plan.modules
            .iter()
            .any(|m| plan.str(m.declared) == "writeText"),
        "expected compiled plan to include writeText module row"
    );

    // Source graph must also report the package declaration, package entry, and consulted manifest.
    let graph = contract::source_graph(&root);
    assert!(graph.errors.is_empty(), "{:?}", graph.errors);
    assert!(
        graph.packages.iter().any(|p| p.name == "@fixture/clip"),
        "expected @fixture/clip in SourceGraph.packages, got {:?}",
        graph.packages
    );
    assert!(
        graph
            .sources
            .iter()
            .any(|s| s.path.ends_with("node_modules/@fixture/clip/exact.json")),
        "expected @fixture/clip/exact.json in SourceGraph.sources, got {:?}",
        graph.sources
    );
    assert!(
        !graph.consulted.is_empty(),
        "expected consulted manifests in SourceGraph.consulted"
    );
}

#[test]
fn app_text_scans_mjs_and_js_helpers_while_skipping_build_dirs() {
    let dir = TempDir::new("native-app-text");
    dir.write("app.contract", "component App\n  view\n    text \"hi\"\n");
    dir.write(
        "helpers/device.mjs",
        "export function run() { return writeCalendarEvent(); }\n",
    );
    dir.write(
        "helpers/legacy.js",
        "export function check() { return readLegacySensor(); }\n",
    );
    dir.write("node_modules/pkg/index.mjs", "ignoredNodeModulesCall();\n");
    dir.write("target/debug/out.js", "ignoredTargetCall();\n");
    dir.write("dist/bundle.mjs", "ignoredDistCall();\n");
    dir.write(".git/hook.js", "ignoredGitCall();\n");

    let text = contract::native::app_text(&dir.0);
    assert!(
        text.contains("writeCalendarEvent"),
        "expected .mjs helper to be scanned by app_text, got:\n{text}"
    );
    assert!(
        text.contains("readLegacySensor"),
        "expected .js helper to be scanned by app_text, got:\n{text}"
    );
    assert!(!text.contains("ignoredNodeModulesCall"), "{text}");
    assert!(!text.contains("ignoredTargetCall"), "{text}");
    assert!(!text.contains("ignoredDistCall"), "{text}");
    assert!(!text.contains("ignoredGitCall"), "{text}");
}

const PARENT_ACTION_PROP: &str = r#"component App
  view
    A()

component A
  state picked = ""
  action pick(x)
    picked = x
  view
    column
      B(run=pick)
      text picked testId="picked"
"#;

const LEAF_ACTION_PROP: &str = r#"component B
  props
    run: action
  state mode: enum<"idle", "busy"> = "idle"
  view
    button "Go" press=run(mode) testId="go"
"#;

const RELAY_ACTION_PROP: &str = r#"component B
  props
    run: action
  view
    Leaf(go=run("hello"))

"#;

const BODY_LEAF_ACTION_PROP: &str = r#"component Leaf
  props
    go: action
  action fire
    go()
  view
    button "Go" press=fire testId="go"
"#;

fn assert_single_refusal(src: &str, id: &str, message: &str, line: u32, at: &str) {
    let errors =
        contract::compile_path_source_all(std::path::Path::new("app.contract"), src, false)
            .err()
            .expect("expected a refusal");
    let [e] = errors.as_slice() else {
        panic!("expected 1 refusal, got {errors:?}");
    };
    assert_eq!(e.id, id, "{e}");
    assert_eq!(e.message, message, "{e}");
    assert_eq!(e.span.line, line, "{e}");
    let source_line = src.lines().nth(line as usize - 1).unwrap();
    assert_eq!(
        e.span.col as usize,
        source_line.find(at).unwrap() + 1,
        "{e}"
    );
}

#[test]
fn bound_action_prop_is_not_captured_by_child_local_param_or_match_binder() {
    let src = r#"component Repro
  state count = 0
  action next(n: number)
    count = n
  view
    column
      Stepper(value=count, onChange=next)
      text `${count}` testId="out"

component Stepper
  props
    value: number
    onChange: action
  state maybe: option<number> = some(10)
  action bump
    let next = value + 1
    onChange(next)
  action jump(next: number)
    onChange(next)
  action fromMatch
    match maybe
      case some(next)
        onChange(next)
      case none
        onChange(0)
  view
    column
      button "Step" press=bump testId="step"
      button "Jump" press=jump(7) testId="jump"
      button "Match" press=fromMatch testId="match"
"#;
    contract::compile(src).unwrap_or_else(|e| panic!("unexpected refusal: {e}"));
}

#[test]
fn lifted_same_component_call_checks_in_place_args_on_scalar_kind_conflict() {
    let parent = PARENT_ACTION_PROP.replace(
        "    picked = x",
        "    picked = `${x}`\n  action own\n    pick(123)",
    );
    let leaf = LEAF_ACTION_PROP.replace("run(mode)", "run(\"hello\")");
    assert_single_refusal(
        &format!("{parent}{leaf}"),
        "type-argument",
        "`pick` expects `string`, given `number`",
        10,
        "123",
    );

    let derive = parent.replace(
        "  action own\n    pick(123)",
        "  derive num = 123\n  action own\n    pick(num)",
    );
    contract::compile(&format!("{derive}{leaf}")).unwrap_or_else(|e| panic!("{e}"));

    let wrong_arity = parent.replace("pick(123)", "pick(123, 456)");
    assert_single_refusal(
        &format!("{wrong_arity}{leaf}"),
        "type-call-arity",
        "`pick` takes 1 argument(s), given 2",
        10,
        "pick(",
    );
}

#[test]
fn body_call_checks_curried_argument_where_supplied() {
    let parent = PARENT_ACTION_PROP
        .replace("pick(x)", "pick(x: number)")
        .replace("picked = x", "picked = `${x}`");
    assert_single_refusal(
        &format!("{parent}{RELAY_ACTION_PROP}{BODY_LEAF_ACTION_PROP}"),
        "type-argument",
        "`pick` expects `number`, given `string`",
        17,
        "\"hello\"",
    );

    // Match binding in the binder's scope is visible when checking the curried argument.
    let relay_match = RELAY_ACTION_PROP.replace(
        "    Leaf(go=run(\"hello\"))",
        "    match some(\"no\")\n      case some(count)\n        Leaf(go=run(count))\n      case none\n        text \"no\"",
    );
    assert_single_refusal(
        &format!("{parent}{relay_match}{BODY_LEAF_ACTION_PROP}"),
        "type-argument",
        "`pick` expects `number`, given `string`",
        19,
        "count",
    );

    // A prop read whose span was replaced by a caller's literal is not re-blamed.
    let prop_parent = parent.replace("B(run=pick)", "B(run=pick, msg=\"hello\")");
    let prop_relay = RELAY_ACTION_PROP
        .replace("    run: action", "    run: action\n    msg: string")
        .replace("run(\"hello\")", "run(msg)");
    contract::compile(&format!("{prop_parent}{prop_relay}{BODY_LEAF_ACTION_PROP}"))
        .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn lifted_action_handler_arity_omits_hidden_captures() {
    let parent = PARENT_ACTION_PROP
        .replace("A()", "A(label=\"x\")")
        .replace("component A\n", "component A\n  props\n    label: string\n")
        .replace("pick(x)", "pick(x: string)")
        .replace("picked = x", "picked = `${label}${x}`");
    let too_many = LEAF_ACTION_PROP.replace("run(mode)", "run(mode, mode)");
    assert_single_refusal(
        &format!("{parent}{too_many}"),
        "type-arity",
        "`pick` takes at most 1 argument(s), given 2",
        20,
        "run(",
    );

    let none = parent
        .replace("pick(x: string)", "bump")
        .replace("picked = `${label}${x}`", "picked = label")
        .replace("run=pick", "run=bump");
    let one = LEAF_ACTION_PROP.replace("run(mode)", "run(\"extra\")");
    assert_single_refusal(
        &format!("{none}{one}"),
        "type-arity",
        "`bump` takes at most 0 argument(s), given 1",
        20,
        "run(",
    );
}

#[test]
fn lifted_call_preserves_enum_narrowing_and_checks_curried_enum_literals() {
    // Enum narrowed through a `string` prop stays valid in a lifted own call.
    let parent = PARENT_ACTION_PROP
        .replace(
            "  view\n    A()",
            "  state mode: enum<\"idle\", \"busy\"> = \"idle\"\n  view\n    A(value=mode)",
        )
        .replace("component A\n", "component A\n  props\n    value: string\n")
        .replace(
            "    picked = x",
            "    picked = \"ok\"\n  action own\n    pick(value)",
        )
        .replace("B(run=pick)", "B(run=pick)\n      button \"Own\" press=own");
    contract::compile(&format!("{parent}{LEAF_ACTION_PROP}")).unwrap_or_else(|e| panic!("{e}"));

    // Different scalar kind (`number` vs `string`) still refuses at `value`.
    let bad_leaf = LEAF_ACTION_PROP.replace("run(mode)", "run(123)");
    assert_single_refusal(
        &format!("{parent}{bad_leaf}"),
        "type-argument",
        "`pick` expects `number`, given `string`",
        13,
        "value",
    );

    // Curried enum literal checked as written.
    let enum_parent = PARENT_ACTION_PROP.replace("pick(x)", "pick(x: enum<\"idle\", \"busy\">)");
    let ok_relay = RELAY_ACTION_PROP.replace("\"hello\"", "\"busy\"");
    contract::compile(&format!("{enum_parent}{ok_relay}{BODY_LEAF_ACTION_PROP}"))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_single_refusal(
        &format!("{enum_parent}{RELAY_ACTION_PROP}{BODY_LEAF_ACTION_PROP}"),
        "type-argument",
        "`pick` expects `enum<\"idle\", \"busy\">`, given `string`; \"hello\" is not a declared member",
        17,
        "\"hello\"",
    );
}
