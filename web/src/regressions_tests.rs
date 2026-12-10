use super::*;
use exact_op::Verdict;

pub(super) fn fixture(source: &str) -> (tempfile::TempDir, Build) {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Test","app":{"id":"dev.exact.test","name":"Test"}}"#,
    )
    .unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let request = Build {
        app,
        out: temp.path().join("site"),
        development: true,
        fragment: None,
    };
    (temp, request)
}

fn refused(request: &Build, feature: &str) -> Diagnostic {
    let result = build(request);
    assert_eq!(result.verdict, Verdict::Findings, "{:?}", result.findings);
    let d = result.findings.into_iter().next().unwrap();
    assert_eq!(d.id, "web.static-required", "{d:?}");
    assert!(d.message.contains(feature), "{d:?}");
    assert!(!request.out.exists());
    d
}

#[test]
fn resource_used_by_later_node_names_its_declaration() {
    let source = "component App\n  resource answer = load() as shape string\n  view\n    column\n      text \"First\"\n      text answer\n";
    let (_temp, request) = fixture(source);
    let d = refused(&request, "resource");
    let range = d.range.unwrap();
    assert_eq!(&source[range.start..range.end], "resource");
    assert!(!d.message.contains("Node 0"));
}

#[test]
fn timer_without_handlers_does_not_borrow_a_text_range() {
    let source = "component App\n  action tick\n    let done = true\n  task clock mount\n    after(1000, tick, wait=frame)\n  view\n    text \"Static\"\n";
    let (_temp, request) = fixture(source);
    let d = refused(&request, "timer");
    assert!(!d.message.contains("Node 0"), "{d:?}");
    assert!(d.range.is_none(), "{d:?}");
}

#[test]
#[ignore = "hourly: query and fragment bindings publish with a url script"]
fn query_and_fragment_bindings_publish_with_a_url_script() {
    for (expr, feature) in [
        ("searchParam(top(nav), \"q\")", "query"),
        ("fragment(top(nav))", "fragment"),
    ] {
        let source = format!("routes nav\n  tab home \"/\" render=build\n  notfound render=build\ncomponent App\n  view\n    column\n      text \"First\"\n      text {expr}\n");
        let (_temp, request) = fixture(&source);
        let _ = feature;
        url_script(&request);
    }
}

#[test]
#[ignore = "hourly: query read through a derive publishes with a url script"]
fn query_read_through_a_derive_publishes_with_a_url_script() {
    let source = "routes nav\n  tab home \"/\" render=build\n  notfound render=build\ncomponent App\n  derive query = searchParam(top(nav), \"q\")\n  view\n    text query\n";
    let (_temp, request) = fixture(source);
    url_script(&request);
}

#[test]
#[ignore = "hourly: fragment binding publishes with a url script"]
fn fragment_binding_publishes_with_a_url_script() {
    let source = "routes nav\n  tab home \"/\" render=build\n  notfound render=build\ncomponent App\n  view\n    text fragment(top(nav))\n";
    let (_temp, request) = fixture(source);
    url_script(&request);
}

#[test]
fn inline_runs_are_spans_of_their_paragraph() {
    let source = "component App\n  view\n    text\n      text \"One\"\n      text \"Two\"\n";
    let (_temp, request) = fixture(source);
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Pass, "{:?}", result.findings);
    let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
    assert!(
        html.contains(">One</span><span data-k=\"n2\">Two</span>"),
        "{html}"
    );
    assert!(html.contains("{tag:'span',key:'n2'+k"), "{html}");
}

#[test]
#[ignore = "hourly: percentage height root has a definite document basis"]
fn percentage_height_root_has_a_definite_document_basis() {
    let source = "component App\n  view\n    column height=\"100%\"\n      text \"Full height\"\n";
    let (_temp, request) = fixture(source);
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Pass, "{:?}", result.findings);
    let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
    assert!(html.contains(super::projection::styles::ROOT_CHAIN));
}

const NOTFOUND: &str = "routes nav\n  tab home \"/\" render=build\n  notfound render=build\ncomponent App\n  view\n    column\n      if top(nav).name == \"notfound\"\n        text \"Authored missing page\"\n      else\n        text \"Home\"\n";

