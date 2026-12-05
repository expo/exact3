use super::*;

#[test]
fn seeded_unresolved_element_needs_proof_its_fields_are_ordinary() {
    let source = |alternative| {
        format!(
            r#"
routes nav
  tab home "/"
    detail "/detail"
component App
  view
    main
      for visit in stack(nav) key=visit.id
        column
          Draft()
component Draft
  state draft = ""
  action edit(value: string)
    draft = value
  view
    column
      input value=draft input=edit aria-label="Draft"
      input type=(draft == "" ? "text" : "{alternative}") aria-label="Field"
"#
        )
    };
    for (alternative, expected) in [("password", true), ("text", false)] {
        let mut compiled = contract::compile(&source(alternative)).unwrap();
        let site = compiled.nodes.len() - 1;
        compiled.nodes.to_mut()[site].node_type = NodeType::Control as u8;
        let plan = Plan::new(&compiled);
        let node = plan.node(exact_plan::NodesId(site as u32));
        assert!(crate::projection::nodes::plan_element(&plan, &node).is_err());
        assert_eq!(
            first_sensitive_field(&plan),
            expected.then_some(site),
            "unresolved field with a {alternative} arm"
        );
    }
}

const KEPT_NOTE: &str = "web.kept-values-disabled";
const PASSWORD: &str = r#"            input type="password" aria-label="Password""#;
const PUBLICATION: &str = r#"routes nav
  tab home "/" render=build
    detail "/detail" render=build
  notfound render=build
component App
  state root = "Root value"
  action next
    nav = push(nav, "/detail")
  action back
    nav = back(nav)
  view
    main
      for visit in stack(nav) key=visit.id
        if visit.name == "home"
          column
            text root
            Draft()
            button press=next
              text "Next"
        if visit.name == "detail"
          column
            button press=back
              text "Back"
            input type="password" aria-label="Password"
            input autocomplete="one-time-code" aria-label="Code"
        if visit.name == "notfound"
          text "Missing"
"#;
const DRAFT_COMPONENT: &str = r#"component Draft
  state draft = "Draft value"
  action edit(value: string)
    draft = value
  view
    column
      input value=draft input=edit aria-label="Draft"
      text draft
"#;

fn kept_note(source: &str, development: bool, expect_kept: bool, expect_note: bool) {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let out = temp.path().join("site");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("app.json"), include_str!("history-app.json")).unwrap();
    let source = format!("{source}{DRAFT_COMPONENT}");
    std::fs::write(app.join("app.contract"), &source).unwrap();
    let built = crate::build(&crate::Build {
        app,
        out: out.clone(),
        development,
        fragment: None,
    });
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let home = std::fs::read_to_string(out.join("index.html")).unwrap();
    let detail = std::fs::read_to_string(out.join("detail/index.html")).unwrap();
    assert_eq!(home.contains("keptLoad"), expect_kept);
    assert!(!home.contains(KEPT_NOTE) && !detail.contains(KEPT_NOTE));
    let notes: Vec<_> = built
        .findings
        .iter()
        .filter(|d| d.id == KEPT_NOTE)
        .collect();
    assert_eq!(
        notes.len(),
        usize::from(expect_note),
        "{:?}",
        built.findings
    );
    if let Some(note) = notes.first() {
        assert_eq!(note.severity, exact_diag::Severity::Warning);
        assert_eq!(
            note.message,
            format!(
                "Kept values are off for this publication because it contains a sensitive field (LLP 1172.007.000 D1).{}",
                if source.contains(ROW) {
                    " A focus or scroll path is kept only for the document's life when an enclosing repetition belongs to neither the router's stack nor its tabs."
                } else {
                    ""
                },
            )
        );
        let range = note
            .range
            .as_ref()
            .expect("the sensitive field source range");
        assert_eq!(range.file, "app/app.contract");
        assert_eq!(&source[range.start..range.end], PASSWORD.trim_start());
    }
}

const ROW: &str = "            for item in [root] key=item\n              text item\n";

#[test]
fn path_helpers_follow_sensitivity_repetition_and_scroll() {
    let ordinary = PUBLICATION.replace(&format!("{PASSWORD}\n"), "").replace(
        "            input autocomplete=\"one-time-code\" aria-label=\"Code\"\n",
        "",
    );
    let with_row = |source: &str| source.replace("            text root\n", ROW);
    let ordinary_row = with_row(&ordinary);
    let sensitive_row = with_row(PUBLICATION);
    let with_scroll = sensitive_row.replace(
        "              text item\n",
        "              scroll height=100 overflow=\"auto\"\n                text item\n",
    );
    for (source, filter, scroll) in [
        (&ordinary_row[..], false, false),
        (PUBLICATION, false, false),
        (&sensitive_row, true, false),
        (&with_scroll, true, true),
    ] {
        for development in [false, true] {
            let compiled = contract::compile(&format!("{source}{DRAFT_COMPONENT}")).unwrap();
            let mut plan = Plan::new(&compiled);
            plan.facts.development = development;
            let html = crate::routes::session(&plan, false, false, false, (false, false)).unwrap();
            for helper in [
                "function publicPath",
                "function savePaths",
                "const captures",
                "const entryPaths",
            ] {
                assert_eq!(html.contains(helper), filter, "{helper}");
            }
            assert_eq!(html.contains("scroll.nodes.filter"), scroll);
        }
    }
}

#[test]
fn a_sensitive_publication_reports_the_first_field_once() {
    let same_route = PUBLICATION
        .replace("            Draft()\n", "")
        .replace(PASSWORD, &format!("            Draft()\n{PASSWORD}"));
    let with_row = PUBLICATION.replace("            text root\n", ROW);
    for source in [PUBLICATION, &same_route, &with_row] {
        for development in [false, true] {
            kept_note(source, development, false, true);
        }
    }
}

#[test]
fn a_draft_without_a_sensitive_field_has_no_kept_note() {
    let source = PUBLICATION.replace(&format!("{PASSWORD}\n"), "").replace(
        "            input autocomplete=\"one-time-code\" aria-label=\"Code\"\n",
        "",
    );
    for development in [false, true] {
        kept_note(&source, development, true, false);
    }
}

#[test]
fn a_sensitive_field_without_a_visit_slot_has_no_kept_note() {
    let source = PUBLICATION.replace("            Draft()\n", "");
    for development in [false, true] {
        kept_note(&source, development, false, false);
    }
}

#[test]
fn kept_note_requires_route_session_support_in_the_selected_profile() {
    let source = r#"routes nav
  home "/" render=build
    detail "/detail" render=build
  notfound render=build
component App
  state label = "Root value"
  action hovered(over: bool)
    label = "Hovered"
  view
    main
      for visit in stack(nav) key=visit.id
        if visit.name == "home"
          column
            text label
            Draft()
            button hover=hovered
              text "Hover"
        if visit.name == "detail"
          column
            text "Detail"
            input type="password" aria-label="Password"
        if visit.name == "notfound"
          text "Missing"
"#;
    let ordinary = source.replace(&format!("{PASSWORD}\n"), "");
    for development in [false, true] {
        kept_note(&ordinary, development, development, false);
        kept_note(source, development, false, development);
    }
}
