//! W1 seeded-failure tests for LLP 1217.003 on `engine/core`:
//! - RTL logical box properties (`padding-inline-*`, `margin-inline-*`, `inset-inline-*`, `inset-block-*`)
//!   inside `ComputedStyle <= 384 B`
//! - Forma admission of `light-dark(...)`, `Length`, `Number`, `rem` `Type`, `Family`, and `BoxShadow`
//!   with zero `theme.contextual` or `Unit::Rem` refusal.

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn as Column;
use exact_engine_api::{Answered, Engine, Metrics, Question, StyledPlatform, Viewport};
use exact_plan::Plan;

struct Measured;
impl StyledPlatform for Measured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        let lines = n.max(1).div_ceil(wrap);
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * lines as f32,
            size * 0.8,
        )
    }
}

fn compile_with_forma(contract_src: &str, forma_src: &str) -> Plan {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.contract");
    std::fs::write(&app, contract_src).unwrap();
    std::fs::write(dir.path().join("app.forma"), forma_src).unwrap();
    let plan = contract::compile_path(&app).expect("contract+forma must compile");
    Plan::decode(&plan.encode()).unwrap()
}

fn inputs(font: f32) -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font,
        },
        platform: Box::new(Measured),
        column: Column::Web,
    }
}

fn find_node(engine: &mut CoreEngine, tid: &str) -> u32 {
    match engine
        .sync(Question::Find {
            test_id: tid.into(),
        })
        .unwrap()
    {
        Answered::Node(Some(n)) => n,
        other => panic!("missing testId {tid}: {other:?}"),
    }
}

#[test]
fn seeded_engine_core_rtl_logical_box_and_size_cap() {
    assert!(
        std::mem::size_of::<exact_core::style_ir::ComputedStyle>() <= 384,
        "ComputedStyle must stay <= 384 B"
    );

    let src = r#"
app RtlBox
  view
    column(width=200)
      view(direction="ltr", width=200, padding-inline="8px 32px", testId="ltr-box")
        view(width=40, height=20, margin-inline-start=10, testId="ltr-child")
      view(direction="rtl", width=200, padding-inline="8px 32px", testId="rtl-box")
        view(width=40, height=20, margin-inline-start=10, testId="rtl-child")
"#;
    let plan = Plan::decode(&contract::compile(src).expect("must compile").encode()).unwrap();
    let mut engine = CoreEngine::new(&plan, 1, inputs(16.0))
        .expect("engine/core must admit logical box properties");
    engine.open("/").unwrap();
    let rev = engine.take_revision().unwrap().unwrap();

    let mut snap = exact_scene::Snapshot::default();
    snap.apply(&rev).unwrap();
    let ltr_id = find_node(&mut engine, "ltr-child");
    let rtl_id = find_node(&mut engine, "rtl-child");
    let (ltr_x, _, _, _) = snap.window_frame(ltr_id).expect("ltr-child frame");
    let (rtl_x, _, _, _) = snap.window_frame(rtl_id).expect("rtl-child frame");
    // In LTR (content-box width=200 + pad 8 + 32 = 240): padding-left=8 + margin-left=10 -> x=18.
    // In RTL (total width=240): padding-right=8, padding-left=32, margin-right=10, child width=40
    // -> right-aligned child starts at 240 - 8 - 10 - 40 = 182.
    assert!(
        (ltr_x - 18.0).abs() < 0.5,
        "expected LTR child x ≈ 18.0 (pad-start 8 + margin-start 10), got {ltr_x}"
    );
    assert!(
        (rtl_x - 182.0).abs() < 0.5,
        "expected RTL child x ≈ 182.0 (240 - pad-start 8 - margin-start 10 - width 40), got {rtl_x}"
    );
}

#[test]
fn seeded_engine_core_forma_rem_light_dark_and_tokens() {
    let forma = r##"forma shopmini

theme
  ink = light-dark(#1C1B19, #F5F2EC)
  surface = #FFFFFF  scheme=fixed
  line = #E6E1D9  scheme=fixed
  space.page = 16px
  radius.card = 12px
  type.cardTitle = 600 0.875rem/1.3
  elev.card: box-shadow = 0px 2px 8px #00000014
"##;
    let src = r#"
app TokenCore
  view
    column(
      padding-inline="var(--space.page)",
      background-color="var(--surface)",
      color="var(--ink)",
    )
      view(
        border-radius="var(--radius.card)",
        border="1px solid var(--line)",
        box-shadow="var(--elev.card)",
        padding=12,
      )
        text("Card", font="var(--type.cardTitle)", color="var(--ink)", testId="card-title")
"#;
    let plan = compile_with_forma(src, forma);
    let mut engine = CoreEngine::new(&plan, 2, inputs(16.0)).expect(
        "engine/core must admit minimal app.forma with Length, rem Type, BoxShadow, and light-dark",
    );
    engine.open("/").unwrap();
    let rev = engine.take_revision().unwrap().unwrap();
    let mut snap = exact_scene::Snapshot::default();
    snap.apply(&rev).unwrap();
    let title_id = find_node(&mut engine, "card-title");
    let (_, _, _, h) = snap.window_frame(title_id).expect("card-title frame");
    assert!(h > 0.0, "rem Type text must lay out with positive height");

    // Verify `apps/shop` (with its minimal `app.forma`, `rem` typography, and logical box
    // shorthands) produces zero `theme.contextual` and zero `Unit::Rem` / logical-box refusals
    // when checked against `CoreEngine::new`.
    let shop =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/shop/app.contract");
    let shop_plan = contract::compile_path(&shop).expect("apps/shop compiles");
    if let Err(err) = CoreEngine::new(&shop_plan, 2, inputs(16.0)) {
        let msg = format!("{err:?}");
        assert!(
            !msg.contains("theme.contextual")
                && !msg.contains("padding_inline")
                && !msg.contains("margin_inline")
                && !msg.contains("Unit::Rem"),
            "apps/shop must have zero theme/rem/logical-box core admission refusals, got: {msg}"
        );
    }
}