#[test]
#[ignore = "hourly: authored notfound renders its own state and provenance"]
fn authored_notfound_renders_its_own_state_and_provenance() {
    let (_temp, request) = fixture(NOTFOUND);
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Pass, "{:?}", result.findings);
    let html = std::fs::read_to_string(request.out.join("404.html")).unwrap();
    assert!(html.contains("Authored missing page"), "{html}");
    assert!(!html.contains(">Home<"), "{html}");
    let table: serde_json::Value =
        serde_json::from_slice(&std::fs::read(request.out.join("provenance.json")).unwrap())
            .unwrap();
    assert!(table["elements"]
        .as_object()
        .unwrap()
        .values()
        .any(|range| range["line"] == 8));
}

#[test]
fn authored_notfound_with_unsupported_view_is_refused() {
    // PressScale is Behaviour: it needs the host's held-press state.
    let source = NOTFOUND.replace(
        "text \"Authored missing page\"",
        "text \"Authored missing page\"\n          :active\n            scale=0.9",
    );
    let (_temp, mut request) = fixture(&source);
    request.development = false;
    let d = refused(&request, "press_scale");
    assert!(d.message.contains("notfound"), "{d:?}");
    assert_eq!(d.range.unwrap().line, 8);
}

#[test]
fn existing_output_fix_names_only_the_output_problem() {
    let (_temp, request) = fixture("component App\n  view\n    text \"Hello\"\n");
    std::fs::create_dir(&request.out).unwrap();
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Environment);
    let fix = &result.findings[0].fixes[0].title;
    assert!(fix.contains("new output"), "{fix}");
    assert!(!fix.contains("Bun"), "{fix}");
}

#[test]
#[ignore = "hourly: location fields do not capture query or fragment at build"]
fn location_fields_do_not_capture_query_or_fragment_at_build() {
    for expr in ["top(nav).fragment", "top(nav).url"] {
        let source = format!("routes nav\n  tab home \"/\" render=build\n  notfound render=build\ncomponent App\n  view\n    text {expr}\n");
        let (_temp, request) = fixture(&source);
        url_script(&request);
    }
}

#[test]
fn repeated_active_site_is_refused_with_its_range_and_fix() {
    let temp = tempfile::tempdir().unwrap();
    let app = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repeated-active");
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    let request = Build {
        app,
        out: temp.path().join("site"),
        development: false,
        fragment: None,
    };
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Findings, "{:?}", result.findings);
    let d = &result.findings[0];
    assert_eq!(d.id, "web.repeated-active-site");
    assert!(d.message.contains("Node"), "{d:?}");
    let range = d.range.as_ref().unwrap();
    assert_eq!(range.line, 10);
    assert_eq!(
        &source[range.start..range.end],
        "button press=increment testId=\"repeated-press\":\n              text `${count}`"
    );
    assert!(d.fixes[0].title.contains("instance"), "{d:?}");
    assert!(!request.out.exists());
}

#[test]
fn repeated_binding_without_a_repeated_handler_is_refused() {
    let source = "component App\n  state count = 0\n  action increment\n    count = count + 1\n  view\n    column\n      button press=increment\n        text \"Add\"\n      for item in [1, 2] key=item\n        text `${count}`\n";
    let (_temp, request) = fixture(source);
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Findings);
    assert_eq!(result.findings[0].id, "web.repeated-active-site");
    assert_eq!(result.findings[0].range.as_ref().unwrap().line, 10);
}

#[test]
fn repeated_static_sites_still_ship_no_script() {
    let (_temp, request) = fixture("component App\n  view\n    column\n      for item in [1, 2] key=item\n        text \"Static\"\n");
    let mut request = request;
    request.development = false;
    let result = build(&request);
    assert_eq!(result.verdict, Verdict::Pass, "{:?}", result.findings);
    let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
    assert_eq!(html.matches(">Static</div>").count(), 2);
    assert!(!html.contains("<script"));
}

