//! End-to-end W1 integration & seeded-failure test suite for Contract Slate
//! (`LLP 1228.003` S1, `LLP 1225.000`, `LLP 1226.000`, `LLP 1227.003`).

use contract_slate::hir_api::{DesignInput, ModuleId, Ty};
use contract_slate::{
    check_no_holes, check_source, compile_source, compile_with_oracle, is_slate_source,
    lower_hir_to_def_ir, parse_module, verify_hir_vs_plan_turn, CompilerSession, CstSink,
};
use exact_plan::digests::artifact_sha256;
use exact_plan::{DeriveKind, Opcode, Plan, Value};
use exact_sdui_server::EnvelopeManifest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[test]
fn hello_slate_compiles_under_300b_and_zero_js_web() {
    let src = "\
// slate
component Hello:
  view:
    text \"Hello world\"
";
    assert!(is_slate_source(src));
    assert!(!is_slate_source(
        "component Hello { view { text \"Hello\" } }"
    ));

    let plan = compile_source(src).expect("Hello Slate should compile cleanly");
    assert!(
        plan.pic_defs.is_empty(),
        "single-component app uses root-only base Format 7"
    );
    assert!(plan.def_imports.is_empty());
    assert!(plan.component_uses.is_empty());

    let encoded = plan.encode();
    assert!(
        encoded.len() <= 300,
        "apps/hello Slate Format-7 Plan must stay <= 300 B, got {} B",
        encoded.len()
    );

    let decoded = Plan::decode(&encoded).expect("Format-7 decode");
    decoded.validate().expect("Format-7 validate");

    // End-to-end static web build through `contract` dialect dispatch -> `exact_static_web::build`!
    let tmp = std::env::temp_dir().join(format!("exact_slate_hello_{}", std::process::id()));
    let app_dir = tmp.join("app");
    let out_dir = tmp.join("out");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&app_dir).unwrap();
    std::fs::write(app_dir.join("app.contract"), src).unwrap();
    std::fs::write(
        app_dir.join("app.json"),
        r#"{"name":"Hello","id":"com.exact.hello","app":{"id":"com.exact.hello","name":"Hello"}}"#,
    )
    .unwrap();
    let env = exact_static_web::build(&exact_static_web::Build {
        app: app_dir.clone(),
        out: out_dir.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env.exit_code, 0,
        "static web build failed on Slate Hello: {env:?}"
    );
    let html = std::fs::read_to_string(out_dir.join("index.html")).expect("index.html");
    assert!(html.contains("Hello world"), "HTML missing text: {html}");
    assert!(!html.contains("<script"), "static Hello Slate emits 0 B JS");
    assert!(
        html.len() <= 286,
        "Hello Slate static HTML must hold the 286 B ratchet, got {} B: {html}",
        html.len()
    );
    eprintln!(
        "Hello Slate proof: plan={} B (<=300 B), index.html={} B (<=286 B, 0 B JS)",
        encoded.len(),
        html.len()
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn lexical_refusals_and_slashdash_hole_isolation() {
    // S001: tabs and odd indentation refused
    let err =
        parse_module(ModuleId(0), "component A:\n\tview:\n\t\ttext \"x\"\n", None).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S001"),
        "expected S001 for tab: {err:?}"
    );
    let err = parse_module(
        ModuleId(0),
        "component A:\n   view:\n     text \"x\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S001"),
        "expected S001 for odd indent: {err:?}"
    );

    // S002: `#` comment refused
    let err = parse_module(
        ModuleId(0),
        "# shell comment\ncomponent A:\n  view:\n    text \"x\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S002"),
        "expected S002 for # comment: {err:?}"
    );

    // S004: leading-zero integer literal refused
    let err = parse_module(
        ModuleId(0),
        "component A:\n  state n: int = 01\n  view:\n    text \"x\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S004"),
        "expected S004 for 01: {err:?}"
    );

    // S005: `++` / `--` refused
    let err = parse_module(
        ModuleId(0),
        "component A:\n  state n: int = 0\n  def bump:\n    n++\n  view:\n    text \"x\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S005"),
        "expected S005 for ++: {err:?}"
    );

    // S008: reserved punctuation `;` refused
    let err = parse_module(
        ModuleId(0),
        "component A:\n  state n: int = 1;\n  view:\n    text \"x\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S008"),
        "expected S008 for `;`: {err:?}"
    );

    // S009: unescaped `${` in string literal refused
    let err = parse_module(
        ModuleId(0),
        "component A:\n  view:\n    text \"hi ${x}\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S009"),
        "expected S009 for `${{`: {err:?}"
    );

    // S010: `=` inside brace record literal refused
    let err = parse_module(
        ModuleId(0),
        "component A:\n  state r = { a = 1 }\n  view:\n    text \"x\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S010"),
        "expected S010 for record `=`: {err:?}"
    );

    // S011: space between tag and `(` refused
    let err = parse_module(
        ModuleId(0),
        "component A:\n  view:\n    button (aria-label=\"Go\"):\n      text \"Go\"\n",
        None,
    )
    .unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "S011"),
        "expected S011 for `button (`: {err:?}"
    );

    // Optional CstSink populates lossless tokens only when passed Some
    let mut sink = CstSink::default();
    parse_module(
        ModuleId(0),
        "component A:\n  view:\n    text \"ok\"\n",
        Some(&mut sink),
    )
    .expect("parse with sink");
    assert!(!sink.tokens.is_empty());

    // `?` hole passes `check_source` (recording expected Ty) and is refused at release choke point
    let with_hole = "\
component A:
  state count: int = ?
  view:
    text \"x\"
