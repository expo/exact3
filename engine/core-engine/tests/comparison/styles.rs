use super::*;

#[test]
fn inherited_font_weight_and_alignment_publish_on_boot() {
    for weight in [400, 500, 700] {
        let source = format!("component App\n  view\n    view text-align=\"center\" font-weight={weight}\n      text \"title\" testId=\"label\"\n");
        let plan = contract::compile(&source).unwrap();
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        for tables in [core.scene.tables(), interim.scene.tables()] {
            let style = tables.sides.typography.values().next().unwrap().0;
            assert_eq!((style.alignment, style.weight), (2, weight));
        }
    }
}

#[test]
fn heading_shorthand_and_named_size_match_the_host_font() {
    let plan = contract::compile("component App\n  view\n    h1 \"Title\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let heading = tables.sides.headings.values().next().unwrap().0;
        assert_eq!((heading.level, heading.size, heading.weight), (1, 27., 700));
    }
}

#[test]
fn positioned_child_publishes_its_paint_rank() {
    let plan = contract::compile("component App\n  view\n    view\n      view position=\"relative\" testId=\"layer\"\n      text \"next\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        assert_eq!(tables.sides.stacking.values().next().unwrap().0.rank, 1);
    }
}

#[test]
fn fractional_text_receipts_position_the_following_row() {
    let plan = contract::compile(
        "component App\n  view\n    column\n      text \"First\"\n      text \"Second\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(run.geometry, None);
    assert_eq!(run.other, None);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let first = tables.items[1].node;
        let second = tables.items[2].node;
        assert_eq!(
            (first.height, second.y, tables.items[0].node.height),
            (19.2, 19.2, 38.4)
        );
    }
}

#[test]
fn native_button_supplies_its_box_and_owns_its_caption_geometry() {
    let p = contract::compile(
        "component App\n  view\n    view\n      button testId=\"go\"\n        text \"Go\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&p, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!((run.other, run.geometry), (None, None));
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let button = tables.items[1].node;
        let caption = tables.items[2].node;
        assert_eq!(
            (button.width, button.height, caption.width, caption.height),
            (64., 34., 0., 0.)
        );
    }
}

#[test]
fn a_missing_text_run_and_an_authored_empty_run_match_the_host() {
    for declaration in ["text \"\"", "text"] {
        let p = contract::compile(&format!("component App\n  view\n    {declaration}\n")).unwrap();
        let (mut core, mut interim) = pair(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert_eq!((run.other, run.geometry), (None, None), "{declaration}");
    }
}

#[test]
fn invalid_host_height_refuses_open_and_the_next_open_starts_clean() {
    struct FirstHeight(std::cell::Cell<bool>);
    impl Platform for FirstHeight {
        fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
            let mut m = Measurer.measure(text, size, width);
            if self.0.replace(false) {
                m.height = f32::NAN;
            }
            m
        }
    }
    let p = contract::compile("component App\n  view\n    text \"same\"\n").unwrap();
    let host = exact_core_engine::HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(SizeOnly(FirstHeight(true.into()))),
        column: exact_kernel::style::metrics::Column::Web,
    };
    let mut e = CoreEngine::new(&p, 7, host).unwrap();
    assert!(e.open("/").is_err());
    assert!(e.take_revision().unwrap().is_none());
    let (mut clean, _) = hosts(&p, false).unwrap();
    clean.engine.open("/").unwrap();
    e.open("/").unwrap();
    let mut actual = Snapshot::default();
    actual.apply(&e.take_revision().unwrap().unwrap()).unwrap();
    clean.receive().unwrap();
    assert_eq!(actual.header.revision, clean.scene.header.revision);
    assert_eq!(actual.tables(), clean.scene.tables());
}

#[test]
fn relative_font_preserves_the_parent_fraction_in_the_font_row_and_text_receipt() {
    let plan = contract::compile(
        r#"component App
  view
    view font-size=13.125
      view font-size="0.8125em"
        text "styled" font-size="0.75em" testId="label"
"#,
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!((run.other, run.geometry), (None, None));
    let size = 13.125_f32 * 0.8125 * 0.75;
    for snapshot in [&core.scene, &interim.scene] {
        let tables = snapshot.tables();
        let row = &tables.items[2].node;
        assert_eq!(tables.sides.fonts[&u64::from(row.node)].0.size, size);
        assert_eq!(
            row.height,
            Measurer.measure("styled", size, VIEWPORT.width).height
        );
    }
}
