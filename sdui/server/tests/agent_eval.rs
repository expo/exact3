//! W1 seeded verification tests for `LLP 1219.000` (D1–D4) and `LLP 1219.001` (D1–D2):
//! - Single-source `<= 1,500 B` `widget_schema_card()`
//! - Structured `JsonlDiagnostic` with 1-edit repair hints and `NON_TEXT_SINK` precedence
//! - Deterministic 1-turn agent widget repair via headless `dry_run_widget()`
//! - Copy-on-write post-`done` `"patch"` op with atomic rollback on faults + cell migration
//! - Declarative nested `ScreenTemplate` + sparse `ScreenSession::diff` (`P1`) + `feed_stream_bytes`
//! - `EnvelopeManifest::from_plan(&exact_plan::Plan)` + typed TS/Rust SDK emission (`P15`).

use exact_core::sub_arena::{SubArenaId, SubArenaTable};
use exact_core::CoreSession;
use exact_engine_wire::DecodeBudget;
use exact_sdui_host::RemoteRegion;
use exact_sdui_server::demo::{
    build_screen_x3rs_stream, compile_demo_screen, demo_envelope_digest,
};
use exact_sdui_server::{
    dry_run_widget, widget_schema_card, EnvelopeManifest, JsonlCompiler, ScreenNode, ScreenSession,
    ScreenTemplate,
};
use exact_sdui_wire::{decode_x3wd, Frame, ScalarValue, StylePreset, WidgetCellGraph, WireError};
use std::path::Path;

#[test]
fn widget_schema_card_stays_under_1500_bytes_and_lists_canonical_vocab() {
    let card = widget_schema_card();
    assert!(
        card.len() <= 1_500,
        "widget_schema_card must be <= 1,500 UTF-8 bytes, got {}",
        card.len()
    );
    for token in [
        "init",
        "cell",
        "calc",
        "series",
        "node",
        "patch",
        "done",
        "slider",
        "switch",
        "chart",
        "USD",
        "accent-soft",
        "metric",
        "serverAction",
    ] {
        assert!(card.contains(token), "schema card missing '{token}'");
    }
}

#[test]
fn seeded_jsonl_diagnostics_actionable_1_edit_fixes_and_single_turn_agent_repair() {
    // Seeded 1: unknown field "onClick" -> UNKNOWN_FIELD with "onPress" fix.
    let mut c = JsonlCompiler::new();
    c.feed_line_checked("{\"op\":\"init\",\"id\":\"w\",\"title\":\"W\"}")
        .unwrap();
    let d1 = c
        .feed_line_checked("{\"op\":\"node\",\"id\":\"b\",\"parent\":\"root\",\"kind\":\"button\",\"label\":\"Go\",\"onClick\":{}}")
        .unwrap_err();
    assert_eq!(d1.line, 2);
    assert_eq!(d1.code, "UNKNOWN_FIELD");
    assert_eq!(d1.field, "onClick");
    assert!(d1.fix.as_deref().unwrap().contains("onPress"));

    // Seeded 2: typo'd kind "slidr" -> UNKNOWN_KIND with "slider" fix.
    let d2 = c
        .feed_line_checked("{\"op\":\"node\",\"id\":\"s\",\"parent\":\"root\",\"kind\":\"slidr\"}")
        .unwrap_err();
    assert_eq!(d2.code, "UNKNOWN_KIND");
    assert!(d2.fix.as_deref().unwrap().contains("slider"));

    // Seeded 3: typo'd format "USDx" -> UNKNOWN_FMT with "USD" fix.
    let d3 = c
        .feed_line_checked(
            "{\"op\":\"node\",\"id\":\"t\",\"parent\":\"root\",\"kind\":\"text\",\"fmt\":\"USDx\"}",
        )
        .unwrap_err();
    assert_eq!(d3.code, "UNKNOWN_FMT");
    assert!(d3.fix.as_deref().unwrap().contains("USD"));

    // Seeded 4: raw CSS string "style": "color:red" MUST return NON_TEXT_SINK (WireError::NonTextStringSink).
    let d4 = c
        .feed_line_checked("{\"op\":\"node\",\"id\":\"x\",\"parent\":\"root\",\"kind\":\"text\",\"style\":\"color:red\"}")
        .unwrap_err();
    assert_eq!(d4.code, "NON_TEXT_SINK");
    assert_eq!(
        c.feed_line("{\"op\":\"node\",\"id\":\"x2\",\"parent\":\"root\",\"kind\":\"text\",\"style\":\"color:red\"}"),
        Err(WireError::NonTextStringSink)
    );

    // Seeded 5: typo'd style token "crad" -> UNKNOWN_STYLE with "card" fix.
    let d5 = c
        .feed_line_checked("{\"op\":\"node\",\"id\":\"c\",\"parent\":\"root\",\"kind\":\"card\",\"style\":{\"surface\":\"crad\"}}")
        .unwrap_err();
    assert_eq!(d5.code, "UNKNOWN_STYLE");
    assert!(d5.fix.as_deref().unwrap().contains("card"));

    // Deterministic 1-turn agent repair loop via dry_run_widget():
    let broken_widget = concat!(
        "{\"op\":\"init\",\"id\":\"tip\",\"title\":\"Tip Calculator\"}\n",
        "{\"op\":\"cell\",\"id\":\"bill\",\"kind\":\"number\",\"value\":85}\n",
        "{\"op\":\"cell\",\"id\":\"pct\",\"kind\":\"number\",\"value\":20}\n",
        "{\"op\":\"calc\",\"id\":\"total\",\"expr\":\"bill * (1 + pct / 100)\"}\n",
        "{\"op\":\"node\",\"id\":\"s1\",\"parent\":\"root\",\"kind\":\"slidr\",\"cell\":\"bill\",\"min\":10,\"max\":500}\n",
        "{\"op\":\"node\",\"id\":\"k1\",\"parent\":\"root\",\"kind\":\"kpi\",\"label\":\"Total\",\"ref\":\"total\",\"fmt\":\"USDx\",\"style\":{\"surface\":\"crad\"}}\n",
        "{\"op\":\"done\"}\n"
    );
    let first_report = dry_run_widget(broken_widget);
    assert!(!first_report.ok);
    assert_eq!(first_report.diagnostics.len(), 2);
    assert_eq!(first_report.diagnostics[0].code, "UNKNOWN_KIND");
    assert_eq!(first_report.diagnostics[1].code, "UNKNOWN_STYLE");

    // Apply the exact diagnostics in 1 repair pass -> valid binary X3WD <= 2 KiB.
    let repaired_widget = broken_widget
        .replace("\"slidr\"", "\"slider\"")
        .replace("\"USDx\"", "\"USD\"")
        .replace("\"crad\"", "\"card\"");
    let second_report = dry_run_widget(&repaired_widget);
    assert!(
        second_report.ok,
        "diagnostics: {:?}",
        second_report.diagnostics
    );
    assert_eq!(second_report.degraded_calcs, 0);
    assert!(second_report.wire_bytes <= 2_048);
    assert!(second_report.skeleton_id.is_some());
    assert!(second_report.preview_texts.contains(&"$102.00".to_string()));
}

