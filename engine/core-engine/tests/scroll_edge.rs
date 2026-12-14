#![cfg(exact_native)]
//! End-to-end CoreEngine regression tests for iOS 26 `UIScrollView` scroll-edge effects
//! (`Table::ScrollEdge`, `StyleId::ScrollEdgeEffect`, `LLP 1172.002` E7, `P9` opt-in).

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::{
    paint::PaintOp,
    vocab::{ScrollEdgeEffect, StyleId},
    Declaration, StyleColumn,
};
use exact_engine_api::{Answered, Engine, Event, Question, StyledPlatform, Verdict, Viewport};
use exact_plan::{BindingKind, BindingsRow, Code, Value};
use exact_scene::{Acknowledgement, Metrics, Revision, ScrollEdge, Snapshot, Table};

struct FixedMeasure;
impl StyledPlatform for FixedMeasure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Metrics::new((text.len() as f32 * 8.0).max(8.0), 20.0, 15.0)
    }
}

fn boot(src: &str) -> (CoreEngine, Snapshot) {
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}\n{src}"));
    let admission = exact_core_link::admit(&plan).expect("admit plan");
    assert!(
        admission.missing.is_empty(),
        "missing admission items: {:?}",
        admission.missing
    );
    let host = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Ios,
    };
    let mut engine = CoreEngine::new(plan, 1, host).expect("core engine");
    let mut snapshot = Snapshot::default();
    assert_eq!(engine.open("/").expect("open"), "/");
    apply_next(&mut engine, &mut snapshot);
    (engine, snapshot)
}

fn apply_next(engine: &mut CoreEngine, snapshot: &mut Snapshot) -> Option<Revision> {
    let rev = engine.take_revision().expect("take_revision")?;
    snapshot.apply(&rev).expect("apply revision");
    assert_eq!(
        engine.acknowledge(Acknowledgement {
            session: rev.header.session,
            generation: rev.header.generation,
            revision: rev.header.revision,
        }),
        Verdict::Accepted
    );
    Some(rev)
}

fn node_id(engine: &mut CoreEngine, test_id: &str) -> u32 {
    let Ok(Answered::Node(Some(id))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("missing node with testId `{test_id}`");
    };
    id
}

fn scroll_edge(engine: &mut CoreEngine, snapshot: &Snapshot, test_id: &str) -> Option<ScrollEdge> {
    let id = node_id(engine, test_id);
    snapshot.row::<ScrollEdge>(id).map(|(row, _)| *row)
}