";
    let hir = check_source(with_hole).expect("dev check accepts ? hole");
    assert_eq!(hir.holes.len(), 1);
    assert_eq!(hir.holes[0].expected, Ty::Int);
    let hole_err = check_no_holes(&hir).unwrap_err();
    assert!(hole_err.iter().any(|d| d.code == "H001"));
    assert!(compile_source(with_hole).is_err());

    // Isolated `/-` slashdash discards `/- text(?)` so ZERO holes leak into HIR or release compile!
    let with_slashdash = "\
component A:
  view:
    /- text(?)
    text \"live\"
";
    let hir_sd = check_source(with_slashdash).expect("slashdash check");
    assert!(
        hir_sd.holes.is_empty(),
        "slashdash must discard inner `?` hole"
    );
    compile_source(with_slashdash).expect("slashdash compiles cleanly");
}

#[test]
fn compositional_a11y_checks_slot_fills_and_fragments() {
    // A001: nested interactive element across component boundary refused!
    let nested_interactive = "\
component InnerBtn:
  view:
    button(aria-label=\"inner\"):
      text \"Inner\"

component App:
  view:
    button(aria-label=\"outer\"):
      InnerBtn
";
    let err = check_source(nested_interactive).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "A001"),
        "expected A001 nested interactive: {err:?}"
    );

    // A002: `a11y-merge=true` combined with `aria-label` refused!
    let merge_and_label = "\
component App:
  view:
    button(a11y-merge=true, aria-label=\"Go\"):
      text \"Go\"
";
    let err = check_source(merge_and_label).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "A002"),
        "expected A002 merge+label: {err:?}"
    );

    // A004: `for` loop inside a `slot_fill` under `button(a11y-merge=true): Card(...)` refused!
    let for_in_merge_fill = "\
component Card:
  view:
    slot

component App:
  state items: list<string> = [\"a\", \"b\"]
  view:
    button(a11y-merge=true):
      Card:
        fill:
          for item in items key=item:
            text item
";
    let err = check_source(for_in_merge_fill).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "A004"),
        "expected A004 for under a11y-merge fill: {err:?}"
    );

    // PASS: button labeled ONLY by a child `fragment` passes compositional a11y!
    let labeled_by_fragment = "\
component App:
  fragment Label:
    text \"Submit\"
  view:
    button:
      Label
";
    compile_source(labeled_by_fragment).expect("button labeled by fragment must pass a11y");
}