#[test]
fn seeded_copy_on_write_patch_rolls_back_on_faults_and_migrates_live_cells() {
    let base = concat!(
        "{\"op\":\"init\",\"id\":\"budget\",\"title\":\"Budget\"}\n",
        "{\"op\":\"cell\",\"id\":\"income\",\"kind\":\"number\",\"value\":5000}\n",
        "{\"op\":\"cell\",\"id\":\"rent\",\"kind\":\"number\",\"value\":1800}\n",
        "{\"op\":\"calc\",\"id\":\"left\",\"expr\":\"income - rent\"}\n",
        "{\"op\":\"node\",\"id\":\"k_left\",\"parent\":\"root\",\"kind\":\"kpi\",\"label\":\"Remaining\",\"ref\":\"left\",\"fmt\":\"USD\"}\n",
        "{\"op\":\"done\"}\n"
    );
    let mut compiler = JsonlCompiler::new();
    let mut initial_frames = Vec::new();
    for line in base.lines() {
        initial_frames.extend(compiler.feed_line_checked(line).unwrap());
    }
    assert_eq!(compiler.version(), 1);
    let v1_skel = &initial_frames[initial_frames.len() - 2].bytes;

    // Seeded 1: patch attempting cell kind flip (number -> string) fails closed without mutating compiler.
    let bad_kind = compiler
        .feed_line_checked("{\"op\":\"patch\",\"cells\":{\"income\":\"five-thousand\"}}")
        .unwrap_err();
    assert_eq!(bad_kind.code, "KIND_MISMATCH");
    assert_eq!(compiler.version(), 1);

    // Seeded 2: patch attempting a calc cycle fails closed without mutating compiler.
    let bad_cycle = compiler
        .feed_line_checked("{\"op\":\"patch\",\"calcs\":{\"left\":\"left + 1\"}}")
        .unwrap_err();
    assert_eq!(bad_cycle.code, "CYCLE_DETECTED");
    assert_eq!(compiler.version(), 1);

    // Seeded 3: patch attempting forbidden "href" injection fails with NON_TEXT_SINK.
    let bad_href = compiler
        .feed_line_checked(
            "{\"op\":\"patch\",\"nodes\":{\"k_left\":{\"href\":\"https://evil.test\"}}}",
        )
        .unwrap_err();
    assert_eq!(bad_href.code, "NON_TEXT_SINK");
    assert_eq!(compiler.version(), 1);

    // Valid post-done patch updates calc + SPT1 style -> emits newly sealed Skeleton (version 2).
    let patched_frames = compiler
        .feed_line_checked(
            "{\"op\":\"patch\",\"calcs\":{\"left\":\"income - rent - 200\"},\"nodes\":{\"k_left\":{\"style\":{\"surface\":\"success-soft\",\"tone\":\"success\"}}}}",
        )
        .unwrap();
    assert_eq!(compiler.version(), 2);
    assert_eq!(patched_frames.len(), 2);

    // Verify user's edited `income` cell value migrates cleanly from v1 -> v2!
    let mut b1 = DecodeBudget::sandboxed_widget().track();
    let Frame::Skeleton {
        cells: c1,
        tables: t1,
        calcs: k1,
        series: s1,
        ..
    } = decode_x3wd(v1_skel, &mut b1).unwrap()
    else {
        panic!("expected v1 skeleton");
    };
    let mut g1 = WidgetCellGraph::build(c1, t1, k1, s1).unwrap();
    g1.set_cell(0, ScalarValue::Number(6_000.0)).unwrap();
    let user_snap = g1.snapshot();

    let mut b2 = DecodeBudget::sandboxed_widget().track();
    let Frame::Skeleton {
        version: v2,
        cells: c2,
        tables: t2,
        calcs: k2,
        series: s2,
        ..
    } = decode_x3wd(&patched_frames[0].bytes, &mut b2).unwrap()
    else {
        panic!("expected v2 skeleton");
    };
    assert_eq!(v2, 2);
    let mut g2 = WidgetCellGraph::build(c2, t2, k2, s2).unwrap();
    g2.migrate_from(&user_snap).unwrap();
    // 6000 (preserved user edit) - 1800 - 200 = 4000!
    assert_eq!(g2.calc_value(0), Some(&ScalarValue::Number(4_000.0)));
}

