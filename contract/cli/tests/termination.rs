const REPLY: &str =
    include_str!("../../../diag/fixtures/lower-termination-bound/input/app.contract");
const WITHIN: &str =
    include_str!("../../../diag/fixtures/lower-termination-bound/within/app.contract");
const LITERAL: &str = include_str!("fixtures/termination/literal-over-bound.contract");

#[test]
fn admitted_plans_warn_once_for_each_action_that_can_exceed_the_meter() {
    let mut missing = Vec::new();
    for (source, cause) in [
        (REPLY, Some("reply")),
        (WITHIN, None),
        (LITERAL, Some("132612")),
    ] {
        let (result, warnings) = contract::compile_warned(source);
        result.expect("a termination warning never refuses a plan");
        let warnings: Vec<_> = warnings
            .iter()
            .filter(|warning| warning.id == "lower-termination-bound")
            .collect();
        match (cause, warnings.as_slice()) {
            (None, []) => {}
            (Some(cause), [warning])
                if warning.is_warning()
                    && warning.message.contains("compute")
                    && warning.message.contains(cause) => {}
            _ => missing.push(format!("expected {cause:?}, received {warnings:?}")),
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn plan_estimates_count_nested_callbacks_and_keep_reply_provenance() {
    use contract_lower::{termination_bounds, Bound, Input, Site, LIST_STEP_LIMIT};

    assert_eq!(
        LIST_STEP_LIMIT,
        u64::from(exact_engine_api::host_seams::vm::MAX_LIST_STEPS)
    );
    for (source, expected) in [(WITHIN, Some(12)), (LITERAL, Some(132_612)), (REPLY, None)] {
        let plan = contract::compile(source).unwrap();
        let estimates = termination_bounds(&plan);
        let estimate = estimates
            .iter()
            .find(|e| matches!(e.site, Site::Action(_)))
            .unwrap();
        match (expected, &estimate.steps) {
            (Some(n), Bound::AtMost(actual)) => assert_eq!(n, *actual),
            (None, Bound::FromInput(Input::Reply(id))) => {
                assert_eq!(plan.str(plan.resource(*id).name), "size");
            }
            _ => panic!("wrong estimate for {source}: {estimate:?}"),
        }
    }
}

#[test]
fn render_multiplicity_includes_the_enclosing_rows() {
    use contract_lower::{termination_bounds, Bound, Site};
    let source = r#"component App
  derive xs = [1, 2]
  derive ys = [4, 5, 6]
  view
    column
      for x in xs key=x
        column
          for y in ys key=y
            text `${x}: ${y}`
"#;
    let plan = contract::compile(source).unwrap();
    let estimates = termination_bounds(&plan);
    let actual: Vec<_> = estimates
        .iter()
        .filter_map(|e| match e.site {
            Site::RenderRegion(_) => Some((e.steps.clone(), e.instances.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        actual,
        [
            (Bound::AtMost(0), Bound::AtMost(2)),
            (Bound::AtMost(0), Bound::AtMost(6))
        ]
    );
    assert!(estimates
        .iter()
        .any(|e| matches!(e.site, Site::RenderNode(_)) && e.instances == Bound::AtMost(6)));
}

#[test]
fn catalogue_warning_matches_the_compiler_and_does_not_change_the_plan() {
    let record: serde_json::Value = serde_json::from_str(include_str!(
        "../../../diag/fixtures/lower-termination-bound/record.json"
    ))
    .unwrap();
    let (plan, warnings) = contract::compile_warned(REPLY);
    assert_eq!(
        plan.unwrap().encode(),
        contract::compile(REPLY).unwrap().encode()
    );
    let warning = warnings.iter().find(|w| w.id == record["id"]).unwrap();
    let actual: serde_json::Value = serde_json::from_str(&warning.to_json()).unwrap();
    assert_eq!(actual["severity"], record["severity"]);
    assert_eq!(actual["message"], record["message"]);
    assert_eq!(actual["line"], record["range"]["line"]);
    assert_eq!(actual["col"], record["range"]["column"]);
}

#[test]
fn the_runner_accepts_two_by_two_and_refuses_an_over_limit_reply_without_a_commit() {
    use exact_engine_api::host_seams::web_runtime::{WebDom, WebRunner};
    use exact_engine_api::host_seams::{Outcome, Response};
    use exact_plan::Value;

    let source = REPLY
        .replace(
            "  state result = 0",
            "  state result = 0\n  state started = false",
        )
        .replace("  action compute", "  action compute\n    started = true");
    let (plan, _) = contract::compile_warned(&source);
    let plan = plan.unwrap().redecode().unwrap();
    for len in [2, 257] {
        let mut runner = WebRunner::boot(
            plan.clone(),
            (),
            WebDom::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap();
        let requests = runner.take_requests();
        assert_eq!(requests.len(), 1);
        let body = serde_json::to_vec(
            &(0..len)
                .map(|id| serde_json::json!({"id": id}))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        runner
            .fulfill(
                requests[0].ticket,
                Outcome::Response(Response {
                    status: 200,
                    headers: vec![],
                    body,
                }),
            )
            .unwrap();
        let before = state_snap(&runner);
        let result = runner.act("compute", vec![]);
        if len == 2 {
            result.unwrap();
            assert_eq!(runner.slot("result"), Some(&Value::Number(2.0)));
            assert_eq!(runner.slot("started"), Some(&Value::Bool(true)));
        } else {
            let error = format!("{:?}", result.unwrap_err());
            assert!(error.contains("IterationLimit"), "{error}");
            assert_eq!(state_snap(&runner), before);
        }
    }

    for (source, within) in [(WITHIN, true), (LITERAL, false)] {
        let plan = contract::compile(source).unwrap().redecode().unwrap();
        let mut runner =
            WebRunner::boot(plan, (), WebDom::with_monospace(), Default::default(), "/").unwrap();
        let result = runner.act("compute", vec![]);
        assert_eq!(result.is_ok(), within);
        let expected = if within { 2.0 } else { 0.0 };
        assert_eq!(runner.slot("result"), Some(&Value::Number(expected)));
    }
}

#[test]
fn filter_writes_and_member_replies_keep_the_subject_list_bound() {
    use contract_lower::{termination_bounds, Bound, Site};
    let source = r#"source read(id: string) as shape string
  url "https://bounds.example/entries/{id}"
component App
  state ids = ["a", "b"]
  resource answers = read(id) for id in ids as shape string
  action remove
    ids = ids.filter(id => id != "a")
  view
    text answers.join(",") testId="answers"
"#;
    let plan = contract::compile(source).unwrap();
    let carried = Bound::FromInput(contract_lower::Input::CarriedState(exact_plan::SlotsId(0)));
    assert_eq!(action_bound(&plan, "remove").steps, carried);
    assert!(termination_bounds(&plan)
        .iter()
        .any(|e| { matches!(e.site, Site::RenderNode(_)) && e.steps == carried }));

    let capped = source
        .replace("id in ids", "id in ids.slice(0, 2)")
        .replace("ids = ids.filter", "ids = ids.slice(0, 2).filter");
    let (plan, warnings) = contract::compile_warned(&capped);
    let plan = plan.unwrap();
    assert_eq!(action_bound(&plan, "remove").steps, Bound::AtMost(4));
    assert!(termination_bounds(&plan)
        .iter()
        .any(|e| { matches!(e.site, Site::RenderNode(_)) && e.steps == Bound::AtMost(2) }));
    assert!(
        warnings.iter().all(|w| w.id != "lower-termination-bound"),
        "{warnings:?}"
    );
}

#[test]
fn fixed_slices_limit_work_even_when_the_reply_has_no_length_bound() {
    use contract_lower::{termination_bounds, Bound, Site};
    for (slice, bound) in [
        ("size.slice(0, 2)", 4),
        ("size.slice(-2)", 4),
        ("size.slice(-2, 2)", 4),
    ] {
        let source = REPLY.replace(
            "range(size.length).map(x => range(size.length).map(y => x + y).length).length",
            &format!("{slice}.map(x => x.id).length"),
        );
        let (plan, warnings) = contract::compile_warned(&source);
        let estimates = termination_bounds(&plan.unwrap());
        let action = estimates
            .iter()
            .find(|e| matches!(e.site, Site::Action(_)))
            .unwrap();
        assert_eq!(action.steps, Bound::AtMost(bound), "{slice}");
        assert!(
            warnings.iter().all(|w| w.id != "lower-termination-bound"),
            "{warnings:?}"
        );
    }
}

#[test]
fn a_single_warning_names_both_independent_reply_lengths() {
    use contract_lower::{termination_bounds, Bound, Input, Site};
    let source = REPLY
        .replace(
            "  state result",
            "  resource more = count() as shape Entry[] else empty()\n  state result",
        )
        .replace("range(size.length).map(y", "range(more.length).map(y");
    let (plan, warnings) = contract::compile_warned(&source);
    let plan = plan.unwrap();
    let estimates = termination_bounds(&plan);
    assert_eq!(estimates, termination_bounds(&plan.redecode().unwrap()));
    let action = estimates
        .iter()
        .find(|e| matches!(e.site, Site::Action(_)))
        .unwrap();
    let Bound::FromInputs(inputs) = &action.steps else {
        panic!("{action:?}")
    };
    let names: Vec<_> = inputs
        .values()
        .into_iter()
        .map(|input| match input {
            Input::Reply(id) => plan.str(plan.resource(id).name),
            _ => panic!("unexpected input {input:?}"),
        })
        .collect();
    assert_eq!(names, ["size", "more"]);
    let warnings: Vec<_> = warnings
        .iter()
        .filter(|w| w.id == "lower-termination-bound")
        .collect();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("`size`") && warnings[0].message.contains("`more`"));
}

#[test]
fn control_input_and_named_path_and_query_values_reach_the_warning() {
    let source = r#"routes nav
  tab home "/"
    item "/item/:id"

component Bounds
  state result = 0
  state draft = ""
  action edit(typed: string)
    result = typed.split("").length
  action fromUrl
    result = searchParam(top(nav), "samples").split("").length
  action fromStack
    result = params(nav, "id").join(",").length
  derive active = searchParam(top(nav), "samples").includes("enabled")
  view
    column
      input value=draft input=edit aria-label="Input"
      button press=fromUrl
        text "Read URL"
"#;
    let (plan, warnings) = contract::compile_warned(source);
    plan.unwrap();
    let warnings: Vec<_> = warnings
        .iter()
        .filter(|w| w.id == "lower-termination-bound")
        .collect();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[0]
        .message
        .contains("Input `typed` to action `edit`"));
    assert!(warnings[1]
        .message
        .contains("URL query parameter `samples`"));
}

#[test]
fn nested_literal_fields_are_bounded_through_derived_values() {
    use contract_lower::{termination_bounds, Bound, Site};
    let source = r#"shape Stack
  items: number[]
component App
  derive fixed = Stack(items=[1, 2, 3])
  derive record = fixed
  derive count = record.items.map(i => i + 1).length
  view
    column
      text count.toString()
      text record.items.join(",")
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let estimates = termination_bounds(&plan.unwrap());
    assert!(estimates
        .iter()
        .any(|e| matches!(e.site, Site::Derive(_)) && e.steps == Bound::AtMost(3)));
    assert!(estimates
        .iter()
        .any(|e| matches!(e.site, Site::RenderNode(_)) && e.steps == Bound::AtMost(3)));
    assert!(
        warnings.iter().all(|w| w.id != "lower-termination-bound"),
        "{warnings:?}"
    );
}

#[test]
fn a_handler_argument_has_a_meter_separate_from_its_action() {
    use contract_lower::{termination_bounds, Bound, Site};
    let source = r#"component App
  state result = 0
  action show(value: number)
    result = value
  view
    button press=show(range(32769).map(n => n).length)
      text "Run"
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let estimates = termination_bounds(&plan.unwrap());
    assert!(estimates
        .iter()
        .any(|e| matches!(e.site, Site::Action(_)) && e.steps == Bound::AtMost(0)));
    assert!(estimates
        .iter()
        .any(|e| matches!(e.site, Site::Handler(..)) && e.steps == Bound::AtMost(65_538)));
    let warnings: Vec<_> = warnings
        .iter()
        .filter(|w| w.id == "lower-termination-bound")
        .collect();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("handler `press`"));
}

#[test]
fn the_caltrain_widget_is_bounded_for_both_row_choices() {
    use std::path::Path;
    use std::process::Command;

    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/caltrain/app.contract");
    let output =
        std::env::temp_dir().join(format!("exact-entry-bound-{}.plan", std::process::id()));
    let build = |errors_only| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_contract"));
        command
            .arg("build")
            .arg(&app)
            .args(["--entry", "next-trains", "--json", "-o"])
            .arg(&output);
        if errors_only {
            command.arg("--errors-only");
        }
        let answer = command.output().unwrap();
        assert!(answer.status.success(), "{:?}", answer);
        serde_json::from_slice::<serde_json::Value>(&answer.stdout).unwrap()
    };
    let warnings = build(false);
    let bytes = std::fs::read(&output).unwrap();
    assert_eq!(warnings, serde_json::json!([]));
    assert_eq!(build(true), serde_json::json!([]));
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
    std::fs::remove_file(output).unwrap();

    use exact_plan::Value;
    let plan = exact_plan::Plan::decode_snapshot(&bytes, "next-trains").unwrap();
    let trips = Value::list(
        (0..4)
            .map(|i| {
                Value::record(vec![
                    Value::str(&format!("trip-{i}")),
                    Value::Number(f64::from(i)),
                    Value::str("Local"),
                    Value::str(&format!("Destination {i}")),
                    Value::Number(1_787_915_700_000.0),
                ])
            })
            .collect(),
    );
    for (choice, count) in [("one", 1), ("two", 2)] {
        let state = exact_engine_api::host_seams::web_runtime::Carried {
            slots: vec![
                (
                    "snapshot_props".into(),
                    Value::record(vec![Value::str("Station"), trips.clone()]),
                ),
                (
                    "snapshot_configuration".into(),
                    Value::record(vec![Value::str(choice)]),
                ),
            ],
            ..Default::default()
        };
        let runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot_carrying(
            plan.clone(),
            (),
            exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
            exact_engine_api::host_seams::Viewport {
                width: 180.0,
                height: 100.0,
                ..Default::default()
            },
            "/",
            state,
        )
        .unwrap();
        let tree = tree_texts(&runner);
        assert_eq!(tree.matches("Destination ").count(), count, "{tree}");
        assert!(!hit_limit(&runner));
    }
}

fn hit_limit(runner: &exact_engine_api::host_seams::web_runtime::WebRunner<()>) -> bool {
    runner
        .journal()
        .any(|line| line.contains("IterationLimit") || line.contains("65,536"))
}

fn state_snap(
    runner: &exact_engine_api::host_seams::web_runtime::WebRunner<()>,
) -> Vec<(String, exact_plan::Value)> {
    runner
        .plan()
        .slots
        .iter()
        .filter_map(|s| {
            let name = runner.plan().str(s.name).to_owned();
            runner.slot(&name).cloned().map(|v| (name, v))
        })
        .collect()
}

fn tree_texts(runner: &exact_engine_api::host_seams::web_runtime::WebRunner<()>) -> String {
    fn walk(
        runner: &exact_engine_api::host_seams::web_runtime::WebRunner<()>,
        id: exact_scene_schema::dom::ViewId,
        out: &mut String,
    ) {
        if let Some(node) = runner.kernel().node(id) {
            if let Some(t) = node.props.str(exact_scene_schema::PropId::Text) {
                out.push_str(&format!("\"text\":\"{t}\"\n"));
            }
            for child in node.children() {
                walk(runner, child, out);
            }
        }
    }
    let mut out = String::new();
    for root in runner.roots() {
        walk(runner, root, &mut out);
    }
    out
}

fn headless(plan: exact_plan::Plan) -> exact_engine_api::host_seams::web_runtime::WebRunner<()> {
    exact_engine_api::host_seams::web_runtime::WebRunner::boot(
        plan.redecode().unwrap(),
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

fn action_bound(plan: &exact_plan::Plan, name: &str) -> contract_lower::SiteBound {
    let action = plan
        .actions
        .iter()
        .position(|row| plan.str(row.name) == name)
        .unwrap();
    contract_lower::termination_bounds(plan)
        .into_iter()
        .find(|bound| {
            bound.site == contract_lower::Site::Action(exact_plan::ActionsId(action as u32))
        })
        .unwrap()
}

#[test]
fn signed_zero_in_a_join_cannot_hide_a_meter_abort() {
    use contract_lower::{Bound, LIST_STEP_LIMIT};
    let plan = contract::compile(
        r#"component App
  state result = 0
  action compute
    result = [-0, 0].map(z => range(max(0, min(65537, 1 / z))).length).length
  view
    text result.toString()
"#,
    )
    .unwrap();
    let estimate = action_bound(&plan, "compute");
    let mut runner = headless(plan);
    let before = state_snap(&runner);
    let error = format!("{:?}", runner.act("compute", vec![]).unwrap_err());
    assert!(error.contains("IterationLimit"), "{error}");
    assert_eq!(state_snap(&runner), before);
    assert!(
        !matches!(estimate.steps, Bound::AtMost(n) if n <= LIST_STEP_LIMIT),
        "{estimate:?} but runner refused with {error}"
    );
}

#[test]
fn numeric_constant_folding_agrees_with_metered_vm_on_special_values() {
    use contract_lower::Bound;
    use exact_plan::Value;

    let numbers = [
        "-0", "0", "-0.5", "1.5", "1 / 0", "-1 / 0", "0 / 0", "1e100",
    ];
    let mut expressions = Vec::new();
    for a in numbers {
        for b in numbers {
            for op in ["+", "-", "*", "/", "%"] {
                expressions.push(format!("({a}) {op} ({b})"));
            }
            expressions.extend([format!("min({a}, {b})"), format!("max({a}, {b})")]);
        }
        for op in ["round", "floor", "ceil"] {
            expressions.push(format!("{op}({a})"));
        }
    }
    // Division observes the sign of zero even when the count is clamped.
    expressions.extend(["1 / round(-0.5)", "1 / min(0, -0)", "1 / max(-0, 0)"].map(String::from));
    let mut source = String::from("component App\n  state result = 0\n");
    for (i, expr) in expressions.iter().enumerate() {
        source.push_str(&format!(
            "  action evaluate{i}\n    let n = {expr}\n    result = range(max(0, min(3, floor(n)))).length\n"
        ));
    }
    source.push_str("  view\n    text result.toString()\n");
    let plan = contract::compile(&source).unwrap();
    let estimates = contract_lower::termination_bounds(&plan);
    let mut runner = headless(plan.clone());
    let mut checked = 0;
    let mut failures = Vec::new();
    for estimate in estimates {
        let contract_lower::Site::Action(id) = estimate.site else {
            continue;
        };
        let name = plan.str(plan.action(id).name);
        match runner.act(name, vec![]) {
            Ok(_) => {
                let Some(Value::Number(steps)) = runner.slot("result") else {
                    panic!("{name}")
                };
                if estimate.steps == Bound::AtMost(*steps as u64) {
                    checked += 1;
                } else {
                    failures.push(format!("{name}: {:?} != {steps}", estimate.steps));
                }
            }
            Err(error) => {
                assert!(
                    format!("{error:?}").contains("RangeCount"),
                    "{name}: {error:?}"
                );
                if matches!(estimate.steps, Bound::AtMost(_)) {
                    failures.push(format!(
                        "{name}: {:?} but range refused its count",
                        estimate.steps
                    ));
                } else {
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(expressions.len(), 475);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(checked, expressions.len());
}

#[test]
fn configured_widget_choice_can_exceed_the_default_binding_cost() {
    use contract_lower::{termination_bounds, Bound, Site};
    use exact_engine_api::host_seams::web_runtime::{Carried, WebDom, WebRunner};
    use exact_plan::Value;

    let dir = std::env::temp_dir().join(format!("exact-widget-meter-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.contract"),
        include_str!("fixtures/termination/widget.txt"),
    )
    .unwrap();
    std::fs::write(
        dir.join("app.json"),
        include_str!("fixtures/termination/widget.json"),
    )
    .unwrap();
    let manifest = contract::Manifest::read(&dir).unwrap();
    let entries = contract::snapshot::compile_entries(&dir, &manifest);
    std::fs::remove_dir_all(&dir).unwrap();
    let plan = entries.unwrap()["bounds"].plan.clone();
    let boot = |mode| {
        WebRunner::boot_carrying(
            plan.clone(),
            (),
            WebDom::with_monospace(),
            Default::default(),
            "/",
            Carried {
                slots: vec![(
                    "snapshot_configuration".into(),
                    Value::record(vec![Value::str(mode)]),
                )],
                ..Carried::default()
            },
        )
    };

    let default = boot("a").unwrap();
    assert_eq!(
        default.slot("snapshot_configuration"),
        Some(&Value::record(vec![Value::str("a")]))
    );
    let alternate = boot("aa").unwrap();
    assert_eq!(
        alternate.slot("snapshot_configuration"),
        Some(&Value::record(vec![Value::str("aa")]))
    );
    assert!(!hit_limit(&default));
    let journal: Vec<_> = alternate.journal().collect();
    assert!(hit_limit(&alternate), "{journal:?}");

    let estimate = termination_bounds(&plan)
        .into_iter()
        .find(|site| matches!(site.site, Site::RenderNode(_)) && site.steps != Bound::AtMost(0))
        .unwrap();
    let config = plan
        .slots
        .iter()
        .position(|s| plan.str(s.name) == "snapshot_configuration")
        .unwrap();
    assert_eq!(
        estimate.steps,
        Bound::FromInput(contract_lower::Input::Snapshot(exact_plan::SlotsId(
            config as u32
        ))),
        "{estimate:?} but the longer choice exceeded the meter"
    );
}

#[test]
fn plan_input_rows_reach_the_meter_as_inputs() {
    use contract_lower::{Bound, Input};
    use exact_plan::{ActionsId, MutationsId, ResourcesId, SlotsId};

    let plan = contract::compile(
        r#"shape Viewport
  width: number
source reply() as shape string
  url "https://bounds.example/reply"
component App
  state result = 0
  state remembered = "" persist
  resource viewport = exactViewport() as shape Viewport
  resource remote = reply() as shape string
  mutation changed as shape string
  action resume
    result = remembered.split("").length
  action query
    result = remote.split("").length
  action accept
    result = match changed { case some(value) => value.split("").length, case none => 0 }
  action screen
    result = range(viewport.width).length
  action clock
    result = range(performanceNow()).length
  action edit(value: string)
    result = value.split("").length
  action sendIt
    send changed = reply()
  action fromCall(count: number)
    result = range(count).length
  tool measure writes "Count the items." = fromCall
  task ticker mount
    every(1000, clock)
  view
    text result.toString()
"#,
    )
    .unwrap();
    let assert_input = |action, input| {
        assert_eq!(
            action_bound(&plan, action).steps,
            Bound::FromInput(input),
            "{action}"
        );
    };
    for (i, row) in plan.slots.iter().enumerate().filter(|(_, row)| row.persist) {
        assert_eq!(plan.str(row.name), "remembered");
        assert_input("resume", Input::PersistedState(SlotsId(i as u32)));
    }
    assert_eq!(plan.slots.iter().filter(|row| row.persist).count(), 1);
    for (i, row) in plan.resources.iter().enumerate() {
        let action = match plan.str(row.name) {
            "viewport" => "screen",
            "remote" => "query",
            other => panic!("classify resource {other}"),
        };
        assert_input(action, Input::Reply(ResourcesId(i as u32)));
    }
    assert_eq!(plan.resources.len(), 2);
    for (i, row) in plan.mutations.iter().enumerate() {
        assert_eq!(plan.str(row.name), "changed");
        let Bound::FromInputs(inputs) = action_bound(&plan, "accept").steps else {
            panic!("a mutation slot also takes a carried value");
        };
        assert_eq!(
            inputs.values(),
            [
                Input::CarriedState(row.slot),
                Input::Mutation(MutationsId(i as u32))
            ]
        );
    }
    assert_eq!(plan.mutations.len(), 1);
    for (i, row) in plan
        .actions
        .iter()
        .enumerate()
        .filter(|(_, row)| row.params.len != 0)
    {
        let name = plan.str(row.name);
        assert!(matches!(name, "edit" | "fromCall"), "{name}");
        assert_eq!(row.params.len, 1);
        assert_input(name, Input::Parameter(ActionsId(i as u32), 0));
    }
    assert_eq!(plan.tools.len(), 1);
    let tool = plan.tools.first().unwrap();
    assert_eq!(plan.str(plan.action(tool.action).name), "fromCall");
    assert_eq!(plan.timers.len(), 1);
    let timer = plan.timers.first().unwrap();
    assert_eq!(plan.str(plan.action(timer.action).name), "clock");
    assert_input("clock", Input::Clock);
    let mut runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot(
        plan,
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        exact_engine_api::host_seams::Viewport {
            width: 65537.0,
            ..Default::default()
        },
        "/",
    )
    .unwrap();
    let before = state_snap(&runner);
    let error = format!("{:?}", runner.act("screen", vec![]).unwrap_err());
    assert!(error.contains("IterationLimit"), "{error}");
    assert_eq!(state_snap(&runner), before);
}

#[test]
fn a_state_initializer_does_not_bound_a_reload_or_store_restore() {
    use contract_lower::{Assumptions, Bound, Input};
    use exact_engine_api::host_seams::web_runtime::{WebDom, WebRunner};
    use exact_plan::{SlotsId, Value};

    for annotation in ["", " persist"] {
        let source = format!(
            "component App\n  state n = 1{annotation}\n  state result = 0\n  action compute\n    result = range(n).length\n  view\n    text result.toString()\n"
        );
        let plan = contract::compile(&source).unwrap();
        let estimate = action_bound(&plan, "compute");
        let mut fresh = headless(plan.clone());
        fresh.act("compute", vec![]).unwrap();
        assert_eq!(fresh.slot("result"), Some(&Value::Number(1.0)));

        let previous = headless(contract::compile(&source.replace("n = 1", "n = 65537")).unwrap());
        let carried = previous.carry();
        let mut reloaded = WebRunner::boot_carrying(
            plan,
            (),
            WebDom::with_monospace(),
            Default::default(),
            "/",
            carried,
        )
        .unwrap();
        assert_eq!(reloaded.slot("n"), Some(&Value::Number(65537.0)));
        let before = state_snap(&reloaded);
        let error = format!("{:?}", reloaded.act("compute", vec![]).unwrap_err());
        assert!(error.contains("IterationLimit"), "{error}");
        assert_eq!(state_snap(&reloaded), before);
        assert_eq!(estimate.assumptions, Assumptions::AdmittedValues);
        assert!(
            !estimate.holds_for_all_admitted_values(),
            "{estimate:?} but runner refused with {error}"
        );
        let input = if annotation.is_empty() {
            Input::CarriedState(SlotsId(0))
        } else {
            Input::PersistedState(SlotsId(0))
        };
        assert_eq!(estimate.steps, Bound::FromInput(input));
    }
}

#[test]
fn direct_tab_panel_state_is_carried_but_row_state_starts_from_its_initializer() {
    use contract_lower::{termination_bounds, Bound, LIST_STEP_LIMIT};

    let source = r#"routes nav back="back"
  tab first "/"
  tab second "/second"
component App
  action selectTab(name: string)
    nav = select(nav, name)
  view
    main
      for t in nav.tabs key=t.name
        column role="tabpanel" id=`panel-${t.name}`
          Counter()
          for e in t.stack key=e.id
            column
              text e.name
      row role="tablist"
        button press=selectTab("first") role="tab" aria-controls="panel-first" aria-selected=(nav.tab == "first")
          text "First"
        button press=selectTab("second") role="tab" aria-controls="panel-second" aria-selected=(nav.tab == "second")
          text "Second"
component Counter
  state n = 1
  view
    text range(n).length.toString() testId="count"
"#;
    let old = headless(contract::compile(&source.replace("n = 1", "n = 65537")).unwrap());
    assert!(hit_limit(&old));
    let plan = contract::compile(source).unwrap();
    let estimates = termination_bounds(&plan);
    assert!(
        estimates.iter().any(|e| {
            matches!(e.site, contract_lower::Site::RenderNode(_))
                && !matches!(e.steps, Bound::AtMost(n) if n <= LIST_STEP_LIMIT)
        }),
        "{estimates:?}"
    );

    let rows = r#"component App
  view
    column
      for row in [1, 2] key=row
        Counter()
component Counter
  state n = 1
  view
    text range(n).length.toString() testId="count"
"#;
    let previous = headless(contract::compile(&rows.replace("n = 1", "n = 65537")).unwrap());
    let carried = previous.carry();
    assert!(carried.slots.is_empty());
    let plan = contract::compile(rows).unwrap();
    let rebuilt = exact_engine_api::host_seams::web_runtime::WebRunner::boot_carrying(
        plan.clone(),
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
        carried,
    )
    .unwrap();
    assert!(!hit_limit(&rebuilt));
    assert!(termination_bounds(&plan)
        .iter()
        .any(|e| e.steps == Bound::AtMost(1)));
}

#[test]
fn arithmetic_on_proven_lengths_keeps_count_bounds_without_wrapping() {
    use contract_lower::{Bound, Input};
    use exact_plan::Value;

    let source = r#"component App
  derive items = [1, 2, 3]
  state result = 0
  action addOne
    result = range(items.length + 1).length
  action multiply
    result = range(items.length * [1, 2].length).length
  action overflow
    result = range([1, 2].length * 9223372036854775808).length
  action saturatedConstant
    result = range(1e100).length
  view
    text result.toString()
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let plan = plan.unwrap();
    let mut runner = headless(plan.clone());
    let mut failures = Vec::new();
    for (action, expected) in [("addOne", 4), ("multiply", 6)] {
        runner.act(action, vec![]).unwrap();
        assert_eq!(runner.slot("result"), Some(&Value::Number(expected as f64)));
        let bound = action_bound(&plan, action);
        if bound.steps != Bound::AtMost(expected) {
            failures.push(format!("{action}: {bound:?}"));
        }
    }
    let before = state_snap(&runner);
    for (action, expected) in [
        ("overflow", Bound::FromInput(Input::PlanValue)),
        ("saturatedConstant", Bound::AtMost(u64::MAX)),
    ] {
        let error = format!("{:?}", runner.act(action, vec![]).unwrap_err());
        assert!(error.contains("IterationLimit"), "{error}");
        assert_eq!(state_snap(&runner), before);
        assert_eq!(action_bound(&plan, action).steps, expected);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        warnings
            .iter()
            .filter(|w| w.id == "lower-termination-bound")
            .count(),
        2
    );
}

#[test]
fn a_branch_join_keeps_the_bounds_of_literal_sublists() {
    use contract_lower::Bound;
    use exact_plan::Value;
    let source = r#"component App
  state result = ""
  action compute(flag: bool)
    let rows = flag ? [[1, 2], [3]] : [[4]]
    result = rows.map(row => row.map(n => n).length).join(",")
  view
    text result
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let plan = plan.unwrap();
    let mut runner = headless(plan.clone());
    for (flag, expected) in [(true, "2,1"), (false, "1")] {
        runner.act("compute", vec![Value::Bool(flag)]).unwrap();
        assert_eq!(runner.slot("result"), Some(&Value::str(expected)));
    }
    assert_eq!(action_bound(&plan, "compute").steps, Bound::AtMost(8));
    assert!(
        warnings.iter().all(|w| w.id != "lower-termination-bound"),
        "{warnings:?}"
    );
}

#[test]
fn a_row_slot_keeps_the_element_bounds_of_its_initializer_and_literal_writers() {
    use contract_lower::{termination_bounds, Bound, Site};
    let source = r#"component App
  view
    column
      for row in [1] key=row
        Counter()
component Counter
  state rows = [[1, 2], [3]]
  action replace
    rows = [[4], [5, 6]]
  view
    button press=replace testId="replace"
      text rows.map(row => row.map(n => n).length).join(",")
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let plan = plan.unwrap();
    let mut runner = headless(plan.clone());
    assert!(tree_texts(&runner).contains("\"text\":\"2,1\""));
    let key = runner.kernel().find_by_test_id("replace")[0];
    let id = runner.kernel().node_by_key(key).unwrap().id;
    runner
        .dispatch(
            id,
            exact_engine_api::host_seams::web_runtime::WebEvent::Press,
        )
        .unwrap();
    assert!(tree_texts(&runner).contains("\"text\":\"1,2\""));

    let binding = |plan: &exact_plan::Plan| {
        termination_bounds(plan)
            .into_iter()
            .find(|e| matches!(e.site, Site::RenderNode(_)) && e.steps != Bound::AtMost(0))
            .unwrap()
    };
    assert_eq!(binding(&plan).steps, Bound::AtMost(8));
    assert!(
        warnings.iter().all(|w| w.id != "lower-termination-bound"),
        "{warnings:?}"
    );

    let growing = source.replace(
        "rows = [[4], [5, 6]]",
        "rows = rows.map(row => row.concat(row))",
    );
    let growing = contract::compile(&growing).unwrap();
    assert!(!binding(&growing).holds_for_all_admitted_values());
}

#[test]
fn the_third_interned_binding_is_evaluated_in_its_own_row_scope() {
    use contract_lower::{termination_bounds, Bound, Site};
    use exact_plan::{BindingKind, NodesId};
    use exact_scene_schema::PropId;

    let source = r#"component App
  view
    column
      for row in [[1]] key=row.length
        text row.map(n => n).join(",")
      for row in [[2, 3]] key=row.length
        text row.map(n => n).join(",")
      for row in [[4, 5, 6]] key=row.length
        text row.map(n => n).join(",")
"#;
    let (plan, warnings) = contract::compile_warned(source);
    let plan = plan.unwrap();
    let estimates = termination_bounds(&plan);
    let mut bodies = Vec::new();
    let mut costs = Vec::new();
    for (i, row) in plan.nodes.iter().enumerate() {
        for binding in row.bindings.iter().map(|id| plan.binding(id)) {
            if binding.kind == BindingKind::Prop && binding.id == PropId::Text as u16 {
                bodies.push(binding.expr);
                let site = Site::RenderNode(NodesId(i as u32));
                costs.push(
                    estimates
                        .iter()
                        .find(|e| e.site == site)
                        .unwrap()
                        .steps
                        .clone(),
                );
            }
        }
    }
    assert_eq!(bodies.len(), 3);
    assert!(bodies.iter().all(|body| *body == bodies[0]));
    let runner = headless(plan);
    let tree = tree_texts(&runner);
    for shown in ["1", "2,3", "4,5,6"] {
        assert!(tree.contains(&format!("\"text\":\"{shown}\"")), "{tree}");
    }
    assert_eq!(
        costs,
        [Bound::AtMost(2), Bound::AtMost(4), Bound::AtMost(6)]
    );
    assert!(
        warnings.iter().all(|w| w.id != "lower-termination-bound"),
        "{warnings:?}"
    );
}

#[test]
fn a_member_reply_names_its_payload_instead_of_the_family_length() {
    use contract_lower::{Bound, Input};

    let source = r#"source readIds() as shape string[]
  url "https://bounds.example/ids"
source readDetail(id: string) as shape string
  url "https://bounds.example/details/{id}"
component App
  resource ids = readIds() as shape string[] else empty()
  resource details = readDetail(id) for id in ids as shape string
  state result = 0
  action compute
    result = match first(details) { case some(detail) => detail.split("").length, case none => 0 }
  view
    text result.toString()
"#;
    let mut findings = Vec::new();
    for subject in ["ids", "ids.slice(0, 1)"] {
        let source = source.replace("id in ids", &format!("id in {subject}"));
        let (plan, warnings) = contract::compile_warned(&source);
        let plan = plan.unwrap();
        let details = plan
            .resources
            .iter()
            .position(|row| plan.str(row.name) == "details")
            .unwrap();
        let expected = Bound::FromInput(Input::Reply(exact_plan::ResourcesId(details as u32)));
        let actual = action_bound(&plan, "compute").steps;
        let warning = warnings
            .iter()
            .find(|w| w.id == "lower-termination-bound" && w.message.contains("action `compute`"))
            .unwrap();
        if actual != expected
            || !warning.message.contains("`details`")
            || warning.message.contains("`ids`")
        {
            findings.push(format!("{subject}: {actual:?}, {}", warning.message));
        }
        let compute = exact_plan::ActionsId(
            plan.actions
                .iter()
                .position(|a| plan.str(a.name) == "compute")
                .unwrap() as u32,
        );
        let result_slot = exact_plan::SlotsId(
            plan.slots
                .iter()
                .position(|s| plan.str(s.name) == "result")
                .unwrap() as u32,
        );
        let mut session = exact_core_plan::boot_selected(
            plan,
            1u64,
            Default::default(),
            "/",
            0.0,
            exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web),
        )
        .unwrap();
        for (url, body) in [
            ("https://bounds.example/ids", serde_json::json!(["only"])),
            (
                "https://bounds.example/details/only",
                serde_json::json!("x".repeat(65537)),
            ),
        ] {
            let requests = session.take_http();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].work.request.url, url);
            let bytes = serde_json::to_vec(&body).unwrap();
            let decoded = session.decode_http(requests[0].capability, &bytes);
            assert!(decoded.is_some(), "decode failed for {url}");
            session
                .deliver_at(requests[0].capability, decoded, None)
                .unwrap();
        }
        let before = session.slot(result_slot).cloned();
        let error = format!("{:?}", session.action(compute, &[]).unwrap_err());
        assert!(error.contains("IterationLimit"), "{error}");
        assert_eq!(session.slot(result_slot).cloned(), before);
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn applying_each_list_step_remedy_removes_its_warning() {
    use exact_plan::Value;

    let cases = [
        (
            "items: number[]",
            "items.map(n => n).length",
            "items",
            "items.slice(0, 1)",
            Value::list(vec![Value::Number(1.0); 65537]),
        ),
        (
            "count: number",
            "range(count).length",
            "range(count)",
            "range(min(count, 1))",
            Value::Number(65537.0),
        ),
        (
            "text: string",
            "text.split(separator).length",
            "text.split(separator)",
            "text.slice(0, 1).split(separator)",
            Value::str(&"x".repeat(65537)),
        ),
    ];
    let mut missing = Vec::new();
    for (arg, expr, target, remedy, value) in cases {
        let source = |expr| {
            format!("component App\n  state result = 0\n  action compute({arg})\n    let separator = \"\"\n    result = {expr}\n  view\n    text result.toString()\n")
        };
        let (plan, warnings) = contract::compile_warned(&source(expr));
        let mut runner = headless(plan.unwrap());
        let error = format!(
            "{:?}",
            runner.act("compute", vec![value.clone()]).unwrap_err()
        );
        assert!(error.contains("IterationLimit"), "{error}");
        let warnings: Vec<_> = warnings
            .into_iter()
            .filter(|w| w.id == "lower-termination-bound")
            .collect();
        assert_eq!(warnings.len(), 1);
        let Some(suggestion) = warnings[0].message.split('`').find(|part| *part == remedy) else {
            missing.push(warnings[0].message.clone());
            continue;
        };
        let fixed = source(&expr.replacen(target, suggestion, 1));
        let (plan, warnings) = contract::compile_warned(&fixed);
        let plan = plan.unwrap();
        assert!(
            action_bound(&plan, "compute").holds_for_all_admitted_values(),
            "{fixed}"
        );
        assert!(
            warnings.iter().all(|w| w.id != "lower-termination-bound"),
            "{warnings:?}"
        );
        let mut runner = headless(plan);
        runner.act("compute", vec![value]).unwrap();
        assert_eq!(runner.slot("result"), Some(&Value::Number(1.0)));
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn literal_shape_bounds_survive_list_elements_with_record_fields() {
    use contract_lower::Bound;
    use exact_plan::Value;
    let source = r#"shape Entry
  rows: number[][]
component App
  state result = 0
  action compute(flag: bool)
    let entries = flag ? [Entry(rows=[[1, 2]])] : [Entry(rows=[[3], [4]])]
    result = entries.map(entry => entry.rows.map(row => row.map(n => n).length).length).length
  view
    text result.toString()
"#;
    let plan = contract::compile(source).unwrap();
    let mut runner = headless(plan.clone());
    for flag in [true, false] {
        runner.act("compute", vec![Value::Bool(flag)]).unwrap();
        assert_eq!(runner.slot("result"), Some(&Value::Number(1.0)));
    }
    assert_eq!(action_bound(&plan, "compute").steps, Bound::AtMost(7));
}

#[test]
fn slice_caps_cover_special_indices_and_utf16_lengths() {
    use contract_lower::{termination_bounds, Bound, Site};
    use exact_plan::Value;

    let values = [
        "-1e100", "-2.8", "-0", "0", "1.8", "1e100", "1 / 0", "-1 / 0", "0 / 0",
    ];
    let mut source = String::from("component App\n  state result = 0\n");
    let mut cases = 0;
    for from in values {
        for to in values {
            for expr in [
                format!("[1, 2, 3, 4].slice({from}, {to}).length"),
                format!("\"a😀b\".slice({from}, {to}).split(\"\").length"),
            ] {
                source.push_str(&format!("  action slice{cases}\n    result = {expr}\n"));
                cases += 1;
            }
        }
    }
    source.push_str("  view\n    text result.toString()\n");
    let plan = contract::compile(&source).unwrap();
    let mut runner = headless(plan.clone());
    let mut checked = 0;
    for estimate in termination_bounds(&plan) {
        let Site::Action(id) = estimate.site else {
            continue;
        };
        let name = plan.str(plan.action(id).name);
        runner.act(name, vec![]).unwrap();
        let Some(Value::Number(measured)) = runner.slot("result") else {
            panic!("{name}")
        };
        assert!(
            matches!(estimate.steps, Bound::AtMost(n) if n >= *measured as u64),
            "{name}: {estimate:?}, {measured} list steps"
        );
        checked += 1;
    }
    assert_eq!(checked, 162);
}

#[test]
fn late_root_slot_is_an_input_even_when_its_initializer_is_literal() {
    use contract_lower::{termination_bounds, Bound, Input, Site};
    let source = r#"component App
  view
    column
      Child()
component Child
  state message = "a"
  view
    text (range(65535).length + message.split("").length).toString()
"#;
    let plan = contract::compile(source).unwrap();
    let slots: Vec<_> = plan
        .slots
        .iter()
        .enumerate()
        .filter(|(_, row)| row.late)
        .collect();
    assert_eq!(slots.len(), 1);
    let slot = exact_plan::SlotsId(slots[0].0 as u32);
    let previous = headless(contract::compile(&source.replace("\"a\"", "\"aa\"")).unwrap());
    let carried = previous.carry();
    let runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot_carrying(
        plan.clone(),
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
        carried,
    )
    .unwrap();
    assert!(hit_limit(&runner));
    assert!(termination_bounds(&plan).into_iter().any(|e| {
        matches!(e.site, Site::RenderNode(_)) && e.steps == Bound::FromInput(Input::LateState(slot))
    }));
}

#[test]
fn an_over_meter_warning_leaves_the_cli_build_and_plan_bytes_intact() {
    use std::{path::Path, process::Command};
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/termination/literal-over-bound.contract");
    let output =
        std::env::temp_dir().join(format!("exact-bound-output-{}.plan", std::process::id()));
    let build = |flags: &[&str]| {
        let run = Command::new(env!("CARGO_BIN_EXE_contract"))
            .args(["build", "--json", "-o"])
            .arg(&output)
            .arg(&source)
            .args(flags)
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        let warnings: Vec<serde_json::Value> = serde_json::from_slice(&run.stdout).unwrap();
        (std::fs::read(&output).unwrap(), warnings)
    };
    let (bytes, warnings) = build(&[]);
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["id"], "lower-termination-bound");
    assert_eq!(warnings[0]["severity"], "warning");
    assert_eq!(build(&["--errors-only"]), (bytes, vec![]));
    std::fs::remove_file(output).unwrap();
}

#[test]
fn live_activity_snapshot_state_is_external_to_its_preview() {
    use contract_lower::{termination_bounds, Bound, Input, Site};
    use exact_plan::{SlotsId, Value};
    let source = r#"shape State
  label: string
component App
  view
    text "App"
component Activity
  props
    label: string
  view
    view slot="lockScreen"
      text (range(65535).length + label.split("").length).toString()
    view slot="compactLeading"
      text label
    view slot="compactTrailing"
      text label
    view slot="minimal"
      text label
    view slot="expanded"
      view slot="leading"
        text label
      view slot="trailing"
        text label
      view slot="center"
        text label
      view slot="bottom"
        text label
"#;
    let activity = contract::Activity {
        kind: "bounds".into(),
        component: "Activity".into(),
        state: "State".into(),
        preview: serde_json::json!({"label":"a"}),
        title: None,
        description: None,
        push: true,
        frequent: false,
    };
    let plan = contract::snapshot::compile_activity(source, &activity).unwrap();
    let slot = "snapshot_state";
    let index = plan
        .slots
        .iter()
        .position(|s| plan.str(s.name) == slot)
        .unwrap();
    let mut estimates = termination_bounds(&plan)
        .into_iter()
        .filter(|e| matches!(e.site, Site::RenderNode(_)) && e.steps != Bound::AtMost(0));
    assert_eq!(
        estimates.next().unwrap().steps,
        Bound::FromInput(Input::Snapshot(SlotsId(index as u32)))
    );
    assert!(estimates.next().is_none());
    let run = |label| {
        exact_engine_api::host_seams::web_runtime::WebRunner::boot_carrying(
            plan.clone(),
            (),
            exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
            Default::default(),
            "/",
            exact_engine_api::host_seams::web_runtime::Carried {
                slots: vec![(slot.into(), Value::record(vec![Value::str(label)]))],
                ..Default::default()
            },
        )
        .unwrap()
    };
    assert!(!hit_limit(&run("a")));
    assert!(hit_limit(&run("aa")));
}