#[test]
fn sequential_ssa_handler_verified_by_independent_hir_lean_oracle_and_seeded_bug() {
    let src = "\
component Counter:
  state count: int = 1
  state snap: int = 0
  derive doubled: int = count * 2
  def bump:
    count = count + 1
    snap = doubled
  def branch(flag: bool):
    if flag:
      count = count + 10
      return
    count = count + 1
  def bail:
    count = 99
    abort
  view:
    text \"Counter\"
";
    let (hir, plan, lean) = compile_with_oracle(src).expect("compile_with_oracle");
    assert!(
        lean.contains("Counter"),
        "Lean oracle should name component"
    );
    assert!(lean.contains("bump"), "Lean oracle should print def bump");

    let comp = &hir.components[0];
    let init = vec![Value::Int(1), Value::Int(0)];

    // 1. Dirty-derive re-synthesis: count 1 -> 2, snap = doubled = 4!
    verify_hir_vs_plan_turn(comp, &plan, "bump", &init, &[]).expect("bump matches HIR oracle");

    // 2. Early return branch (true -> count = 11; false -> count = 2)
    verify_hir_vs_plan_turn(comp, &plan, "branch", &init, &[Value::Bool(true)])
        .expect("branch(true) matches HIR oracle");
    verify_hir_vs_plan_turn(comp, &plan, "branch", &init, &[Value::Bool(false)])
        .expect("branch(false) matches HIR oracle");

    // 3. AbortTurn rollback: count stays 1!
    verify_hir_vs_plan_turn(comp, &plan, "bail", &init, &[]).expect("bail matches HIR oracle");

    // 4. W1 SEEDED LOWERING BUG: mutate emitted Format-7 `Opcode::I53Add` byte into `Opcode::I53Sub`
    //    and confirm our independent HIR oracle catches it immediately!
    let mut buggy = plan.clone();
    let code = buggy.code.to_mut();
    let add_op = Opcode::I53Add as u8;
    let sub_op = Opcode::I53Sub as u8;
    let mut mutated = false;
    for byte in code.iter_mut() {
        if *byte == add_op {
            *byte = sub_op;
            mutated = true;
            break;
        }
    }
    assert!(mutated, "expected Opcode::I53Add in emitted bytecode");
    let caught = verify_hir_vs_plan_turn(comp, &buggy, "bump", &init, &[]);
    assert!(
        caught.is_err(),
        "W1 seeded mutation (Add -> Sub) MUST be refused by independent HIR oracle"
    );
}

#[test]
fn guard_derived_disabled_optimistic_load_post_emit_and_float_key_refusals() {
    // 1. Valid `when`-guarded handler synthesizes `DeriveKind::EventGuard` and auto-wires `disabled`
    let valid_guarded = "\
component Form:
  state ready: bool = false
  def submit when ready:
    ready = false
  view:
    button(press=submit):
      text \"Submit\"
";
    let plan = compile_source(valid_guarded).expect("valid guarded handler");
    assert!(
        plan.derives
            .iter()
            .any(|d| d.kind == DeriveKind::EventGuard),
        "when-guarded handler must emit DeriveKind::EventGuard"
    );

    // 2. H014: manual `disabled=` on button bound to guarded handler refused!
    let manual_disabled = "\
component Form:
  state ready: bool = false
  def submit when ready:
    ready = false
  view:
    button(press=submit, disabled=true):
      text \"Submit\"
";
    let err = check_source(manual_disabled).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "H014"),
        "expected H014: {err:?}"
    );

    // 3. H011: raw event parameter inside `when` guard refused!
    let param_in_when = "\
component Form:
  def submit(raw: string) when raw == \"ok\":
    return
  view:
    text \"x\"
";
    let err = check_source(param_in_when).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "H011"),
        "expected H011: {err:?}"
    );

    // 4. H010: cross-component optimistic slot flowing into child prop -> `load` refused!
    let optimistic_load = "\
source items(q: string) -> List<string>:
  url = \"/items\"

source save(v: string) -> unit:
  url = \"/save\"
  method = \"POST\"

component Child(query: string):
  load data = items(query)
  view:
    text \"child\"

component App:
  state q: string = \"\"
  send do_save = save(q):
    optimistic:
      q = \"pending\"
  view:
    Child(query=q)
";
    let err = check_source(optimistic_load).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "H010"),
        "expected H010 cross-component: {err:?}"
    );

    // 5. H012: reading a prop after `emit` in the same handler refused!
    let post_emit_prop = "\
component Child(label: string):
  state out: string = \"\"
  def ping:
    emit changed
    out = label
  view:
    text out
";
    let err = check_source(post_emit_prop).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "H012"),
        "expected H012 post-emit prop: {err:?}"
    );

    // 6. H013: duplicate `#anchor` ID inside one component refused!
    let dup_anchor = "\
component App:
  view:
    text#hero \"A\"
    text#hero \"B\"