#[test]
fn declarative_screen_template_auto_diff_and_stream_delivery_hold() {
    let digest = demo_envelope_digest();
    let card_style = StylePreset::default()
        .with_surface(StylePreset::surface_from_name("card").unwrap())
        .with_padding(StylePreset::spacing_from_name("md").unwrap());

    // 1. JSON ScreenNode deserialization + duplicate slot rejection.
    let json_node: ScreenNode = serde_json::from_str(
        r#"{"kind":"column","children":[{"kind":"text","slot":"title","text":"Hi"},{"kind":"text","slot":"title","text":"Dup"}]}"#,
    )
    .unwrap();
    let dup_tpl = ScreenTemplate::from_root("dup", "Dup", digest, json_node);
    assert_eq!(dup_tpl.compile(1).unwrap_err().code, "DUPLICATE_SLOT");

    // 2. Compiled demo template + rust slot constants + sparse ScreenSession::diff.
    let compiled = compile_demo_screen("overview", 1, 0, false);
    let rust_consts = compiled.generate_rust_slot_constants();
    assert!(rust_consts.contains("pub const SLOT_SUMMARY: &str = \"summary\";"));
    assert!(rust_consts.contains("pub const SLOT_ISLAND_STATUS: &str = \"island_status\";"));

    let mut session = ScreenSession::new(compiled.clone());
    // Unchanged update MUST return Ok(None) (P1).
    assert_eq!(
        session
            .diff(&[(
                "headline",
                ScalarValue::Str(
                    "Overview Feed — Live FirstParty X3RS screen from Rust server".into()
                ),
            )])
            .unwrap(),
        None
    );

    // Unknown slot name MUST return Err with 1-edit spelling suggestion!
    let typo_err = session
        .diff(&[("sumary", ScalarValue::Str("x".into()))])
        .unwrap_err();
    assert_eq!(typo_err.code, "UNKNOWN_SLOT");
    assert!(typo_err.fix.as_deref().unwrap().contains("summary"));

    // Changed slot produces minimal SlotDelta; streaming into RemoteRegion updates in place.
    let delta_bytes = session
        .diff(&[("summary", ScalarValue::Str("Updated summary v2".into()))])
        .unwrap()
        .expect("changed slot emits SlotDelta");
    assert!(delta_bytes.len() < compiled.skeleton_bytes.len());

    let mut core = CoreSession::new(8801);
    let mut arenas = SubArenaTable::default();
    let mut remote = RemoteRegion::new(
        SubArenaId(1),
        digest,
        ["NoteScratchpad".to_string()],
        [
            "bump_counter".to_string(),
            "refresh_feed".to_string(),
            "toggle_unknown".to_string(),
        ],
    );
    let init_stream = build_screen_x3rs_stream("overview", 1, 0, false, None, 1);
    remote
        .feed_stream_bytes(&mut core, &mut arenas, 1, &init_stream)
        .unwrap();
    remote
        .set_island_local_state(
            "NoteScratchpad",
            "scratch",
            "draft_len",
            ScalarValue::Number(17.0),
        )
        .unwrap();
    let delta_stream =
        build_screen_x3rs_stream("overview", 2, 1, false, Some(remote.skeleton_id), 2);
    assert!(delta_stream.len() < init_stream.len());
    let texts = remote
        .feed_stream_bytes(&mut core, &mut arenas, 2, &delta_stream)
        .unwrap();
    assert!(texts.iter().any(|t| t.contains("clicks: 1")));
    assert_eq!(
        remote.islands[&("NoteScratchpad".into(), "scratch".into())]
            .local_state
            .get("draft_len"),
        Some(&ScalarValue::Number(17.0))
    );
    let _ = card_style;
}

#[test]
fn envelope_manifest_from_plan_derives_primitives_tokens_components_actions_and_ts_sdk() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap();
    let plan = contract::compile_path(&root.join("apps/sdui-demo/app.contract")).unwrap();
    let manifest1 = EnvelopeManifest::from_plan(&plan);
    let manifest2 = EnvelopeManifest::from_plan(&plan);
    assert_eq!(manifest1, manifest2);
    assert_eq!(manifest1.envelope_digest(), manifest2.envelope_digest());
    assert!(!manifest1.linked_primitives.is_empty());

    // Also compile a synthetic .contract declaring theme tokens, ComponentDef props, and typed actions.
    let tmp = tempfile::tempdir().unwrap();
    let contract_path = tmp.path().join("manifest_probe.contract");
    std::fs::write(
        &contract_path,
        r##"theme
  brand = "#2563eb"
  ink = "#0f172a"

component ManifestProbe
  state count: number = 0
  action saveNote(noteId: string, pinned: bool)
    count = count + 1
  view
    column
      NoteCard(title="Hello", unread=true)
      NoteCard(title="Second", unread=false)
      button "Save" press=saveNote("n1", true)

component NoteCard
  props
    title: string
    unread: bool
  view
    column background-color="ink"
      text title color="brand"
      if unread
        text "Unread"
"##,
    )
    .unwrap();
    let plan2 = contract::compile_path(&contract_path).unwrap();
    let m = EnvelopeManifest::from_plan(&plan2);
    assert!(m.forma_tokens.contains(&"brand".to_string()));
    assert!(m.forma_tokens.contains(&"ink".to_string()));
    assert!(m.server_actions.contains(&"saveNote".to_string()));
    assert_eq!(
        m.server_action_params.get("saveNote"),
        Some(&vec![
            ("noteId".to_string(), "string".to_string()),
            ("pinned".to_string(), "bool".to_string()),
        ])
    );
    let card = m
        .components
        .iter()
        .find(|c| c.name == "NoteCard")
        .expect("NoteCard component extracted from plan");
    assert_eq!(
        card.props,
        vec![
            ("title".to_string(), "string".to_string()),
            ("unread".to_string(), "bool".to_string()),
        ]
    );

    let compiled = compile_demo_screen("overview", 1, 0, false);
    let ts = m.generate_typescript_sdk_with_slots(Some(&compiled.slots));
    assert!(ts.contains("export interface StylePreset {"));
    assert!(ts.contains("export type ServerActionName = \"saveNote\";"));
    assert!(ts.contains("\"saveNote\": { noteId: string; pinned: boolean };"));
    assert!(ts.contains("export type SlotName ="));
    assert!(ts.contains("export function islandNoteCard("));
}

