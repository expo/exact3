use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn apple_vectors_svg_and_computed_paint_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("apple-vectors/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-vectors: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-vectors open: {:?}", run.other);

    for (label, ev) in [
        ("change", CaseEvent::Tap("icon-button".into())),
        ("disable", CaseEvent::Tap("disable".into())),
        ("unrelated", CaseEvent::Tap("unrelated".into())),
        ("re-enable", CaseEvent::Tap("disable".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "apple-vectors {label}: {:?}",
            run.other
        );
    }
}

#[test]
fn web_fixture_nodes_live_and_tint_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    for file in [
        "web-fixture/nodes/live.contract",
        "web-fixture/wprops/tint.contract",
    ] {
        let plan = contract::compile_path(&root.join(file)).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{file}: {missing:?}");
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{file} open: {:?}", run.other);
    }
}

#[cfg(exact_canvas_images)]
#[test]
fn shop_and_web_fixture_nodes_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");

    let nodes = contract::compile_path(&root.join("web-fixture/nodes/app.contract")).unwrap();
    let missing = exact_core_link::admit(&nodes).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/nodes: {missing:?}");
    let (mut core, mut interim) = hosts(&nodes, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "nodes open: {:?}", run.other);

    let shop = contract::compile_path(&root.join("shop/app.contract")).unwrap();
    let missing = exact_core_link::admit(&shop).unwrap().missing;
    assert!(missing.is_empty(), "shop: {missing:?}");
    let (mut core, mut interim) = hosts(&shop, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "shop open: {:?}", run.other);

    for (label, ev) in [
        ("tab-search", CaseEvent::Tap("tab-search".into())),
        ("tab-cart", CaseEvent::Tap("tab-cart".into())),
        ("tab-home", CaseEvent::Tap("tab-home".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "shop {label}: {:?}", run.other);
    }
}

#[test]
fn aspect_ratio_svg_viewbox_and_border_none_match_interim() {
    let source = r##"
component App
  state wide = false
  action flip
    wide = not wide
  view
    column width="100%" height="100%" gap=8 padding=8
      view width=120 aspect-ratio="3 / 4" background-color="#eeeeee" testId="fixed-ratio"
      view width=100 padding=10 box-sizing="border-box" aspect-ratio="auto 2 / 1" background-color="#dddddd" testId="auto-ratio"
      view width=90 aspect-ratio=(wide ? "16 / 9" : "1 / 1") background-color="#cccccc" testId="dyn-ratio"
      svg width=80 viewBox="0 0 40 20" fill="none" stroke=(wide ? "#112233" : "#445566") stroke-width=2 stroke-linecap="round" stroke-linejoin="round" testId="vb-svg"
        circle cx=10 cy=10 r=6
        path d="M2 2L38 18"
      svg testId="default-svg"
        path d="M0 0H10V10H0Z" fill="currentColor"
      input appearance="none" border="none" background-color="transparent" aria-label="Search" testId="search"
      button press=flip testId="flip"
        text "Flip"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "aspect-ratio & svg: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "open: {:?}", run.other);

    let tap = CaseEvent::Tap("flip".into());
    let verdicts = (case_input(&mut core, &tap), case_input(&mut interim, &tap));
    run.compare("flip", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("flip", &mut core, &mut interim);
    assert!(run.other.is_none(), "flip: {:?}", run.other);
}