fn press(engine: &mut CoreEngine, test_id: &str) {
    let id = node_id(engine, test_id);
    assert_eq!(engine.post(Event::Press { node: id }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
}

#[test]
fn static_scroll_edge_effects_and_non_scroll_filtering() {
    let src = r#"component App
  view
    column
      scroll height=80 testId="s-plain"
        text "Plain"
      scroll height=80 testId="s-auto" -exact-scroll-edge-effect="automatic"
        text "Auto"
      scroll height=80 testId="s-unset" -exact-scroll-edge-effect="unset"
        text "Unset"
      scroll height=80 testId="s-soft" -exact-scroll-edge-effect="soft"
        text "Soft"
      scroll height=80 testId="s-hard" -exact-scroll-edge-effect="hard"
        text "Hard"
      scroll height=80 testId="s-none" -exact-scroll-edge-effect="none"
        text "None"
      box testId="b-ignored" -exact-scroll-edge-effect="hard"
        text "Non-scroll box"
"#;
    let (mut engine, snap) = boot(src);

    assert_eq!(scroll_edge(&mut engine, &snap, "s-plain"), None);
    assert_eq!(scroll_edge(&mut engine, &snap, "s-auto"), None);
    assert_eq!(scroll_edge(&mut engine, &snap, "s-unset"), None);
    assert_eq!(
        scroll_edge(&mut engine, &snap, "b-ignored"),
        None,
        "non-scroll views must never emit Table::ScrollEdge"
    );

    assert_eq!(
        scroll_edge(&mut engine, &snap, "s-soft").map(|r| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );
    assert_eq!(
        scroll_edge(&mut engine, &snap, "s-hard").map(|r| r.effect),
        Some(ScrollEdgeEffect::Hard as u32)
    );
    assert_eq!(
        scroll_edge(&mut engine, &snap, "s-none").map(|r| r.effect),
        Some(ScrollEdgeEffect::None as u32)
    );
}

#[test]
fn dynamic_ternary_and_class_scroll_edge_switching_upserts_and_removes() {
    let src = r#"style Auto
  -exact-scroll-edge-effect="automatic"
style Soft
  -exact-scroll-edge-effect="soft"
style Hard
  -exact-scroll-edge-effect="hard"

component App
  state mode = 0
  state useHard = false
  state useSoft = true
  action nextMode
    mode = mode == 0 ? 1 : mode == 1 ? 2 : mode == 2 ? 3 : 0
  action toggleHard
    useHard = !useHard
  action toggleSoft
    useSoft = !useSoft
  view
    column
      scroll height=200 testId="dyn-scroll" -exact-scroll-edge-effect=(mode == 1 ? "soft" : mode == 2 ? "hard" : mode == 3 ? "none" : "automatic")
        text "Dynamic"
      scroll height=200 testId="cls-scroll" class=(useHard ? Hard : Soft)
        text "Classed"
      scroll height=200 testId="cls-auto" class=(useSoft ? Soft : Auto)
        text "Classed Auto"
      button testId="btn-mode" press=nextMode
        text "Mode"
      button testId="btn-cls" press=toggleHard
        text "Class"
      button testId="btn-auto" press=toggleSoft
        text "Auto"
"#;
    let (mut engine, mut snap) = boot(src);

    let dyn_id = node_id(&mut engine, "dyn-scroll");
    let cls_id = node_id(&mut engine, "cls-scroll");
    let cls_auto_id = node_id(&mut engine, "cls-auto");
    assert_eq!(snap.row::<ScrollEdge>(dyn_id), None);
    assert_eq!(
        snap.row::<ScrollEdge>(cls_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );
    assert_eq!(
        snap.row::<ScrollEdge>(cls_auto_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );

    // mode 0 -> 1: soft
    press(&mut engine, "btn-mode");
    let rev1 = apply_next(&mut engine, &mut snap).expect("rev1");
    assert_eq!(rev1.header.whole, 0, "incremental delta");
    assert_eq!(
        snap.row::<ScrollEdge>(dyn_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );

    // mode 1 -> 2: hard
    press(&mut engine, "btn-mode");
    let rev2 = apply_next(&mut engine, &mut snap).expect("rev2");
    assert_eq!(rev2.header.whole, 0);
    assert_eq!(
        snap.row::<ScrollEdge>(dyn_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Hard as u32)
    );

    // mode 2 -> 3: none
    press(&mut engine, "btn-mode");
    let rev3 = apply_next(&mut engine, &mut snap).expect("rev3");
    assert_eq!(rev3.header.whole, 0);
    assert_eq!(
        snap.row::<ScrollEdge>(dyn_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::None as u32)
    );

    // mode 3 -> 0: automatic -> Table::ScrollEdge removal emitted
    press(&mut engine, "btn-mode");
    let rev4 = apply_next(&mut engine, &mut snap).expect("rev4");
    assert_eq!(rev4.header.whole, 0);
    assert!(
        rev4.removals
            .iter()
            .any(|r| r.table == Table::ScrollEdge as u32 && r.key == u64::from(dyn_id)),
        "returning to automatic must remove Table::ScrollEdge row"
    );
    assert_eq!(snap.row::<ScrollEdge>(dyn_id), None);

    // class switching: Soft -> Hard -> Soft
    press(&mut engine, "btn-cls");
    apply_next(&mut engine, &mut snap).expect("rev5");
    assert_eq!(
        snap.row::<ScrollEdge>(cls_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Hard as u32)
    );

    press(&mut engine, "btn-cls");
    apply_next(&mut engine, &mut snap).expect("rev6");
    assert_eq!(
        snap.row::<ScrollEdge>(cls_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );

    // class switching: Soft -> Auto (removes row) -> Soft
    press(&mut engine, "btn-auto");
    let rev7 = apply_next(&mut engine, &mut snap).expect("rev7");
    assert!(rev7
        .removals
        .iter()
        .any(|r| r.table == Table::ScrollEdge as u32 && r.key == u64::from(cls_auto_id)));
    assert_eq!(snap.row::<ScrollEdge>(cls_auto_id), None);

    press(&mut engine, "btn-auto");
    apply_next(&mut engine, &mut snap).expect("rev8");
    assert_eq!(
        snap.row::<ScrollEdge>(cls_auto_id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );
}

#[test]
fn open_scroll_edge_binding_parses_schema_enum_and_fails_closed_on_invalid_values() {
    // 1. Contract lowering refuses invalid literal / ternary values from schema.json directly.
    assert!(
        contract::compile(
            r#"component App
  state bad = false
  action flip
    bad = !bad
  view
    scroll height=200 -exact-scroll-edge-effect=(bad ? "blur" : "soft")
      button press=flip
        text "Flip"
"#,
        )
        .is_err(),
        "contract::compile must refuse invalid -exact-scroll-edge-effect ternary literal"
    );

    // 2. Admission refuses a closed-domain state slot that can take an invalid string.
    let bad_closed = contract::compile(
        r#"component App
  state eff = "soft"
  action breakIt
    eff = "blur"
  view
    scroll height=200 -exact-scroll-edge-effect=eff
      button press=breakIt
        text "Break"
"#,
    )
    .expect("compile closed state plan");
    let bad_admit = exact_core_link::admit(&bad_closed).expect("admit check");
    assert!(
        !bad_admit.missing.is_empty(),
        "closed-domain invalid -exact-scroll-edge-effect state must be refused at admission"
    );

    // 2. Open dynamic expression (string concatenation) uses DynamicChoice + parse_scalar_open.
    let src = r#"component App
  state eff = "automatic"
  state suffix = ""
  action toSoft
    eff = "soft"
  action toNone
    eff = "none"
  action toUnset
    eff = "unset"
  action toInvalid
    suffix = "bad"
  view
    column
      scroll height=200 testId="open-scroll" -exact-scroll-edge-effect=`${eff}${suffix}`
        text "Open"
      button testId="btn-soft" press=toSoft
        text "Soft"
      button testId="btn-none" press=toNone
        text "None"
      button testId="btn-unset" press=toUnset
        text "Unset"
      button testId="btn-bad" press=toInvalid
        text "Bad"
"#;
    let plan = contract::compile(src).expect("compile open scroll-edge plan");
    let binding = BindingsRow {
        kind: BindingKind::Style,
        id: StyleId::ScrollEdgeEffect as u16,
        expr: Code { offset: 0, len: 0 },
        written: true,
    };

    // Pin schema ordinals relied on by Apple `ScrollEdgeHost.swift`.
    assert_eq!(ScrollEdgeEffect::Automatic as u32, 0);
    assert_eq!(ScrollEdgeEffect::Soft as u32, 1);
    assert_eq!(ScrollEdgeEffect::Hard as u32, 2);
    assert_eq!(ScrollEdgeEffect::None as u32, 3);

    let hidden_binding = BindingsRow {
        id: StyleId::ScrollEdgeEffectHidden as u16,
        ..binding.clone()
    };
    for (word, expected) in [("top", 1), ("end left", 40), ("none", 0)] {
        assert_eq!(
            exact_core_plan::parse_scalar_open(&plan, &hidden_binding, &Value::str(word)),
            Some(Declaration::Paint(PaintOp::scroll_edge_hidden(expected))),
        );
    }
    for word in ["left left", "top none", "unknown"] {
        assert_eq!(
            exact_core_plan::parse_scalar_open(&plan, &hidden_binding, &Value::str(word)),
            None
        );
    }

    // Direct `parse_scalar_open` contract: use the same grammar as a literal.
    for (word, expected) in [
        ("automatic", ScrollEdgeEffect::Automatic as u32),
        ("soft", ScrollEdgeEffect::Soft as u32),
        (" soft ", ScrollEdgeEffect::Soft as u32),
        ("top soft", 4),
        ("bottom hard, end soft", 1152),
        ("hard", ScrollEdgeEffect::Hard as u32),
        ("none", ScrollEdgeEffect::None as u32),
    ] {
        assert_eq!(
            exact_core_plan::parse_scalar_open(&plan, &binding, &Value::str(word)),
            Some(Declaration::Paint(PaintOp::scroll_edge_effect(expected))),
            "expected valid enum word `{word}`"
        );
    }
    for clear in ["", "   ", "unset", "UNSET"] {
        assert_eq!(
            exact_core_plan::parse_scalar_open(&plan, &binding, &Value::str(clear)),
            Some(Declaration::Clear),
            "expected clear for `{clear}`"
        );
    }
    for bad in [
        Value::str("blur"),
        Value::str("initial"),
        Value::str("SOFT"),
        Value::str("top none"),
        Value::Number(1.0),
        Value::Bool(true),
    ] {
        assert_eq!(
            exact_core_plan::parse_scalar_open(&plan, &binding, &bad),
            None,
            "parse_scalar_open MUST fail closed on invalid value {bad:?}"
        );
    }

    // End-to-end CoreEngine open binding transitions and fail-closed invalid value refusal.
    let (mut engine, mut snap) = boot(src);
    let id = node_id(&mut engine, "open-scroll");
    assert_eq!(snap.row::<ScrollEdge>(id), None);

    press(&mut engine, "btn-soft");
    apply_next(&mut engine, &mut snap).expect("soft rev");
    assert_eq!(
        snap.row::<ScrollEdge>(id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::Soft as u32)
    );

    press(&mut engine, "btn-none");
    apply_next(&mut engine, &mut snap).expect("none rev");
    assert_eq!(
        snap.row::<ScrollEdge>(id).map(|(r, _)| r.effect),
        Some(ScrollEdgeEffect::None as u32)
    );

    press(&mut engine, "btn-unset");
    let rev_clear = apply_next(&mut engine, &mut snap).expect("unset rev");
    assert!(rev_clear
        .removals
        .iter()
        .any(|r| r.table == Table::ScrollEdge as u32 && r.key == u64::from(id)));
    assert_eq!(snap.row::<ScrollEdge>(id), None);

    let bad_btn = node_id(&mut engine, "btn-bad");
    assert_eq!(engine.post(Event::Press { node: bad_btn }), Verdict::Queued);
    assert_eq!(
        engine.run(),
        Verdict::CommitRefused,
        "invalid runtime -exact-scroll-edge-effect string must fail closed"
    );
}

#[test]
fn edge_style_and_visibility_change_independently() {
    let src = r#"component App:
  state scrolled = false
  action toggle:
    scrolled = !scrolled
  view:
    column:
      button "Toggle" testId="switch" press=toggle
      scroll height=80 testId="list"
        -exact-scroll-edge-effect-style=(scrolled ? "left hard, bottom start soft" : "top right bottom left hard")
        -exact-scroll-edge-effect-hidden=(scrolled ? "none" : "top end")
        text "Content"
      scroll height=80 testId="hidden" -exact-scroll-edge-effect-hidden=(scrolled ? "none" : "bottom"):
        text "Second"
"#;
    let (mut engine, mut snapshot) = boot(src);
    for moved in [false, true, false] {
        let list = scroll_edge(&mut engine, &snapshot, "list").unwrap();
        let hidden = scroll_edge(&mut engine, &snapshot, "hidden").map(|r| r.hidden);
        assert_eq!(
            (list.effect, list.soft, list.hard, list.hidden),
            if moved { (0, 20, 8, 0) } else { (0, 0, 15, 33) }
        );
        assert_eq!(hidden, if moved { None } else { Some(4) });
        press(&mut engine, "switch");
        apply_next(&mut engine, &mut snapshot).unwrap();
    }
    let plan = contract::compile(src).unwrap();
    assert!(exact_core_link::plan_uses_scroll_edge(&plan));
    let product = exact_core_link::emit_uikit(&plan, false, false, true, true).unwrap();
    assert!(product.contains("scroll_edge_hidden(33)"));
    assert!(product.contains("scroll_edge_effect(3840)"));
}

#[test]
fn invalid_edge_sets_fail_at_the_declaration() {
    for declaration in [
        r#"-exact-scroll-edge-effect-style="top hard, top soft""#,
        r#"-exact-scroll-edge-effect-style="start automatic, left hard""#,
        r#"-exact-scroll-edge-effect-style="top bottom""#,
        r#"-exact-scroll-edge-effect-style="none hard""#,
        r#"-exact-scroll-edge-effect-hidden="top top""#,
        r#"-exact-scroll-edge-effect-hidden="none bottom""#,
    ] {
        let src =
            format!("component App:\n  view:\n    scroll height=180 {declaration}:\n      text \"Content\"\n");
        let err = contract::compile(&src).err().unwrap();
        assert_eq!(err.id, "lower-attr-value", "{declaration}: {err}");
    }
}