#[test]
fn contract_plan_lowers_directly_to_screen_template_slots_and_manifest() {
    use exact_sdui_host::WidgetHost;
    use exact_sdui_server::compile_plan_to_screen;

    let tmp = tempfile::tempdir().unwrap();
    let contract_path = tmp.path().join("dashboard.contract");
    std::fs::write(
        &contract_path,
        r##"theme
  surface = "#ffffff"
  accent = "#2563eb"

component LiveDashboard
  state summary: string = "Initial summary"
  state clicks: number = 0
  action refreshFeed
    clicks = clicks + 1
  view
    column gap=12 padding=16
      text "Server-Driven Dashboard" font-size=24
      text summary
      NoteBadge()
      NoteBadge()
      button "Refresh" press=refreshFeed

component NoteBadge
  view
    column background-color="surface"
      text "Pinned badge" color="accent"
"##,
    )
    .unwrap();

    let plan = contract::compile_path(&contract_path).unwrap();
    let bundle = compile_plan_to_screen(&plan, "live-dashboard", "Dashboard", 1).unwrap();

    // 1. Named slots extracted automatically from `.contract` `test-id` / dynamic bindings.
    assert!(
        bundle.screen.slots.contains_key("summary"),
        "expected 'summary' slot in {:?}",
        bundle.screen.slots
    );
    assert!(bundle
        .manifest
        .server_actions
        .contains(&"refreshFeed".to_string()));
    assert!(bundle
        .manifest
        .components
        .iter()
        .any(|c| c.name == "NoteBadge"));

    // 2. Generated Rust slot constants + TypeScript SDK stay single-source from the .contract Plan.
    let rust_consts = bundle.rust_slot_constants();
    assert!(rust_consts.contains("SLOT_SUMMARY"));
    let ts_sdk = bundle.typescript_sdk();
    assert!(ts_sdk.contains("export type SlotName ="));
    assert!(ts_sdk.contains("\"summary\""));
    assert!(ts_sdk.contains("export type ServerActionName = \"refreshFeed\";"));
    assert!(ts_sdk.contains("export function islandNoteBadge("));

    // 3. Deliver compiled stream to a real `RemoteRegion` and verify sparse `ScreenSession::diff`!
    let mut host = WidgetHost::new(4200);
    let mut remote = RemoteRegion::new(
        SubArenaId(1),
        bundle.manifest.envelope_digest(),
        ["NoteBadge".to_string()],
        ["refreshFeed".to_string()],
    );
    let mounted = remote
        .feed_stream_bytes(
            &mut host.session,
            &mut host.arenas,
            1,
            &bundle.screen.stream_bytes,
        )
        .unwrap();
    assert!(mounted.contains(&"Server-Driven Dashboard".to_string()));
    assert!(mounted.contains(&"Refresh".to_string()));

    let mut session = bundle.session();
    let delta = session
        .diff(&[("summary", ScalarValue::Str("Live revision v2".into()))])
        .unwrap()
        .expect("changed slot produces sparse SlotDelta");
    let updated = remote
        .feed_stream_bytes(
            &mut host.session,
            &mut host.arenas,
            2,
            &bundle.screen.encode_delta_stream(&delta),
        )
        .unwrap();
    assert!(updated.contains(&"Live revision v2".to_string()));

    // 4. Seeded silent-loss refusals (`LLP 1222.000` D5):
    // 4a. Arg-bearing component use -> UNSUPPORTED_COMPONENT_ARGS
    let bad_args_path = tmp.path().join("bad_args.contract");
    std::fs::write(
        &bad_args_path,
        r##"component Root
  view
    column
      Badge(title="Alpha")
      Badge(title="Beta")

component Badge
  props
    title: string
  view
    text title
"##,
    )
    .unwrap();
    let bad_args_plan = contract::compile_path(&bad_args_path).unwrap();
    assert_eq!(
        compile_plan_to_screen(&bad_args_plan, "bad-args", "Bad", 1)
            .unwrap_err()
            .code,
        "UNSUPPORTED_COMPONENT_ARGS"
    );

    // 4b. Button without press action -> MISSING_BUTTON_ACTION
    let bad_btn_path = tmp.path().join("bad_btn.contract");
    std::fs::write(
        &bad_btn_path,
        r##"component Root
  view
    column
      button "No Handler"
"##,
    )
    .unwrap();
    let bad_btn_plan = contract::compile_path(&bad_btn_path).unwrap();
    assert_eq!(
        compile_plan_to_screen(&bad_btn_plan, "bad-btn", "Bad", 1)
            .unwrap_err()
            .code,
        "MISSING_BUTTON_ACTION"
    );

    // 4c. Conditional view arm -> UNSUPPORTED_CONDITIONAL_ARM
    let bad_cond_path = tmp.path().join("bad_cond.contract");
    std::fs::write(
        &bad_cond_path,
        r##"component Root
  state show: bool = true
  view
    column
      if show
        text "Conditional"
"##,
    )
    .unwrap();
    let bad_cond_plan = contract::compile_path(&bad_cond_path).unwrap();
    assert_eq!(
        compile_plan_to_screen(&bad_cond_plan, "bad-cond", "Bad", 1)
            .unwrap_err()
            .code,
        "UNSUPPORTED_CONDITIONAL_ARM"
    );

    // 4d. W1 Seed (LLP 1228.002 S0): a conditional arm nested INSIDE a `ComponentDef`
    // client island must be skipped cleanly as part of the island subtree rather than
    // misclassified as `UNSUPPORTED_CONDITIONAL_ARM`.
    use exact_plan::{
        asm::Asm, builder::PlanBuilder, ArgsRange, BindingKind, BindingsRow, ComponentUsesRow,
        DerivesRange, Opcode, RegionKind,
    };
    let mut b = PlanBuilder::new(0, 1);
    let mut unit = Asm::new();
    unit.simple(Opcode::Unit);
    let unit = b.code(unit);
    let mut t_code = Asm::new();
    t_code.bool(true);
    let t_code = b.code(t_code);
    let hello = b.str("Hello");
    let mut hello_code = Asm::new();
    hello_code.str(hello);
    let hello_code = b.code(hello_code);
    let hello_binding = BindingsRow {
        kind: BindingKind::Prop,
        id: exact_schema::PropId::Text as u16,
        expr: hello_code,
        written: true,
    };
    // Root view -> text("Hello") + ComponentUse(Island)
    let root_col = b.node(
        exact_schema::NodeType::View as u8,
        None,
        None,
        0,
        &[],
        &[],
        None,
    );
    let _root_txt = b.node(
        exact_schema::NodeType::Text as u8,
        Some(root_col),
        None,
        0,
        &[hello_binding],
        &[],
        None,
    );
    // ComponentDef("Island") owns top-level arm `def_arm`, containing an inner `When` region
    // whose own child arm `inner_arm` holds a Text node!
    let (_def_reg, def_arms) = b.region(RegionKind::When, None, None, 0, unit, unit, 2);
    let def_arm = def_arms[0];
    let def_id = b.component_def("Island", def_arm, DerivesRange { start: 0, len: 0 });
    let island_root = b.node(
        exact_schema::NodeType::View as u8,
        None,
        Some(def_arm),
        0,
        &[],
        &[],
        None,
    );
    let (_inner_reg, inner_arms) = b.region(
        RegionKind::When,
        Some(island_root),
        Some(def_arm),
        0,
        t_code,
        unit,
        2,
    );
    let _inner_txt = b.node(
        exact_schema::NodeType::Text as u8,
        None,
        Some(inner_arms[0]),
        0,
        &[hello_binding],
        &[],
        None,
    );
    let _use_id = b.component_use(def_id, Some(root_col), None, 1, &[]);
    let island_plan = b.finish().expect("valid island plan with nested When");
    let bundle = compile_plan_to_screen(&island_plan, "island-nested", "Island", 1)
        .expect("nested conditional inside ComponentDef must lower cleanly as a client island");
    assert_eq!(bundle.manifest.components.len(), 1);
    assert_eq!(bundle.manifest.components[0].name, "Island");
}

