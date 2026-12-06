use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn static_html_table_with_caption_groups_and_spans_matches_interim() {
    let source = r##"
component App
  view
    view width=320 padding=8
      table testId="summary"
        caption
          text "Quarterly numbers"
        tfoot
          tr
            td colspan=2
              text "Footer total"
            td
              text "42"
        thead
          tr
            th scope="col"
              text "Region"
            th scope="col"
              text "Item"
            th scope="col"
              text "Count"
        tbody
          tr
            td rowspan=2
              text "North"
            td
              text "Boxes"
            td
              text "12"
          tr
            td
              text "Trays"
            td
              text "18"
          tr
            td
              text "South"
            td
              text "Lamps"
            td
              text "12"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "static table: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "static table open: {:?}", run.other);
}

#[test]
fn dynamic_table_rows_toggled_cells_and_narrow_wrap_match_interim() {
    let source = r##"
component App
  state items = ["Alpha", "Beta"]
  state extra = false
  action add
    items = items.concat(["Gamma long label"])
    extra = not extra
  action shrink
    items = ["Beta"]
    extra = false
  view
    column width=180 gap=6 padding=4
      button press=add testId="add"
        text "Add"
      button press=shrink testId="shrink"
        text "Shrink"
      table testId="dyn-table"
        caption
          text "A long caption that wraps to the table width"
        thead
          tr
            th scope="col"
              text "Name"
            th scope="col"
              text "State"
        tbody
          for name, idx in items key=name
            tr
              td
                text name
              td
                text (extra ? "Active" : "Idle")
          if extra
            tr
              td colspan=2
                text "Extra summary row"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "dynamic table: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "dynamic table open: {:?}", run.other);

    for (label, ev) in [
        ("add", CaseEvent::Tap("add".into())),
        ("shrink", CaseEvent::Tap("shrink".into())),
        ("add-again", CaseEvent::Tap("add".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "dynamic table {label}: {:?}",
            run.other
        );
    }
}

#[test]
fn styled_and_block_tables_match_interim() {
    let source = r##"
component App
  view
    view width=300 padding=8
      table width="100%" padding=6 testId="wide-table"
        caption
          text "Full width table"
        thead
          tr
            th scope="col"
              text "Key"
            th scope="col"
              text "Value"
        tbody
          tr
            td padding=4
              text "One"
            td
              text "1"
      table display="block" testId="block-table"
        tbody
          tr
            td
              text "Anon A"
            td
              text "Anon B"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "styled/block table: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "styled/block table open: {:?}",
        run.other
    );
}

#[cfg(all(exact_native, exact_canvas_images, exact_scene_admission))]
#[test]
fn web_fixture_app_navigates_including_docs_table_matching_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("web-fixture/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/app: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "web-fixture/app open: {:?}", run.other);

    for (label, ev) in [
        ("nav-docs", CaseEvent::Tap("nav-docs".into())),
        ("nav-counter", CaseEvent::Tap("nav-counter".into())),
        ("increment", CaseEvent::Tap("counter-increment".into())),
        ("nav-products", CaseEvent::Tap("nav-products".into())),
        ("nav-form", CaseEvent::Tap("nav-form".into())),
        ("nav-live", CaseEvent::Tap("nav-live".into())),
        ("nav-home", CaseEvent::Tap("nav-home".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "web-fixture/app {label}: {:?}",
            run.other
        );
    }
}
