use exact_schema::{ControlKind, NodeType, Paragraph, TextStyle};

/// What a product writes out instead of linking matches `exact_schema`'s initial values.
#[test]
fn the_written_initial_values_are_the_kernels() {
    let base = super::viewport::measure_style();
    assert_eq!(base, TextStyle::initial());
    assert_eq!(
        super::viewport::measure_paragraph(base),
        Paragraph::initial(base)
    );
    assert_eq!(
        Some(super::publication::UNNAMED_CONTROL),
        ControlKind::from_parts(NodeType::Control, None, None, false).map(Into::into)
    );
}

/// Each written value is compared: changed, it is not the initial value.
#[test]
fn a_changed_initial_value_is_refused() {
    let kernel = TextStyle::initial();
    let mut base = super::viewport::measure_style();
    base.font_stretch += 1.;
    assert_ne!(base, kernel);
    let mut plain = super::viewport::measure_paragraph(kernel);
    plain.line_clamp += 1;
    assert_ne!(plain, Paragraph::initial(kernel));
}

#[test]
fn engine_retire_step_releases_open_session_incrementally() {
    use exact_engine_api::{Deadlines, Engine, Metrics, StyledPlatform, Verdict, Viewport};
    struct Fixed;
    impl StyledPlatform for Fixed {
        fn measure(&self, _r: &exact_scene::text::Measurement<'_>) -> Metrics {
            Metrics {
                width: 40.,
                height: 16.,
                baseline: 12.,
            }
        }
    }
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let plan = exact_plan::Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap();
    let mut engine = super::CoreEngine::new(
        &plan,
        1,
        super::HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 16.,
            },
            platform: Box::new(Fixed),
            column: exact_core_plan::StyleColumn::Web,
        },
    )
    .unwrap();
    assert_eq!(engine.live_clock(Box::new(|| 100.)), Verdict::Accepted);
    engine.open("/").unwrap();
    assert!(engine.session.is_some());
    let mut steps = 0usize;
    while !engine.retire_step() {
        steps += 1;
        assert!(steps < 10_000);
    }
    assert!(engine.session.is_none());
    assert!(engine.closed.is_none());
    assert!(engine.retire_step());
    assert_eq!(engine.live_clock(Box::new(|| 200.)), Verdict::Ended);
}