#[test]
fn seeded_vocab_single_source_diff_limits_retryable_done_and_strict_dry_run_hold() {
    // 1. Removed currency formats EUR / GBP are refused and NEVER suggested in repair hints.
    let mut c = JsonlCompiler::new();
    c.feed_line_checked("{\"op\":\"init\",\"id\":\"v\",\"title\":\"V\"}")
        .unwrap();
    for bad_fmt in ["EUR", "GBP", "EURx", "GBPx"] {
        let line = format!(
            "{{\"op\":\"node\",\"id\":\"n_{bad_fmt}\",\"parent\":\"root\",\"kind\":\"text\",\"fmt\":\"{bad_fmt}\"}}"
        );
        let err = c.feed_line_checked(&line).unwrap_err();
        assert_eq!(err.code, "UNKNOWN_FMT");
        if let Some(fix) = &err.fix {
            assert!(
                !fix.contains("'EUR'") && !fix.contains("'GBP'"),
                "removed format suggested for {bad_fmt}: {fix}"
            );
        }
    }

    // 2. Reserved unrendered node kinds return UNSUPPORTED_NODE_KIND.
    for reserved in ["select", "tabs", "table", "data-table", "each"] {
        let line = format!(
            "{{\"op\":\"node\",\"id\":\"r_{reserved}\",\"parent\":\"root\",\"kind\":\"{reserved}\"}}"
        );
        let err = c.feed_line_checked(&line).unwrap_err();
        assert_eq!(
            err.code, "UNSUPPORTED_NODE_KIND",
            "expected UNSUPPORTED_NODE_KIND for {reserved}, got {err:?}"
        );
    }

    // 3. ScreenSession::diff refuses > 64 patches and > 1,024 UTF-8 byte strings BEFORE mutating seq/state!
    let digest = demo_envelope_digest();
    let children: Vec<ScreenNode> = (0..70)
        .map(|i| ScreenNode::Text {
            slot: Some(format!("k{i}")),
            style: exact_sdui_server::StyleSpec::default(),
            text: format!("init-{i}"),
        })
        .collect();
    let compiled = ScreenTemplate::from_root(
        "lim",
        "Lim",
        digest,
        ScreenNode::Column {
            style: exact_sdui_server::StyleSpec::default(),
            children,
        },
    )
    .compile(1)
    .unwrap();
    let mut sess = ScreenSession::new(compiled);
    assert_eq!(sess.seq(), 0);

    let too_many_owned: Vec<(String, ScalarValue)> = (0..65)
        .map(|i| (format!("k{i}"), ScalarValue::Str(format!("v{i}"))))
        .collect();
    let too_many: Vec<(&str, ScalarValue)> = too_many_owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    assert_eq!(sess.diff(&too_many).unwrap_err().code, "TOO_MANY_PATCHES");
    assert_eq!(sess.seq(), 0, "failed >64 diff must not advance seq");

    let oversized = "€".repeat(342); // 1,026 UTF-8 bytes > 1,024
    assert!(oversized.len() > 1_024);
    assert_eq!(
        sess.diff(&[("k0", ScalarValue::Str(oversized))])
            .unwrap_err()
            .code,
        "STRING_TOO_LONG"
    );
    assert_eq!(
        sess.seq(),
        0,
        "failed oversized string diff must not advance seq"
    );

    // Subsequent valid diff succeeds cleanly at seq == 1!
    let valid_delta = sess
        .diff(&[("k0", ScalarValue::Str("clean-v1".into()))])
        .unwrap()
        .expect("valid delta emitted");
    assert!(!valid_delta.is_empty());
    assert_eq!(sess.seq(), 1);

    // 4. Retryable `done`: failing `done` (e.g., before `init`) must NOT wedge `compiler.done = true`.
    let mut retry_comp = JsonlCompiler::new();
    let early_err = retry_comp
        .feed_line_checked("{\"op\":\"done\"}")
        .unwrap_err();
    assert_eq!(early_err.code, "MISSING_INIT");
    retry_comp
        .feed_line_checked("{\"op\":\"init\",\"id\":\"r\",\"title\":\"Retry\"}")
        .unwrap();
    retry_comp
        .feed_line_checked("{\"op\":\"node\",\"id\":\"t\",\"parent\":\"root\",\"kind\":\"text\",\"text\":\"Recovered\"}")
        .unwrap();
    let recovered = retry_comp.feed_line_checked("{\"op\":\"done\"}").unwrap();
    assert_eq!(retry_comp.version(), 1);
    assert_eq!(recovered.len(), 2);

    // 5. dry_run_widget fails closed on text eval error (interpolation > 1,024 B) and respects parent->child `when` cascade!
    let big_str = "a".repeat(600);
    let eval_err_widget = format!(
        "{{\"op\":\"init\",\"id\":\"ovf\",\"title\":\"Ovf\"}}\n\
         {{\"op\":\"cell\",\"id\":\"s\",\"kind\":\"string\",\"value\":\"{big_str}\"}}\n\
         {{\"op\":\"node\",\"id\":\"t\",\"parent\":\"root\",\"kind\":\"text\",\"text\":\"{{s}}{{s}}\"}}\n\
         {{\"op\":\"done\"}}\n"
    );
    let ovf_rep = dry_run_widget(&eval_err_widget);
    assert!(
        !ovf_rep.ok,
        "dry_run_widget must fail closed on node text eval error (interp > 1,024 B)"
    );
    assert_eq!(ovf_rep.diagnostics[0].code, "EVAL_ERROR");

    let hidden_parent_widget = concat!(
        "{\"op\":\"init\",\"id\":\"vis\",\"title\":\"Vis\"}\n",
        "{\"op\":\"cell\",\"id\":\"show\",\"kind\":\"bool\",\"value\":false}\n",
        "{\"op\":\"node\",\"id\":\"box\",\"parent\":\"root\",\"kind\":\"column\",\"when\":\"show\"}\n",
        "{\"op\":\"node\",\"id\":\"child\",\"parent\":\"box\",\"kind\":\"text\",\"text\":\"ShouldBeHidden\"}\n",
        "{\"op\":\"node\",\"id\":\"visible\",\"parent\":\"root\",\"kind\":\"text\",\"text\":\"StillVisible\"}\n",
        "{\"op\":\"done\"}\n"
    );
    let vis_rep = dry_run_widget(hidden_parent_widget);
    assert!(vis_rep.ok, "diagnostics: {:?}", vis_rep.diagnostics);
    assert!(vis_rep.preview_texts.contains(&"StillVisible".to_string()));
    assert!(
        !vis_rep
            .preview_texts
            .contains(&"ShouldBeHidden".to_string()),
        "child of when=false parent must not appear in dry_run_widget preview_texts: {:?}",
        vis_rep.preview_texts
    );
}