fn url_script(request: &Build) {
    let result = build(request);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    assert!(std::fs::read_to_string(request.out.join("index.html"))
        .unwrap()
        .contains("<script>"));
    assert!(std::fs::read_to_string(request.out.join("404.html"))
        .unwrap()
        .contains("<script>"));
}

#[test]
fn a_url_shell_refuses_local_slots_without_handlers() {
    let (_temp,request)=fixture("routes nav\n  home \"/\" render=build\ncomponent App\n  state count = 0\n  view\n    column\n      text top(nav).url\n      text `${count}`\n");
    refused(
        &request,
        "Routed state needs visit-owned history and retirement lowering",
    );
}

/// Depth and inner value are generated: an option inside an option is refused whatever the inner value.
/// A disagreement is read from the route list's `lowering` rows; one listed that agrees fails.
#[test]
fn nested_option_lowering_refuses_each_generated_depth() {
    use exact_plan::{asm::Asm, builder::PlanBuilder, Opcode};
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../tests/routes-disagreements.json")).unwrap();
    let listed: Vec<_> = rows
        .iter()
        .filter(|w| w["subject"] == "lowering")
        .map(|w| w["check"].as_str().unwrap().to_owned())
        .collect();
    let mut observed = vec![];
    for depth in 1..=3 {
        for inner in ["none", "1"] {
            let mut builder = PlanBuilder::new(0, 1);
            let mut asm = Asm::new();
            if inner == "none" {
                asm.op(Opcode::None, &[]);
            } else {
                asm.number(1.);
            }
            for _ in 0..depth {
                asm.op(Opcode::Some, &[]);
            }
            asm.op(Opcode::Return, &[]);
            let code = builder.code(asm);
            let plan = builder.finish().unwrap();
            let plan = crate::plan::Plan::new(&plan);
            let nested = depth + usize::from(inner == "none") >= 2;
            let refused = resource::expr(&plan, code).is_err_and(|e| e.contains("nested option"));
            if nested != refused {
                observed.push(format!("some depth {depth} of {inner}"));
            }
        }
    }
    assert_eq!(
        observed, listed,
        "a lowering disagreement is unlisted, or a listed one agrees"
    );
}

#[test]
#[ignore = "hourly: repeating no op action still publishes its deadline"]
fn repeating_no_op_action_still_publishes_its_deadline() {
    let (_temp,request)=fixture("component App\n  action tick\n    let done = true\n  task clock mount\n    every(1000, tick)\n  view\n    text \"Static\"\n");
    let built = build(&request);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
    assert!(html.contains("repeat:true"));
}

// Whether lowering the fixture root's tree with `lower` fills the plan-wide
// facts of the plan it was given, once, and reads them back from there.
fn reads_given_facts(lower: impl Fn(&crate::plan::Plan, &mut census::Census)) -> bool {
    let entry =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/app.contract");
    let (compiled, _) = contract::compile_path_mapped(&entry).unwrap();
    let plan = crate::plan::Plan::new(&compiled);
    let mut census = census::Census::default();
    lower(&plan, &mut census);
    let (slots, writable) = (plan.facts.slots.get(), plan.facts.writable.get());
    slots.is_some_and(|s| std::ptr::eq(crate::resource::slots(&plan), s.as_slice()))
        && writable.is_some_and(|w| std::ptr::eq(crate::active::writable(&plan), w))
        && plan.facts.transactional.get().is_some()
        && plan.facts.joined.get().is_some()
        && plan.facts.indexed.get().is_some()
}
#[test]
#[ignore = "hourly: lowering reads plan facts computed once"]
fn lowering_reads_plan_facts_computed_once() {
    assert!(reads_given_facts(|plan, census| {
        crate::resource::children(plan, None, None, census).unwrap();
    }));
}
// The seed lowers through a fresh plan, as each expression once recomputed its facts.
#[test]
fn seeded_lowering_with_fresh_facts_is_refused() {
    assert!(!reads_given_facts(|plan, census| {
        crate::resource::children(&crate::plan::Plan::new(plan), None, None, census).unwrap();
    }));
}