";
    let err = check_source(dup_anchor).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "H013"),
        "expected H013 dup anchor: {err:?}"
    );

    // 7. H015: `float` `for` key refused!
    let float_key = "\
component App:
  state scores: list<float> = [1.5, 2.5]
  view:
    for s in scores key=s:
      text \"item\"
";
    let err = check_source(float_key).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "H015"),
        "expected H015 float key: {err:?}"
    );
}

#[test]
fn acyclic_module_use_dag_refuses_cycle_and_resolves_multi_file() {
    let mut ok_ws = BTreeMap::new();
    ok_ws.insert(
        "app.contract".to_string(),
        "\
use Badge from \"./badge.contract\"
component App:
  view:
    Badge(label=\"v7\")
"
        .to_string(),
    );
    ok_ws.insert(
        "badge.contract".to_string(),
        "\
export component Badge(label: string):
  view:
    text label
"
        .to_string(),
    );
    let mut sess = CompilerSession::new(DesignInput::default());
    let (plan, stats) = sess
        .compile_in_memory(&ok_ws, "app.contract")
        .expect("multi-file workspace compiles");
    assert_eq!(stats.total_defs, 2);
    assert_eq!(plan.pic_defs.len(), 2);

    // Cyclic imports MUST be refused with `contract-import-cycle`!
    let mut cycle_ws = BTreeMap::new();
    cycle_ws.insert(
        "a.contract".to_string(),
        "use B from \"./b.contract\"\ncomponent A:\n  view:\n    text \"a\"\n".to_string(),
    );
    cycle_ws.insert(
        "b.contract".to_string(),
        "use A from \"./a.contract\"\ncomponent B:\n  view:\n    text \"b\"\n".to_string(),
    );
    let err = sess.compile_in_memory(&cycle_ws, "a.contract").unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "contract-import-cycle"),
        "expected contract-import-cycle: {err:?}"
    );
}

#[test]
fn bounded_fragment_expansion_fails_loudly_past_256_nodes_while_components_scale_linearly() {
    // 5-level binary fragment diamond -> >256 nodes MUST fail with `contract-fragment-expansion-limit`
    // (`LLP 1229.001` D5.3: silent auto-promotion deleted!).
    let src = "\
component App:
  fragment Leaf:
    view:
      text \"0\"
      text \"1\"
      text \"2\"
      text \"3\"
      text \"4\"
      text \"5\"
      text \"6\"
      text \"7\"
      text \"8\"
      text \"9\"
  fragment L4:
    Leaf
    Leaf
  fragment L3:
    L4
    L4
  fragment L2:
    L3
    L3
  fragment L1:
    L2
    L2
  fragment L0:
    L1
    L1
  view:
    L0
";
    let hir = check_source(src).expect("diamond check");
    let err = lower_hir_to_def_ir(&hir, &DesignInput::default()).unwrap_err();
    assert!(
        err.iter()
            .any(|d| d.code == "contract-fragment-expansion-limit"),
        "fragment exceeding 256 MIR nodes MUST emit `contract-fragment-expansion-limit`: {err:?}"
    );

    // Extracting reusable `component`s compiles once per def and scales linearly O(levels)!
    let comp5 = "\
component App:
  view:
    L1
    L1
component L1:
  view:
    L2
    L2
component L2:
  view:
    L3
    L3
component L3:
  view:
    L4
    L4
component L4:
  view:
    Leaf
    Leaf
component Leaf:
  view:
    text \"0\"
    text \"1\"
    text \"2\"
    text \"3\"
    text \"4\"
";
    let comp10 = "\
component App:
  view:
    L1
    L1
component L1:
  view:
    L2
    L2
component L2:
  view:
    L3
    L3
component L3:
  view:
    L4
    L4
component L4:
  view:
    L5
    L5
component L5:
  view:
    L6
    L6
component L6:
  view:
    L7
    L7
component L7:
  view:
    L8
    L8
component L8:
  view:
    L9
    L9
component L9:
  view:
    Leaf
    Leaf
component Leaf:
  view:
    text \"0\"
    text \"1\"
    text \"2\"
    text \"3\"
    text \"4\"
";
    let bytes5 = compile_source(comp5).expect("comp5").encode();
    let bytes10 = compile_source(comp10).expect("comp10").encode();
    assert!(
        bytes10.len() <= bytes5.len() * 2 + 2048,
        "10-level component diamond MUST scale linearly (5-level={} B, 10-level={} B)",
        bytes5.len(),
        bytes10.len()
    );
}