#[test]
fn empirical_llm_regression_patterns_compile_and_repair_in_one_turn() {
    // Regression suite distilled from real LLM generations against widget_schema_card():
    // 1. Top-level container with id="root", parent="root" attaches children inside node 0 (not siblings).
    // 2. Top-level node `gap: "md"` shorthand maps cleanly alongside `style.gap`.
    // 3. Diagram compact string nodes + [from, to] tuple edges lower cleanly.
    // 4. Typed onPress.set with numeric JSON literals and expressions compiles cleanly.
    let empirical_widget = concat!(
        "{\"op\":\"init\",\"id\":\"order_status\",\"title\":\"Order Status\"}\n",
        "{\"op\":\"cell\",\"id\":\"stage\",\"kind\":\"number\",\"value\":0}\n",
        "{\"op\":\"cell\",\"id\":\"expedited\",\"kind\":\"bool\",\"value\":false}\n",
        "{\"op\":\"calc\",\"id\":\"cost\",\"expr\":\"expedited ? 25 : 10\"}\n",
        "{\"op\":\"node\",\"id\":\"root\",\"parent\":\"root\",\"kind\":\"column\",\"gap\":\"md\",\"style\":{\"surface\":\"card\",\"padding\":\"lg\"}}\n",
        "{\"op\":\"node\",\"id\":\"title\",\"parent\":\"root\",\"kind\":\"text\",\"text\":\"Order Fulfillment\",\"style\":{\"emphasis\":\"title\"}}\n",
        "{\"op\":\"node\",\"id\":\"flow\",\"parent\":\"root\",\"kind\":\"diagram\",\"diagramKind\":\"state\",\"nodes\":[\"Pending\",\"Paid\",\"Shipped\",\"Delivered\"],\"edges\":[[\"Pending\",\"Paid\"],[\"Paid\",\"Shipped\"],[\"Shipped\",\"Delivered\"]]}\n",
        "{\"op\":\"node\",\"id\":\"exp_sw\",\"parent\":\"root\",\"kind\":\"switch\",\"label\":\"Expedited\",\"cell\":\"expedited\"}\n",
        "{\"op\":\"node\",\"id\":\"adv_btn\",\"parent\":\"root\",\"kind\":\"button\",\"text\":\"Advance\",\"onPress\":{\"set\":{\"stage\":\"min(stage + 1, 3)\"}}}\n",
        "{\"op\":\"node\",\"id\":\"reset_btn\",\"parent\":\"root\",\"kind\":\"button\",\"text\":\"Reset\",\"onPress\":{\"set\":{\"stage\":0}}}\n",
        "{\"op\":\"node\",\"id\":\"cost_kpi\",\"parent\":\"root\",\"kind\":\"kpi\",\"label\":\"Shipping\",\"ref\":\"cost\",\"fmt\":\"USD\",\"style\":{\"emphasis\":\"metric\"}}\n",
        "{\"op\":\"done\"}\n"
    );
    let rep = dry_run_widget(empirical_widget);
    assert!(
        rep.ok,
        "empirical real-LLM patterns must pass dry_run_widget: {:?}",
        rep.diagnostics
    );
    assert_eq!(rep.node_count, 7);
    assert_eq!(rep.degraded_calcs, 0);
    assert!(rep.preview_texts.iter().any(|t| t.contains("$10.00")));

    // Verify children with parent="root" nested under node 0 (not u16::MAX siblings).
    let mut comp = JsonlCompiler::new();
    let mut frames = Vec::new();
    for line in empirical_widget.lines() {
        frames.extend(comp.feed_line_checked(line).unwrap());
    }
    let skel_bytes = &frames[frames.len() - 2].bytes;
    let mut budget = exact_engine_wire::DecodeBudget::sandboxed_widget().track();
    let exact_sdui_wire::Frame::Skeleton { nodes, .. } =
        exact_sdui_wire::decode_x3wd(skel_bytes, &mut budget).unwrap()
    else {
        panic!("expected Skeleton");
    };
    assert_eq!(nodes[0].parent, u16::MAX);
    assert_eq!(nodes[1].parent, 0);
    assert_eq!(nodes[6].parent, 0);

    // 5. Empirical table-column lookup in series formula produces exact 1-turn repair hint.
    let bad_series = concat!(
        "{\"op\":\"init\",\"id\":\"budget\",\"title\":\"Budget\"}\n",
        "{\"op\":\"table\",\"id\":\"budget_tbl\",\"cols\":[\"category\",\"amount\"]}\n",
        "{\"op\":\"row\",\"table\":\"budget_tbl\",\"vals\":[\"Rent\",1500]}\n",
        "{\"op\":\"row\",\"table\":\"budget_tbl\",\"vals\":[\"Food\",600]}\n",
        "{\"op\":\"series\",\"id\":\"exp\",\"var\":\"i\",\"from\":0,\"to\":1,\"max\":2,\"x\":\"i\",\"y\":\"amount\"}\n",
        "{\"op\":\"node\",\"id\":\"c\",\"parent\":\"root\",\"kind\":\"chart\",\"series\":\"exp\",\"mark\":\"bar\"}\n",
        "{\"op\":\"done\"}\n"
    );
    let rep_bad = dry_run_widget(bad_series);
    assert!(!rep_bad.ok);
    assert_eq!(
        rep_bad.diagnostics[0].fix.as_deref(),
        Some("did you mean 'budget_tbl[i].amount'?")
    );
    let repaired_series = bad_series.replace("\"y\":\"amount\"", "\"y\":\"budget_tbl[i].amount\"");
    let rep_fixed = dry_run_widget(&repaired_series);
    assert!(
        rep_fixed.ok,
        "repaired series widget must pass dry_run_widget: {:?}",
        rep_fixed.diagnostics
    );

    // 6. Seeded JSONL series max=65537 must refuse with BUDGET_EXCEEDED (never wrap via `as u16` to 1).
    let huge_max_series = concat!(
        "{\"op\":\"init\",\"id\":\"smax\",\"title\":\"SeriesMax\"}\n",
        "{\"op\":\"series\",\"id\":\"s\",\"var\":\"i\",\"from\":0,\"to\":10,\"max\":65537,\"x\":\"i\",\"y\":\"i\"}\n",
        "{\"op\":\"done\"}\n"
    );
    let rep_huge = dry_run_widget(huge_max_series);
    assert!(!rep_huge.ok);
    assert_eq!(rep_huge.diagnostics[0].code, "BUDGET_EXCEEDED");

    // 7. Seeded ScreenBuilder::column(0) self-parenting must be refused by try_encode_skeleton!
    let mut bad_sb = exact_sdui_server::ScreenBuilder::new("cyc", "Cycle", 1);
    let _ = bad_sb.column(0);
    assert_eq!(
        bad_sb.try_encode_skeleton(1).unwrap_err(),
        exact_sdui_wire::WireError::CyclicParent
    );

    // 8. Seeded Contract compound text expression must be refused with UNSUPPORTED_TEXT_EXPR!
    let tmp_expr = tempfile::tempdir().unwrap();
    let compound_path = tmp_expr.path().join("compound.contract");
    std::fs::write(
        &compound_path,
        r##"component CompoundText
  state a: string = "hi"
  state b: string = "there"
  view
    column
      text a + " " + b
"##,
    )
    .unwrap();
    let compound_plan = contract::compile_path(&compound_path).unwrap();
    let err =
        exact_sdui_server::compile_plan_to_screen(&compound_plan, "cmp", "Cmp", 1).unwrap_err();
    assert_eq!(err.code, "UNSUPPORTED_TEXT_EXPR");
}

