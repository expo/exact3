//! Paired source programs for the compiler facts used by verification (LLP 1172.024 V4).
#[path = "support/core_runner.rs"]
pub(crate) mod exact_runner;
use exact_plan::{Plan, Value};
use exact_runner::{DataError, DataSource};

const STATE: &str = "  state items: number[MAX] = [1, 2]";
const SOURCE: &str = "source read() as shape number[MAX]\n  url \"https://bounds.example/items\"";
const REPLY: &str = "  resource items = read() as shape number[MAX] else empty()";
const COUNT: &str = "items.map(n => n).length";

fn action(input: &str, expr: &str) -> String {
    format!("component App\n{input}\n  state count = 0\n  action compute\n    count = {expr}\n  view\n    text count.toString()\n")
}

fn render(input: &str, body: &str) -> String {
    format!("component App\n{input}\n  view\n{body}\n")
}

fn with_maximum(source: &str, bounded: bool) -> String {
    assert!(source.contains("[MAX]"), "{source}");
    source.replace("[MAX]", if bounded { "[8]" } else { "[]" })
}

fn warnings(plan: &Plan) -> Vec<contract_lower::LowerError> {
    contract_lower::termination::plan_warnings(plan)
}

#[test]
fn admitted_list_maxima_cover_each_body_input_and_operation() {
    let cases = [
        ("action over state", action(STATE, COUNT), true),
        (
            "derive over state",
            render(
                &format!("{STATE}\n  derive count = {COUNT}"),
                "    text count.toString()",
            ),
            true,
        ),
        (
            "render binding over state",
            render(STATE, &format!("    text ({COUNT}).toString()")),
            true,
        ),
        (
            "render loop over state",
            render(
                STATE,
                "    column\n      for item, i in items key=i\n        text item.toString()",
            ),
            true,
        ),
        (
            "action over source reply",
            format!("{SOURCE}\n{}", action(REPLY, COUNT)),
            true,
        ),
        (
            "action over function result",
            format!(
                "fn pass(xs: number[MAX]) -> number[MAX] = xs\n{}",
                action(STATE, "pass(items).map(n => n).length")
            ),
            true,
        ),
        (
            "map then filter",
            action(STATE, "items.map(n => n + 1).filter(n => n > 0).length"),
            true,
        ),
        ("concat", action(STATE, "items.concat([0]).length"), true),
        (
            "flat",
            action(
                "  state items: number[2][MAX] = [[1], [2]]",
                "items.flat().length",
            ),
            true,
        ),
        (
            "slice",
            action(STATE, "items.slice(0, items.length).length"),
            true,
        ),
        (
            "fixed slice",
            action(STATE, "items.slice(0, 2).map(n => n).length"),
            false,
        ),
    ];
    let mut failures = Vec::new();
    let mut applied = 0;
    for (name, source, unbounded_warns) in cases {
        for (bounded, expected) in [(false, unbounded_warns), (true, false)] {
            let text = with_maximum(&source, bounded);
            let (plan, build) = contract::compile_warned(&text);
            match plan {
                Ok(plan) => {
                    let plan = plan.redecode().unwrap();
                    let warnings = warnings(&plan);
                    let built = build.iter().any(|w| w.id == "lower-termination-bound");
                    println!("{name}, bounded={bounded}: warns={}", !warnings.is_empty());
                    let step_expected = expected && name != "render loop over state";
                    if !warnings.is_empty() != step_expected || built != step_expected {
                        failures.push(format!(
                            "{name}, bounded={bounded}, expected warning={expected}: {warnings:?}\n{text}"
                        ));
                    }
                    if expected {
                        let findings = render_findings("coverage", &text);
                        assert!(!findings.is_empty(), "{name}: {text}");
                        let fixed = cap_case(name, &text);
                        applied += findings.len();
                        let remaining = render_findings("coverage-fixed", &fixed);
                        assert!(remaining.is_empty(), "{name}: {remaining:?}\n{fixed}");
                    }
                }
                Err(error) => failures.push(format!("{name}, bounded={bounded}: {error}\n{text}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(applied, 10);
    println!("{applied} coverage findings, caps applied and findings cleared");
}

fn cap_case(name: &str, source: &str) -> String {
    let (before, after) = match name {
        "render loop over state" => ("in items", "in items.slice(0, 1)"),
        "action over function result" => ("pass(items).map", "pass(items).slice(0, 1).map"),
        "concat" => ("items.concat", "items.slice(0, 1).concat"),
        "flat" => (
            "items.flat()",
            "items.slice(0, 1).map(items => items.slice(0, 1)).flat()",
        ),
        "slice" => ("items.slice", "items.slice(0, 1).slice"),
        "action over state"
        | "derive over state"
        | "render binding over state"
        | "action over source reply"
        | "map then filter" => ("items.map", "items.slice(0, 1).map"),
        _ => panic!("no cap for {name}"),
    };
    let fixed = source.replacen(before, after, 1);
    assert_ne!(fixed, source);
    fixed
}

#[test]
fn maxima_apply_to_host_observations_and_published_baked_answers() {
    let host = include_str!("fixtures/termination/activity.txt").replace("number[]", "number[MAX]");
    let activity = contract::Activity {
        kind: "bounds".into(),
        component: "Activity".into(),
        state: "State".into(),
        preview: serde_json::json!({"items":[1,2]}),
        title: None,
        description: None,
        push: true,
        frequent: false,
    };

    struct Bake;
    impl DataSource for Bake {
        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            assert_eq!(source, "read");
            Ok(Value::list(vec![Value::Number(1.0), Value::Number(2.0)]))
        }
    }
    let baked = render(REPLY, "    text items.join(\",\")");
    for bounded in [false, true] {
        let host =
            contract::snapshot::compile_activity(&with_maximum(&host, bounded), &activity).unwrap();
        let host = Plan::decode_snapshot(&host.encode(), &activity.kind).unwrap();
        let plan = contract::compile(&with_maximum(&baked, bounded)).unwrap();
        let baked = contract::bake(plan, Bake).unwrap().redecode().unwrap();
        let stored = baked.bytes(baked.resources[0].initial);
        assert_eq!(
            Value::from_bytes(stored).unwrap(),
            Value::list(vec![Value::Number(1.0), Value::Number(2.0)])
        );
        for (name, plan, input) in [
            ("host observation", &host, "snapshot_state"),
            ("baked answer", &baked, "reply to `items`"),
        ] {
            let warnings = warnings(plan);
            println!("{name}, bounded={bounded}: warns={}", !warnings.is_empty());
            if bounded {
                assert!(warnings.is_empty(), "{warnings:?}");
            } else {
                assert!(
                    warnings.iter().any(|w| w.message.contains(input)),
                    "{warnings:?}"
                );
            }
        }
    }
    let cap = |source: &str| source.replace("items.join", "items.slice(0, 1).join");
    let activity_plan =
        contract::snapshot::compile_activity(&cap(&with_maximum(&host, false)), &activity).unwrap();
    let baked_plan = contract::compile(&cap(&with_maximum(&baked, false))).unwrap();
    let baked_plan = contract::bake(baked_plan, Bake)
        .unwrap()
        .redecode()
        .unwrap();
    assert!(warnings(&activity_plan).is_empty());
    assert!(warnings(&baked_plan).is_empty());
    println!("2 host and baked findings cleared after applying list caps");
}

#[test]
fn row_cardinality_is_a_separate_verification_finding() {
    let dir = std::env::temp_dir().join(format!("exact-rows-warning-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.contract");
    let text = render(
        "  state items: number[] = [1, 2]",
        "    column\n      for item, i in items key=i\n        text item.toString()",
    );
    std::fs::write(&path, &text).unwrap();
    let (plan, ordinary) = contract::compile_warned(&text);
    let checked = contract::check_termination(&plan.unwrap(), &path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        !ordinary.iter().any(|w| w.id == "lower-termination-bound"),
        "{ordinary:?}"
    );
    assert_eq!(checked.warnings.len(), 1);
    let warning = &checked.warnings[0];
    assert_eq!(warning.id, "unbounded-render-rows");
    assert_eq!(warning.span.line, 5);
    assert!(warning.message.contains("`items`"), "{warning:?}");
    let capped = text.replace("in items", "in items.slice(0, 1)");
    assert!(render_findings("separate-fixed", &capped).is_empty());
}

#[test]
fn expanded_copies_share_one_row_finding() {
    let dir = std::env::temp_dir().join(format!("exact-expanded-rows-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.contract");
    let source = r#"component App
  state items: number[] = [1]
  view
    column
      Rows(values=items)
      Rows(values=items)
component Rows
  props
    values: number[]
  view
    column
      for value, i in values key=i
        text value.toString()
"#;
    std::fs::write(&path, source).unwrap();
    let plan = contract::compile_path(&path).unwrap();
    let checked = contract::check_termination(&plan, &path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(checked.render_loops, 1);
    assert_eq!(checked.warnings.len(), 1);
    assert_eq!(checked.warnings[0].span.line, 12);
    let capped = source.replace("in values", "in values.slice(0, 1)");
    assert!(render_findings("expanded-fixed", &capped).is_empty());
}

#[test]
fn replacement_growth_names_both_action_inputs() {
    let source = r#"component App
  state result = 0
  action compute(a: string, b: string)
    result = a.replaceAll("x", b).split("").length
  view
    text result.toString()
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let mut runner = exact_runner::Runner::boot(
        plan.unwrap().redecode().unwrap(),
        (),
        exact_runner::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    runner
        .act("compute", vec![Value::str("x"), Value::str("a")])
        .unwrap();
    let before = exact_runner::agent::state(&runner);
    let error = runner
        .act(
            "compute",
            vec![Value::str("x"), Value::str(&"a".repeat(65_537))],
        )
        .unwrap_err();
    assert!(format!("{error:?}").contains("IterationLimit"));
    assert_eq!(exact_runner::agent::state(&runner), before);
    let warning = warnings
        .iter()
        .find(|w| w.id == "lower-termination-bound")
        .unwrap();
    assert!(
        warning.message.contains("Input `a`") && warning.message.contains("Input `b`"),
        "{warning:?}"
    );
    let capped = source.replace(".split(", ".slice(0, 1).split(");
    assert!(render_findings("replacement-fixed", &capped).is_empty());
}

#[test]
fn analysis_snapshot_limit_names_a_liftable_conditional() {
    let literals = std::iter::repeat_n("0, ", 257).collect::<String>();
    let source = |binding: &str, last: &str| {
        format!("component App\n  state flag = true\n  state result = 0\n  action compute\n{binding}    result = [{literals}{last}].length\n  view\n    text result.toString()\n")
    };
    let (plan, warnings) = contract::compile_warned(&source("", "flag ? 1 : 2"));
    plan.unwrap();
    let warning = warnings
        .iter()
        .find(|w| w.id == "lower-termination-bound")
        .unwrap();
    assert!(
        warning.message.contains("analysis") && warning.message.contains("256"),
        "{warning:?}"
    );
    assert!(!warning.message.contains("bounded input"), "{warning:?}");
    let (fixed, warnings) =
        contract::compile_warned(&source("    let last = flag ? 1 : 2\n", "last"));
    fixed.unwrap();
    assert!(
        warnings.iter().all(|w| w.id != "lower-termination-bound"),
        "{warnings:?}"
    );
}

fn render_findings(label: &str, source: &str) -> Vec<contract::CompileError> {
    let dir = std::env::temp_dir().join(format!("exact-rows-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.contract");
    std::fs::write(&path, source).unwrap();
    let plan = contract::compile_path(&path).unwrap();
    let checked = contract::check_termination(&plan, &path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    checked.warnings
}

#[test]
fn range_and_route_row_remedies_clear_their_findings() {
    let range = "component App\n  state n = 2\n  view\n    column\n      for item, i in range(n) key=i\n        text item.toString()\n";
    let route = "routes nav\n  home \"/\"\n  detail \"/item/:id\"\ncomponent App\n  view\n    column\n      for item, i in params(nav, \"id\") key=i\n        text item\n";
    for (label, source, target, edit, remedy, input) in [
        (
            "range",
            range,
            "range(n)",
            "range(min(n, 1))",
            "range(min(count, 1))",
            "Carried state `n`",
        ),
        (
            "route",
            route,
            "params(nav, \"id\")",
            "params(nav, \"id\").slice(0, 1)",
            "slice(0, 1)",
            "route parameter `id`",
        ),
    ] {
        let warnings = render_findings(label, source);
        let rows = warnings
            .iter()
            .find(|w| w.id == "unbounded-render-rows")
            .unwrap();
        assert!(
            rows.message.contains(input) && rows.message.contains(remedy),
            "{rows:?}"
        );
        assert!(!rows.message.contains("Declare a list maximum"), "{rows:?}");
        let fixed = source.replacen(target, edit, 1);
        assert_ne!(fixed, source);
        assert!(
            render_findings(label, &fixed).is_empty(),
            "{label}: {fixed}"
        );
    }
}

#[test]
fn outlet_names_the_retained_visits_that_multiply_nested_rows() {
    let source = r#"routes nav:
  home "/" Home
component App:
  view:
    main navigationKey=`${top(nav).id}`:
      outlet
component Home:
  view:
    column:
      for item, i in [4, 7] key=i:
        text item.toString()
"#;
    let warnings = render_findings("outlet-stack", source);
    for line in [6, 10] {
        let finding = warnings
            .iter()
            .find(|w| w.span.line == line)
            .unwrap_or_else(|| panic!("line {line}: {warnings:?}"));
        assert!(
            finding.message.contains("retained navigation visits"),
            "{finding:?}"
        );
        assert!(!finding.message.contains("items.slice"));
    }

    let capped = r#"routes nav:
  home "/"
component App:
  view:
    column:
      for visit in stack(nav).slice(0, 1) key=visit.id:
        for part, i in visit.url.split("/") key=i:
          text part
"#;
    let warnings = render_findings("capped-visits", capped);
    let rows: Vec<_> = warnings
        .iter()
        .filter(|w| w.id == "unbounded-render-rows")
        .collect();
    let [url] = rows.as_slice() else {
        panic!("{warnings:?}")
    };
    assert_eq!(url.span.line, 7);
    assert!(url.message.contains("URL or navigation state"), "{url:?}");
    let bounded_url = capped.replace("visit.url.split", "visit.url.slice(0, 8).split");
    assert!(render_findings("capped-visits-and-urls", &bounded_url).is_empty());
}

#[test]
fn length_guard_covers_only_its_true_arm() {
    let source = "component App\n  state items: number[] = [1]\n  view\n    column\n      if items.length <= 8\n        for item, i in items key=i\n          text item.toString()\n      else\n        for item, j in items key=j\n          text item.toString()\n";
    let warnings = render_findings("guard", source);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].id, "unbounded-render-rows");
    assert_eq!(warnings[0].span.line, 9);
    let capped = source.replace("j in items", "j in items.slice(0, 1)");
    assert!(render_findings("guard-fixed", &capped).is_empty());
}

#[test]
fn constant_outer_loop_keeps_the_inner_region_obligation() {
    let source = "component App\n  state items: number[] = [1]\n  view\n    column\n      for item, i in [1] key=i\n        column\n          for other, j in items key=j\n            text (item + other).toString()\n";
    let warnings = render_findings("inner", source);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].id, "unbounded-render-rows");
    assert_eq!(warnings[0].span.line, 7);
    assert!(warnings[0].message.contains("Carried state `items`"));
    let capped = source.replace("in items", "in items.slice(0, 1)");
    assert!(render_findings("inner-fixed", &capped).is_empty());
}

#[test]
fn entry_build_collapses_repeated_render_warnings_at_the_authored_loop() {
    use std::{fs, process::Command};

    let directory = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("exact-entry-warning-site-{}", std::process::id()));
    let app = directory.join("app");
    fs::create_dir_all(&app).unwrap();
    let fixture = r#"type Props = {
  items: number[],
}
component App:
  state items: number[] = [1, 2]
  view:
    Widget(items=items)
component Widget:
  props:
    items: number[]
  view:
    column:
      Rows(values=items)
      Rows(values=items)
component Rows:
  props:
    values: number[]
  view:
    column:
      for value, i in values.map(n => n) key=i:
        text value.toString()
"#;
    fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"example.bounds","name":"Bounds"},"widgets":[{"kind":"bounds","title":"Bounds","description":"Bounds","component":"Widget","props":"Props","refresh":"read","families":["systemSmall"],"preview":{"items":[1,2]}}]}"#,
    )
    .unwrap();
    #[cfg(unix)]
    let roots = {
        let alias = directory.join("alias");
        std::os::unix::fs::symlink("app", &alias).unwrap();
        [app, alias]
    };
    #[cfg(not(unix))]
    let roots = [app];

    for root in roots {
        let source = root.join("app.contract");
        let output = root.join("app.plan");
        fs::write(&source, fixture).unwrap();
        let build = |flags: &[&str], success| {
            let run = Command::new(env!("CARGO_BIN_EXE_contract"))
                .args(["build", "--json", "-o"])
                .arg(&output)
                .arg(&source)
                .args(flags)
                .output()
                .unwrap();
            assert_eq!(run.status.success(), success, "{run:?}");
            serde_json::from_slice::<Vec<serde_json::Value>>(&run.stdout).unwrap()
        };
        let main = build(&[], true);
        let warnings = build(&["--entry", "bounds"], true);
        let entry = fs::read(&output).unwrap();
        assert!(build(&["--entry", "bounds", "--errors-only"], true).is_empty());
        assert_eq!(fs::read(&output).unwrap(), entry);
        assert_eq!(main.len(), 1, "{main:?}");
        assert_eq!(main[0]["line"], 20);
        assert_eq!(main[0]["file"], source.to_str().unwrap());
        let [warning] = warnings.as_slice() else {
            panic!("expected one widget warning: {warnings:?}")
        };
        for field in ["id", "file", "line", "col", "end_col"] {
            assert_eq!(warning[field], main[0][field], "{field}: {warning}");
        }
        assert!(warning["message"]
            .as_str()
            .unwrap()
            .contains("entry `bounds`"));

        for expression in ["values.map(n => )", "values.map(n => missing)"] {
            fs::write(&source, fixture.replace("values.map(n => n)", expression)).unwrap();
            let ordinary = build(&["--errors-only"], false);
            let errors = build(&["--entry", "bounds", "--errors-only"], false);
            assert!(!errors.is_empty());
            for error in errors {
                assert_eq!(error["file"], source.to_str().unwrap(), "{error}");
                assert!(
                    ordinary.iter().any(|item| {
                        ["id", "file", "line", "col", "end_col"]
                            .into_iter()
                            .all(|field| error[field] == item[field])
                    }),
                    "{error} absent from {ordinary:?}"
                );
            }
            assert_eq!(fs::read(&output).unwrap(), entry);
        }
    }
    fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn hoisting_a_snapshot_limited_conditional_names_the_hidden_list_input() {
    let conditional = "flag ? items.map(n => n).length : 0";
    let literals = "0, ".repeat(256);
    let compile = |binding: &str, last: &str| {
        let source = format!(
            "component App\n  state result = 0\n  action compute(flag: bool, items: number[])\n{binding}    result = [{literals}{last}].length\n  view\n    text result.toString()\n"
        );
        let (plan, warnings) = contract::compile_warned(&source);
        plan.unwrap().redecode().unwrap();
        let [warning] = warnings.as_slice() else {
            panic!("{warnings:?}")
        };
        assert_eq!(warning.id, "lower-termination-bound");
        warning.message.clone()
    };
    let before = compile("", conditional);
    let after = compile(&format!("    let last = {conditional}\n"), "last");
    assert!(
        before.contains("256-value branch snapshot limit"),
        "{before}"
    );
    assert!(
        after.contains("Input `items`") && !after.contains("snapshot limit"),
        "{after}"
    );
    assert!(
        before.contains("then rebuild: what the limit hid is reported next"),
        "{before}"
    );
}
