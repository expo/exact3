//! W1 verification tests for LLP 1230.001 (`S0c`, `S1`, `S2`):
//! - S0c: Full-import-graph `can_compile_direct_pic` catches failing imported `assert`,
//!        passes valid imported `assert` with `0 B` plan diff, and preserves `apps/hello <= 249 B`;
//! - S1a: Honest bridge style `when` dispatch (`env.scheme == "dark"` -> `"light-dark(...)"`,
//!        `env.reducedMotion` -> `@media`, unsupported/non-literal -> `H031`);
//! - S1b: Typed `PreviewDecl` verifies via `verify_previews_path_json` with `0 B` shipped;
//! - S1c: Slate `?` holes emit structured `hole` metadata at exact authored Slate spans;
//! - S2:  `contract vocab` card `<= 12,288 B`, canonical Slate v1 snippets, seeded legacy refusal.

use contract::edits::check_path;
use contract_slate::hir_api::ModuleId;
use exact_kernel::{Kernel, PropValue};
use exact_plan::Value;
use exact_runner::{DataError, DataSource, Runner};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
struct NoData;

impl DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "exact3-llp1230-001-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn s0b_direct_pic_multi_arm_match_executes_all_arms_live_on_runner() {
    let src = "\
component MatchDemo:
  state code: string = \"1\"
  state tag: string = \"a\"
  derive exprLabel = match code:
    \"1\": \"one\"
    \"2\": \"two\"
    _: \"other\"

  def setCode(c: string):
    code = c

  def applyTag(k: string):
    match k:
      \"a\":
        tag = \"alpha\"
      \"b\":
        tag = \"beta\"
      _:
        tag = \"omega\"

  view:
    column:
      text exprLabel
      match code:
        \"1\":
          text(\"view-one\", testId=\"arm\")
        \"2\":
          text(\"view-two\", testId=\"arm\")
        _:
          text(\"view-other\", testId=\"arm\")
";
    let plan = contract_slate::compile_source(src).expect("direct-PIC multi-arm match compiles");
    let mut r = Runner::boot(
        plan,
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("runner boots direct-PIC match plan");

    let arm_text = |runner: &Runner<NoData>| -> String {
        let k = runner.kernel();
        let key = k.find_by_test_id("arm")[0];
        k.node_by_key(key)
            .unwrap()
            .props
            .iter()
            .find_map(|(id, v)| match v {
                PropValue::Str(s) if id.name() == "text" => Some(s.to_string()),
                _ => None,
            })
            .expect("expected text prop on arm")
    };

    // Arm 1:
    assert_eq!(r.derive("exprLabel"), Some(&Value::str("one")));
    assert_eq!(arm_text(&r), "view-one");

    // Arm 2:
    r.act("setCode", vec![Value::str("2")]).unwrap();
    assert_eq!(r.derive("exprLabel"), Some(&Value::str("two")));
    assert_eq!(arm_text(&r), "view-two");

    // Arm 3 wildcard:
    r.act("setCode", vec![Value::str("99")]).unwrap();
    assert_eq!(r.derive("exprLabel"), Some(&Value::str("other")));
    assert_eq!(arm_text(&r), "view-other");

    // Stmt::Match arms 1, 2, AND 3:
    r.act("applyTag", vec![Value::str("a")]).unwrap();
    assert_eq!(r.slot("tag"), Some(&Value::str("alpha")));
    r.act("applyTag", vec![Value::str("b")]).unwrap();
    assert_eq!(r.slot("tag"), Some(&Value::str("beta")));
    r.act("applyTag", vec![Value::str("zzz")]).unwrap();
    assert_eq!(r.slot("tag"), Some(&Value::str("omega")));
}

#[test]
fn s0c_imported_assert_stops_build_and_passing_assert_adds_zero_bytes() {
    // 1. Failing `assert` inside an IMPORTED module MUST stop compilation (proving
    //    `should_compile_direct_pic` inspects the full reachable import graph!).
    let dir_fail = TempDir::new("imp-assert-fail");
    let entry_fail = dir_fail.path().join("app.contract");
    let helper_fail = dir_fail.path().join("helpers.contract");
    fs::write(
        &entry_fail,
        "\
use Badge from \"./helpers.contract\"

component App:
  view:
    Badge(label=\"hi\")
",
    )
    .unwrap();
    fs::write(
        &helper_fail,
        "\
assert 1 == 2

export component Badge(label: string):
  view:
    text label
",
    )
    .unwrap();
    assert!(
        contract::compile_path(&entry_fail).is_err(),
        "failing assert in imported ./helpers.contract MUST stop compilation"
    );

    // 2. Passing imported `assert` compiles cleanly and leaves shipped Plan byte-identical!
    let dir_ok = TempDir::new("imp-assert-ok");
    let entry_ok = dir_ok.path().join("app.contract");
    let helper_ok = dir_ok.path().join("helpers.contract");
    fs::write(
        &entry_ok,
        "\
use Badge from \"./helpers.contract\"

component App:
  view:
    Badge(label=\"hi\")
",
    )
    .unwrap();
    let base_helper = "\
fn bump(x: int) -> int = x + 1

export component Badge(label: string):
  view:
    text label
";
    fs::write(&helper_ok, base_helper).unwrap();
    let base_plan = contract::compile_path(&entry_ok)
        .expect("base compiles")
        .encode();

    fs::write(&helper_ok, format!("assert bump(1) == 2\n\n{base_helper}")).unwrap();
    let assert_plan = contract::compile_path(&entry_ok)
        .expect("passing imported assert compiles")
        .encode();
    assert_eq!(
        base_plan, assert_plan,
        "passing imported assert must emit 0 B into shipped Plan"
    );

    // 3. `apps/hello/app.contract` stays on direct-PIC within the `<= 249 B` Plan ratchet!
    let hello_plan = contract::compile_path(&repo_root().join("apps/hello/app.contract"))
        .expect("apps/hello compiles")
        .encode();
    assert!(
        hello_plan.len() <= 249,
        "apps/hello Plan regressed past 249 B: {} B",
        hello_plan.len()
    );
}

#[test]
fn s1a_honest_style_when_dispatch_and_h031_refusals() {
    let dir = TempDir::new("style-when");

    // 1. `when env.scheme == "dark":` paired with literal base folds to `"light-dark(...)"`
    //    and compiles cleanly through `contract_types` + `contract_lower`!
    let scheme_ok = dir.path().join("scheme_ok.contract");
    fs::write(
        &scheme_ok,
        "\
style Card:
  color = #111111
  background-color = #FFFFFF
  when env.scheme == \"dark\":
    color = #EEEEEE
    background-color = #1A1A1A

component App:
  view:
    column(style=[Card]):
      text \"Scheme card\"
",
    )
    .unwrap();
    let plan = contract::compile_path(&scheme_ok)
        .expect("scheme dark style when must fold to light-dark(...) and compile cleanly");
    let bytes = plan.encode();
    assert!(
        String::from_utf8_lossy(&bytes).contains("light-dark(#111111, #EEEEEE)")
            || plan
                .strings
                .iter()
                .any(|s| s.contains("light-dark(#111111, #EEEEEE)")),
        "compiled Plan must carry folded light-dark(#111111, #EEEEEE)"
    );

    // 2. `when env.reducedMotion:` lowers via reduced-motion media block cleanly!
    let motion_ok = dir.path().join("motion_ok.contract");
    fs::write(
        &motion_ok,
        "\
style Pulse:
  background-color = #EDE9E3
  when env.reducedMotion:
    transition = \"none\"

component App:
  view:
    view(style=[Pulse], width=40, height=20)
",
    )
    .unwrap();
    contract::compile_path(&motion_ok).expect("reducedMotion style when compiles cleanly");

    // 3. Unsupported predicate `when env.compact:` MUST fail closed with `H031`!
    let bad_pred = dir.path().join("bad_pred.contract");
    fs::write(
        &bad_pred,
        "\
style Card:
  color = #111111
  when env.compact:
    color = #222222

component App:
  view:
    text(\"hi\", style=[Card])
",
    )
    .unwrap();
    let rep_pred = check_path(&bad_pred);
    assert!(!rep_pred.ok);
    assert!(
        rep_pred.diagnostics.iter().any(|d| d.error.id == "H031"),
        "unsupported style when predicate must emit H031: {:?}",
        rep_pred.diagnostics
    );

    // 4. Unpaired or non-literal `when env.scheme == "dark":` MUST fail closed with `H031`!
    let bad_unpaired = dir.path().join("bad_unpaired.contract");
    fs::write(
        &bad_unpaired,
        "\
style Card:
  background-color = #FFFFFF
  when env.scheme == \"dark\":
    color = #EEEEEE

component App:
  view:
    text(\"hi\", style=[Card])
",
    )
    .unwrap();
    let rep_unpaired = check_path(&bad_unpaired);
    assert!(!rep_unpaired.ok);
    assert!(
        rep_unpaired
            .diagnostics
            .iter()
            .any(|d| d.error.id == "H031"),
        "unpaired scheme property must emit H031: {:?}",
        rep_unpaired.diagnostics
    );
}

#[test]
fn s1b_typed_slate_previews_verify_and_emit_zero_bytes() {
    // 1. `apps/shop` Slate previews verify cleanly through `verify_previews_path_json`.
    let shop_app = repo_root().join("apps/shop/app.contract");
    let shop_val = contract::verify_previews_path_json(&shop_app, None, None)
        .expect("apps/shop previews verify");
    assert_eq!(
        shop_val["ok"], true,
        "apps/shop previews failed: {shop_val}"
    );
    assert!(
        shop_val["previews"].as_array().unwrap().len() >= 3,
        "expected >= 3 verified previews in apps/shop: {shop_val}"
    );

    // 2. Standalone Slate `preview` with `provide:` verifies cleanly and emits 0 B into Plan!
    let dir = TempDir::new("slate-preview");
    let base_src = "\
component App:
  provide:
    title = \"Live\"
  view:
    Banner()

component Banner:
  inject:
    title: string
  view:
    text title
";
    let preview_addon = "\npreview \"Banner · Provided\"(width=240, height=80):\n  provide:\n    title = \"Preview\"\n  Banner()\n";
    let base_path = dir.path().join("base.contract");
    let with_prev_path = dir.path().join("with_prev.contract");
    fs::write(&base_path, base_src).unwrap();
    fs::write(&with_prev_path, format!("{base_src}{preview_addon}")).unwrap();

    let base_bytes = contract::compile_path(&base_path).unwrap().encode();
    let prev_bytes = contract::compile_path(&with_prev_path).unwrap().encode();
    assert_eq!(
        base_bytes, prev_bytes,
        "Slate preview must emit 0 B into shipped Plan"
    );

    let verified = contract::verify_previews_path_json(&with_prev_path, None, None)
        .expect("standalone Slate preview verifies");
    assert_eq!(verified["ok"], true, "{verified}");
    assert_eq!(verified["previews"][0]["name"], "Banner · Provided");
}

#[test]
fn s1c_slate_holes_emit_structured_hole_info_at_exact_authored_spans() {
    let dir = TempDir::new("slate-holes");
    let app_path = dir.path().join("holes.contract");
    let src = "\
component HoleDemo:
  state label: string = \"hello\"
  def ping():
    label = \"clicked\"
  view:
    column:
      ?
      text(?)
      button(\"Go\", press=?)
";
    fs::write(&app_path, src).unwrap();

    let report = check_path(&app_path);
    assert!(!report.ok, "Slate file with `?` holes must fail check");
    let hole_diags: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.error.id == "type-hole")
        .collect();
    assert_eq!(
        hole_diags.len(),
        3,
        "expected 3 typed holes (view, text, press), got: {:?}",
        report.diagnostics
    );

    // Line 7: `      ?` -> col 7..8 (1-based)
    let view_hole = hole_diags
        .iter()
        .find(|d| d.hole.as_ref().is_some_and(|h| h.context == "view node"))
        .expect("view node hole present");
    assert_eq!(view_hole.error.span.line, 7);
    assert_eq!(view_hole.error.span.col, 7);
    assert_eq!(view_hole.error.span.end_col, 8);
    assert_eq!(view_hole.hole.as_ref().unwrap().expected, "node");

    // Line 8: `      text(?)` -> `?` at 1-based col 12..13
    let text_hole = hole_diags
        .iter()
        .find(|d| d.hole.as_ref().is_some_and(|h| h.context == "text content"))
        .expect("text content hole present");
    assert_eq!(text_hole.error.span.line, 8);
    assert_eq!(text_hole.error.span.col, 12);
    assert_eq!(text_hole.error.span.end_col, 13);
    assert!(
        text_hole
            .hole
            .as_ref()
            .unwrap()
            .candidates
            .iter()
            .any(|c| c == "label"),
        "expected `label` candidate in text hole: {:?}",
        text_hole.hole
    );

    // Line 9: `      button("Go", press=?)` -> `?` at 1-based col 26..27
    let press_hole = hole_diags
        .iter()
        .find(|d| d.hole.as_ref().is_some_and(|h| h.context == "button.press"))
        .expect("button.press hole present");
    assert_eq!(press_hole.error.span.line, 9);
    assert_eq!(press_hole.error.span.col, 26);
    assert_eq!(press_hole.error.span.end_col, 27);
    assert!(
        press_hole
            .hole
            .as_ref()
            .unwrap()
            .candidates
            .iter()
            .any(|c| c == "ping"),
        "expected `ping` candidate in press hole: {:?}",
        press_hole.hole
    );
}

#[test]
fn s2_slate_v1_vocab_card_size_and_no_legacy_syntax() {
    let output = Command::new(env!("CARGO_BIN_EXE_contract"))
        .arg("vocab")
        .output()
        .expect("run contract vocab");
    assert!(output.status.success(), "{output:?}");
    let card = String::from_utf8(output.stdout).unwrap();
    assert!(
        card.len() <= 12_288,
        "contract vocab card exceeds 12,288 B: {} B",
        card.len()
    );
    assert!(
        card.contains("Slate v1") && card.contains(".scalars") && card.contains("def setLow"),
        "vocab card must teach canonical Slate v1:\n{card}"
    );

    // Every `contract` fence in `card.md` must be free of legacy `action `, `s.length`, and `${...}`.
    let card_md = fs::read_to_string(repo_root().join("contract/cli/src/vocab/card.md")).unwrap();
    assert!(
        !card_md.contains(" s.length") && !card_md.contains("`s.length`"),
        "card.md must not teach legacy `s.length`"
    );
    assert!(
        !card_md.contains("action setLow") && !card_md.contains("action open"),
        "card.md must not teach legacy `action` keyword"
    );
    assert!(
        !card_md.contains("`${"),
        "card.md must not teach legacy template `${{...}}`"
    );

    // W1 seeded mutation check: legacy `action` and `s.length` fail Slate v1 parsing/HIR!
    let seeded_action = "component App:\n  action go:\n    return\n  view:\n    text \"x\"\n";
    assert!(
        contract_slate::parse_module(ModuleId(0), seeded_action, None).is_err(),
        "seeded legacy `action` must fail Slate v1 parse"
    );
    let seeded_len =
        "component App:\n  state s: string = \"hi\"\n  derive n = s.length\n  view:\n    text s\n";
    assert!(
        contract_slate::compile_source(seeded_len).is_err(),
        "seeded legacy `s.length` must fail Slate v1 compile"
    );
}