#[test]
fn pic_transitive_sdui_exports_closure_hash_and_component_frames_fence() {
    use exact_plan::asm::Asm;
    use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport, SduiExportSpec};
    use exact_plan::{
        ArgsRange, ArmsRow, BindingKind, BindingsRange, BindingsRow, ComponentDefsId,
        ComponentEventBindingsRange, ComponentUsesRow, DeriveKind, DerivesRow, HandlersRange,
        ImportKind, NodesRow, Opcode, Plan, RegionKind, RegionsId, RegionsRow, SlotFillsRange,
        StrId, TypeKind, TypesId, TypesRow, ViewKind, ViewRow,
    };
    use exact_sdui_server::{compile_plan_to_screen, ClientCapabilities, EnvelopeManifest};

    let build_pic_island = |private_text: &str, export_target: bool| -> Plan {
        let mut base = Plan::default();
        base.seed_generic_stacks();
        base.strings.push("");
        let s_priv = StrId(base.strings.len() as u32);
        base.strings.push(private_text);
        let s_title = StrId(base.strings.len() as u32);
        base.strings.push("title");
        base.types.push(TypesRow {
            kind: TypeKind::String,
            elem: None,
            fields: Default::default(),
            name: StrId(0),
        });

        let mut root = PicDefArtifact::default();
        root.nodes.push(NodesRow {
            node_type: exact_schema::NodeType::View as u8,
            bindings: BindingsRange { start: 0, len: 0 },
            handlers: HandlersRange { start: 0, len: 0 },
            surface: None,
        });
        root.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(1),
            args: ArgsRange { start: 0, len: 0 },
            anchor_id: 1,
            capture_layout: ArgsRange { start: 0, len: 0 },
            event_bindings: ComponentEventBindingsRange { start: 0, len: 0 },
            slot_fills: SlotFillsRange { start: 0, len: 0 },
        });
        root.view = vec![
            ViewRow {
                kind: ViewKind::Node,
                payload: 0,
                subtree_end: 2,
            },
            ViewRow {
                kind: ViewKind::ComponentUse,
                payload: 0,
                subtree_end: 2,
            },
        ];

        // Def 1 (exported SDUI island "OrderCard", zero-arg root island) contains a `When` arm
        // mounting private Def 2!
        let mut exported_def = PicDefArtifact {
            exported: export_target,
            sdui_export: export_target.then(|| SduiExportSpec {
                name: "OrderCard".into(),
                prop_names: vec![],
                action_names: vec!["confirmOrder".into()],
            }),
            ..Default::default()
        };
        exported_def.imports.push(PicImport {
            kind: ImportKind::Def,
            canonical_key: "def:2".into(),
            global_target: 2,
        });
        exported_def.canonicalize_imports();
        let unit_c = {
            let mut a = Asm::new();
            a.op(Opcode::Unit, &[]);
            exported_def.push_code(a)
        };
        let true_c = {
            let mut a = Asm::new();
            a.bool(true);
            exported_def.push_code(a)
        };
        exported_def.regions.push(RegionsRow {
            kind: RegionKind::When,
            subject: true_c,
            key: unit_c,
        });
        exported_def.arms.push(ArmsRow {
            region: RegionsId(0),
        });
        exported_def.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(0),
            args: ArgsRange { start: 0, len: 0 },
            anchor_id: 7,
            capture_layout: ArgsRange { start: 0, len: 0 },
            event_bindings: ComponentEventBindingsRange { start: 0, len: 0 },
            slot_fills: SlotFillsRange { start: 0, len: 0 },
        });
        exported_def.view = vec![
            ViewRow {
                kind: ViewKind::Region,
                payload: 0,
                subtree_end: 3,
            },
            ViewRow {
                kind: ViewKind::Arm,
                payload: 0,
                subtree_end: 3,
            },
            ViewRow {
                kind: ViewKind::ComponentUse,
                payload: 0,
                subtree_end: 3,
            },
        ];

        // Def 2 (PRIVATE nested child — NOT exported).
        let mut private_def = PicDefArtifact::default();
        private_def.imports.push(PicImport {
            kind: ImportKind::Str,
            canonical_key: format!("str:{private_text}"),
            global_target: s_priv.0,
        });
        let text_c = {
            let mut a = Asm::new();
            a.str(StrId(0));
            private_def.push_code(a)
        };
        private_def.bindings.push(BindingsRow {
            kind: BindingKind::Prop,
            id: exact_schema::PropId::Text as u16,
            expr: text_c,
            written: false,
        });
        private_def.nodes.push(NodesRow {
            node_type: exact_schema::NodeType::Text as u8,
            bindings: BindingsRange { start: 0, len: 1 },
            handlers: HandlersRange { start: 0, len: 0 },
            surface: None,
        });
        private_def.view = vec![ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 1,
        }];

        // Def 3 (exported SDUI component "ProfileBadge" with explicit `sdui_exports.prop_names`).
        let mut badge_def = PicDefArtifact {
            exported: true,
            sdui_export: Some(SduiExportSpec {
                name: "ProfileBadge".into(),
                prop_names: vec!["title".into()],
                action_names: vec![],
            }),
            ..Default::default()
        };
        badge_def.imports.push(PicImport {
            kind: ImportKind::Str,
            canonical_key: "str:title".into(),
            global_target: s_title.0,
        });
        badge_def.imports.push(PicImport {
            kind: ImportKind::Type,
            canonical_key: "ty:str".into(),
            global_target: 0,
        });
        badge_def.canonicalize_imports();
        let b_unit = {
            let mut a = Asm::new();
            a.op(Opcode::Unit, &[]);
            badge_def.push_code(a)
        };
        badge_def.derives.push(DerivesRow {
            name: StrId(0),
            ty: TypesId(0),
            body: b_unit,
            owner: None,
            unsettled: true,
            kind: DeriveKind::Prop,
        });
        badge_def.props_end = 1;
        badge_def.contexts_end = 1;
        badge_def.slot_params_end = 1;
        badge_def.ordinary_derives_end = 1;
        badge_def.nodes.push(NodesRow {
            node_type: exact_schema::NodeType::View as u8,
            bindings: BindingsRange { start: 0, len: 0 },
            handlers: HandlersRange { start: 0, len: 0 },
            surface: None,
        });
        badge_def.view = vec![ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 1,
        }];

        link_pic_plan(base, root, vec![exported_def, private_def, badge_def])
            .expect("link PIC island plan")
    };

    let plan_v1 = build_pic_island("private badge v1", true);
    let plan_v2 = build_pic_island("private badge v2", true);

    let bundle_v1 = compile_plan_to_screen(&plan_v1, "orders", "Orders", 1)
        .expect("exported PIC island with nested private child under When must compile");
    assert_eq!(bundle_v1.manifest.components.len(), 2);
    let order_card = bundle_v1
        .manifest
        .components
        .iter()
        .find(|c| c.name == "OrderCard")
        .expect("OrderCard exported");
    let badge = bundle_v1
        .manifest
        .components
        .iter()
        .find(|c| c.name == "ProfileBadge")
        .expect("ProfileBadge exported");
    assert_eq!(
        badge.props,
        vec![("title".to_string(), "string".to_string())],
        "explicit sdui_exports.prop_names resolves prop names without prefix stripping"
    );
    assert!(bundle_v1
        .manifest
        .server_actions
        .contains(&"OrderCard.confirmOrder".to_string()));
    assert!(
        bundle_v1.requires_component_frames,
        "nested PIC island must mark requires_component_frames"
    );

    bundle_v1
        .admit_client(ClientCapabilities::from_header("X3RS, COMPONENT_FRAMES"))
        .expect("client advertising COMPONENT_FRAMES must be admitted");
    let fence_err = bundle_v1
        .admit_client(ClientCapabilities::from_header("X3RS"))
        .unwrap_err();
    assert_eq!(fence_err.code, "MISSING_COMPONENT_FRAMES");

    let manifest_v2 = EnvelopeManifest::from_plan(&plan_v2);
    assert_eq!(manifest_v2.components.len(), 2);
    let order_card_v2 = manifest_v2
        .components
        .iter()
        .find(|c| c.name == "OrderCard")
        .expect("OrderCard v2");
    assert_ne!(
        order_card.schema_hash, order_card_v2.schema_hash,
        "private nested child edit must change transitive closure schema_hash"
    );
    assert_ne!(
        bundle_v1.manifest.envelope_digest(),
        manifest_v2.envelope_digest()
    );

    let plan_private = build_pic_island("hidden", false);
    let priv_err = compile_plan_to_screen(&plan_private, "orders", "Orders", 1).unwrap_err();
    assert_eq!(priv_err.code, "UNSUPPORTED_PRIVATE_COMPONENT");
}