#[test]
fn pic_multi_component_sdui_export_and_incremental_session_byte_identity() {
    let mut ws = BTreeMap::new();
    ws.insert(
        "app.contract".to_string(),
        "\
use Header from \"./header.contract\"
use Badge from \"./badge.contract\"
component App:
  view:
    Header
    Badge(label=\"Ready\")
"
        .to_string(),
    );
    ws.insert(
        "header.contract".to_string(),
        "\
export component Header:
  view:
    text \"Exact Slate\"
"
        .to_string(),
    );
    ws.insert(
        "badge.contract".to_string(),
        "\
export component Badge(label: string):
  view:
    text \"v1\"
    text label
"
        .to_string(),
    );

    let mut session = CompilerSession::new(DesignInput::default());
    let (plan1, stats1) = session
        .compile_in_memory(&ws, "app.contract")
        .expect("initial multi-component compile");
    assert_eq!(stats1.total_defs, 3);
    assert_eq!(stats1.relowered_defs, 3);
    assert_eq!(plan1.pic_defs.len(), 3);
    assert_eq!(plan1.sdui_exports.len(), 2);

    // Verify SDUI EnvelopeManifest reads explicit `sdui_exports` cleanly!
    let manifest = EnvelopeManifest::from_plan(&plan1);
    assert!(manifest.components.iter().any(|c| c.name == "Badge"));

    let header_sha1 = artifact_sha256(&plan1, 1).unwrap();
    let badge_sha1 = artifact_sha256(&plan1, 2).unwrap();

    // Edit ONLY `badge.contract`'s private body (keep `export component Badge(label: str)` intact!)
    ws.insert(
        "badge.contract".to_string(),
        "\
export component Badge(label: string):
  view:
    text \"v2-edited\"
    text label
"
        .to_string(),
    );
    let mut snap = BTreeMap::new();
    for (k, v) in &ws {
        snap.insert(PathBuf::from(k), v.as_bytes().to_vec());
    }
    assert_eq!(
        session.ledger.first_changed_in_memory(&snap),
        Some(PathBuf::from("badge.contract"))
    );

    let (inc_plan, stats2) = session
        .compile_in_memory(&ws, "app.contract")
        .expect("incremental compile");
    assert_eq!(
        stats2.relowered_defs, 1,
        "leaf private body edit MUST re-lower ONLY 1 def, got {stats2:?}"
    );
    assert_eq!(
        stats2.cache_hits, 2,
        "untouched root + sibling def MUST be cache hits, got {stats2:?}"
    );

    // Clean build in a fresh session MUST produce byte-for-byte IDENTICAL Format-7 bytes!
    let mut clean_session = CompilerSession::new(DesignInput::default());
    let (clean_plan, _) = clean_session
        .compile_in_memory(&ws, "app.contract")
        .expect("clean rebuild");
    assert_eq!(
        inc_plan.encode(),
        clean_plan.encode(),
        "incremental Format-7 Plan MUST equal fresh clean build byte-for-byte"
    );

    // Untouched `Header` def's `artifact_sha256` MUST be 100% invariant (zero ancestor cascade)!
    let header_sha2 = artifact_sha256(&inc_plan, 1).unwrap();
    let badge_sha2 = artifact_sha256(&inc_plan, 2).unwrap();
    assert_eq!(
        header_sha1, header_sha2,
        "untouched Header def artifact_sha256 must not cascade on Badge leaf edit"
    );
    assert_ne!(
        badge_sha1, badge_sha2,
        "edited Badge def artifact_sha256 must update"
    );
}

#[test]
fn p12_zero_thread_local_gate_across_hir_api_and_slate() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dirs = [
        manifest_dir.join("src"),
        manifest_dir.join("../hir-api/src"),
    ];
    let needle = concat!("thread_local", "!");
    let mut scanned = 0usize;
    for dir in dirs {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            scanned += 1;
            let text = std::fs::read_to_string(&path).expect("read rs");
            let has_tl = text.lines().any(|line| {
                let t = line.trim();
                !t.starts_with("//") && t.contains(needle)
            });
            assert!(
                !has_tl,
                "P12 violation: thread_local static found in {}",
                path.display()
            );
        }
    }
    assert!(
        scanned >= 10,
        "expected to scan >= 10 source files, got {scanned}"
    );
}
