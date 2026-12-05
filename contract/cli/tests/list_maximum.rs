use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::host_seams::web_runtime::{Carried, WebDom, WebRunner};
use exact_engine_api::host_seams::{
    conformance_mismatch, decode_source_reply, surface_record, DataError, DataSource, FailureKind,
    Outcome, Response,
};
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Metrics, Question, StyledPlatform, Verdict,
    Viewport as CoreViewport,
};
use exact_plan::{Plan, Value};
use exact_scene_schema::PropId;
use exact_style_api::metrics::Column;

struct Measured;
impl StyledPlatform for Measured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        Metrics::new(
            (text.chars().count() as f32) * (size / 2.),
            size,
            size * 0.8,
        )
    }
}

fn boot_core(plan: &Plan, launch: &str) -> CoreEngine {
    let inputs = HostInputs {
        viewport: CoreViewport {
            width: 400.0,
            height: 600.0,
            font: 16.0,
        },
        platform: Box::new(Measured),
        column: Column::Web,
    };
    let mut engine = CoreEngine::new(plan, 1, inputs).unwrap();
    engine.open(launch).unwrap();
    if let Some(rev) = engine.take_revision().unwrap() {
        let _ = engine.acknowledge(Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        ));
    }
    engine
}

fn tap_core(engine: &mut CoreEngine, id: &str) -> Verdict {
    let Answered::Node(Some(node)) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
    else {
        panic!("missing testId={id}");
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    let verdict = engine.run();
    if let Some(rev) = engine.take_revision().unwrap() {
        let _ = engine.acknowledge(Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        ));
    }
    verdict
}

fn core_text(engine: &mut CoreEngine, id: &str) -> String {
    let Answered::Node(Some(node)) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
    else {
        panic!("missing testId={id}");
    };
    let Ok(Answered::Texts(texts)) = engine.sync(Question::Text { node }) else {
        panic!("missing text on {id}");
    };
    texts.join("")
}

fn tree_texts<D: DataSource>(runner: &WebRunner<D>) -> String {
    fn walk<D: DataSource>(
        runner: &WebRunner<D>,
        id: exact_scene_schema::dom::ViewId,
        out: &mut String,
    ) {
        if let Some(node) = runner.kernel().node(id) {
            if let Some(t) = node.props.str(PropId::Text) {
                out.push_str(t);
                out.push('\n');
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

fn action(body: &str) -> String {
    format!(
        "component App\n  state rows: number[2] = [1]\n  state attempted = false\n  action write(xs: number[])\n    attempted = true\n    rows = {body}\n  view\n    text `\u{24}{{rows.length}}`\n"
    )
}

fn boot(plan: Plan) -> WebRunner<()> {
    WebRunner::boot(
        plan.redecode().unwrap(),
        (),
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

#[test]
fn writes_check_known_lengths_and_refuse_a_dynamic_overflow_atomically() {
    for excess in ["[1, 2, 3]", "rows.concat([1, 2, 3])"] {
        let error = contract::compile(&action(excess)).unwrap_err();
        assert_eq!(error.id, "type-assign", "{error:?}");
        assert!(error.message.contains("number[2]"), "{error:?}");
    }

    let source = r#"component App
  state rows: number[2] = [1]
  state attempted = false
  action write_overflow
    attempted = true
    rows = rows.concat([2, 3])
  action write_ok
    attempted = true
    rows = rows.concat([2])
  view
    column
      text `${rows.length}:${attempted}` testId="status"
      button "overflow" press=write_overflow testId="overflow"
      button "ok" press=write_ok testId="ok"
"#;
    let plan = contract::compile(source).unwrap().redecode().unwrap();
    let mut engine = boot_core(&plan, "/");
    assert_eq!(core_text(&mut engine, "status"), "1:false");
    assert_eq!(tap_core(&mut engine, "overflow"), Verdict::CommitRefused);
    assert_eq!(core_text(&mut engine, "status"), "1:false");

    assert_eq!(tap_core(&mut engine, "ok"), Verdict::Accepted);
    assert_eq!(core_text(&mut engine, "status"), "2:true");

    contract::compile(&action("xs.slice(0, 2)")).unwrap();
}

const REPLY: &str = r#"shape Entry
  id: number

source count() as shape Entry[MAX]
  url "https://bounds.example/entries"

component Bounds
  resource size = count() as shape Entry[MAX] else empty()
  state result = 0
  action compute
    result = range(size.length).map(x => range(size.length).map(y => x + y).length).length
  view
    text `${result}`
"#;

#[test]
fn a_reply_over_the_declared_maximum_takes_the_shape_failure_path() {
    let source = REPLY.replace("MAX", "2");
    let mut runner = boot(contract::compile(&source).unwrap());
    let ticket = runner.take_requests().pop().unwrap().ticket;
    let shaped = decode_source_reply(
        runner.plan(),
        runner.plan().resources[0].ty,
        "count",
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"[{"id":1},{"id":2},{"id":3}]"#.to_vec(),
        }),
    );
    let error = format!("{:?}", shaped.unwrap_err());
    assert!(error.contains("Shape"), "{error}");
    assert!(error.contains("3") && error.contains("2"), "{error}");
    runner
        .fulfill(
            ticket,
            Outcome::Response(Response {
                status: 200,
                headers: vec![],
                body: br#"[{"id":1},{"id":2},{"id":3}]"#.to_vec(),
            }),
        )
        .unwrap();
    runner.act("compute", vec![]).unwrap();
    assert_eq!(runner.slot("result"), Some(&Value::Number(0.0)));
}

#[test]
fn termination_reads_the_declared_bound() {
    for (maximum, expected) in [("2", false), ("", true)] {
        let source = REPLY.replace("MAX", maximum);
        let (plan, warnings) = contract::compile_warned(&source);
        assert!(plan.is_ok(), "{plan:?}");
        assert_eq!(
            warnings.iter().any(|w| w.id == "lower-termination-bound"),
            expected,
            "{warnings:?}"
        );
    }
}

#[test]
fn list_subtyping_is_covariant_in_the_maximum() {
    const SOURCE: &str = r#"fn count(rows: number[TO]): number = rows.length
component App
  state rows: number[FROM] = [1, 2]
  view
    text `${count(ARG)}`
"#;
    for (from, to, arg, accepts) in [
        ("2", "2", "rows", true),
        ("2", "3", "rows", true),
        ("2", "", "rows", true),
        ("3", "2", "rows", false),
        ("", "2", "rows", false),
        ("", "2", "rows.slice(0, 2)", true),
    ] {
        let source = SOURCE
            .replace("FROM", from)
            .replace("TO", to)
            .replace("ARG", arg);
        let result = contract::compile(&source);
        assert_eq!(result.is_ok(), accepts, "{source}\n{result:?}");
    }
}

#[test]
fn carried_and_persisted_lists_fall_back_to_the_initializer() {
    let saved = |maximum: &str| {
        format!(
            "component App\n  state rows: number[{maximum}] = [1] persist\n  action write\n    rows = [1, 2, 3]\n  view\n    text `\u{24}{{rows.length}}`\n"
        )
    };
    let mut old = boot(contract::compile(&saved("")).unwrap());
    old.act("write", vec![]).unwrap();
    let carry = old.carry();
    assert_eq!(
        carry
            .slots
            .iter()
            .find(|(name, _)| name == "rows")
            .unwrap()
            .1,
        Value::list(vec![
            Value::Number(1.0),
            Value::Number(2.0),
            Value::Number(3.0)
        ])
    );
    let bounded = saved("2").replace("rows = [1, 2, 3]", "rows = [2]");
    let plan = contract::compile(&bounded).unwrap().redecode().unwrap();
    let rows_slot = &plan.slots[0];
    let oversized = carry
        .slots
        .iter()
        .find(|(name, _)| name == "rows")
        .unwrap()
        .1
        .clone();
    assert!(
        !oversized.conforms(&plan, rows_slot.ty),
        "oversized carried list must fail conformance against number[2]"
    );
    let runner = boot(plan);
    assert_eq!(
        runner.slot("rows"),
        Some(&Value::list(vec![Value::Number(1.0)]))
    );
}

#[test]
fn a_host_action_argument_is_refused_before_its_action_runs() {
    let source = action("xs").replace("xs: number[]", "xs: number[2]");
    let plan = contract::compile(&source).unwrap().redecode().unwrap();
    let param_ty = plan
        .param(
            plan.action(exact_plan::ActionsId(0))
                .params
                .iter()
                .next()
                .unwrap(),
        )
        .ty;
    let oversized = Value::list(vec![Value::Number(0.0); 3]);
    assert!(
        !oversized.conforms(&plan, param_ty),
        "3-item argument must not conform to number[2]"
    );
    let why = conformance_mismatch(&plan, &oversized, param_ty);
    assert!(why.contains("3") && why.contains("2"), "{why}");
    let fitting = Value::list(vec![Value::Number(0.0); 2]);
    assert!(fitting.conforms(&plan, param_ty));
}

#[test]
fn a_widget_record_names_the_bounded_field_in_its_refusal() {
    let source = r#"shape Configuration
  rows: number[2]
component App
  state config = Configuration(rows=[])
  view
    text `${config.rows.length}`
"#;
    let plan = contract::compile(source).unwrap().redecode().unwrap();
    let ty = plan.slots[0].ty;
    assert!(surface_record::decode(&plan, ty, Some(r#"{"rows":[1,2]}"#)).is_ok());
    let refused = surface_record::decode(&plan, ty, Some(r#"{"rows":[1,2,3]}"#)).unwrap_err();
    assert_eq!(
        refused,
        "record.rows: list length 3 exceeds the declared maximum 2"
    );
}

#[test]
fn list_operators_carry_their_bounds_through_a_local() {
    const SOURCE: &str = r#"fn count(values: number[MAX]): number = values.length
component App
  state xs: number[] = [1, 2, 3]
  state n = 0
  action run
    let result = EXPR
    n = count(result)
  view
    text `${n}`
"#;
    for (expr, max) in [
        ("xs.slice(0, 4)", 4),
        ("xs.slice(0, 4).map(x => x + 1)", 4),
        ("xs.slice(0, 4).filter(x => x > 0)", 4),
        ("xs.slice(0, 4).concat([1, 2])", 6),
        ("[[1, 2], [3, 4]].flat()", 4),
        ("range(4)", 4),
    ] {
        for (cap, accepts) in [(max, true), (max - 1, false)] {
            let source = SOURCE
                .replace("MAX", &cap.to_string())
                .replace("EXPR", expr);
            let result = contract::compile(&source);
            assert_eq!(result.is_ok(), accepts, "{expr} at {cap}: {result:?}");
        }
    }
}

#[test]
fn a_mutation_reply_uses_its_declared_failure_and_keeps_the_previous_value() {
    let source = r#"source post() as shape number[2]
  url "https://bounds.example/save"
  method "POST"
component App
  mutation saved as shape number[2]
  action save
    send saved = post()
  view
    text (match failure(saved) { case some(why) => why.code, case none => "accepted" })
"#;
    let mut runner = boot(contract::compile(source).unwrap());
    let reply = |body: &[u8]| {
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: body.to_vec(),
        })
    };
    for (outcome, expected) in [
        (reply(b"[1,2]"), "accepted"),
        (reply(b"[1,2,3]"), "shape"),
        (
            Outcome::Failed {
                kind: FailureKind::Aborted,
                message: "request aborted".into(),
            },
            "error",
        ),
    ] {
        runner.act("save", vec![]).unwrap();
        let ticket = runner.take_requests().pop().unwrap().ticket;
        runner.fulfill(ticket, outcome).unwrap();
        assert_eq!(
            runner.slot("saved"),
            Some(&Value::some(Value::list(vec![
                Value::Number(1.0),
                Value::Number(2.0)
            ])))
        );
        let tree = tree_texts(&runner);
        assert!(tree.contains(expected), "{tree}");
    }
}

#[test]
fn a_split_search_parameter_is_checked_at_the_typed_state_write() {
    let source = r#"routes nav
  tab home "/"
  notfound
component App
  state tags: string[2] = []
  action capture
    tags = searchParam(top(nav), "tags").split(",")
  view
    column
      text `${tags.length}` testId="count"
      button "capture" press=capture testId="capture"
"#;
    let plan = contract::compile(source).unwrap().redecode().unwrap();
    for (launch, accepted) in [("/?tags=a%2Cb", true), ("/?tags=a%2Cb%2Cc", false)] {
        let mut engine = boot_core(&plan, launch);
        let verdict = tap_core(&mut engine, "capture");
        assert_eq!(verdict == Verdict::Accepted, accepted, "{verdict:?}");
        assert_eq!(
            core_text(&mut engine, "count"),
            if accepted { "2" } else { "0" }
        );
    }
}

#[test]
fn a_checkpoint_with_an_overlong_answer_asks_again() {
    let mut old = boot(contract::compile(&REPLY.replace("MAX", "")).unwrap());
    let ticket = old.take_requests().pop().unwrap().ticket;
    old.fulfill(
        ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"[{"id":1},{"id":2},{"id":3}]"#.to_vec(),
        }),
    )
    .unwrap();
    let checkpoint = old.document_checkpoint("/");
    assert_eq!(checkpoint.answers.len(), 1);
    let plan = contract::compile(&REPLY.replace("MAX", "2"))
        .unwrap()
        .redecode()
        .unwrap();
    // Overlong checkpoint answer fails conformance against the tightened resource type.
    assert!(!checkpoint.answers[0]
        .3
        .conforms(&plan, plan.resources[0].ty));
    let mut restarted = boot(plan);
    assert_eq!(restarted.resource("size"), Some(&Value::list(vec![])));
    assert_eq!(restarted.take_requests().len(), 1);
}

#[test]
fn late_child_state_falls_back_after_a_reload() {
    const SOURCE: &str = r#"component App
  view
    Child()
component Child
  state rows: number[MAX] = ITEMS
  view
    text `rows=${rows.length}`
"#;
    let old =
        boot(contract::compile(&SOURCE.replace("MAX", "").replace("ITEMS", "[1, 2, 3]")).unwrap());
    assert!(tree_texts(&old).contains("rows=3"));
    let bounded = contract::compile(&SOURCE.replace("MAX", "2").replace("ITEMS", "[1]")).unwrap();
    assert!(bounded.slots[0].late);
    let cold = boot(bounded.clone());
    let old_carry = old.carry();
    let old_val = old_carry
        .slots
        .iter()
        .find(|(n, _)| n.contains("rows"))
        .unwrap()
        .1
        .clone();
    assert!(!old_val.conforms(&bounded, bounded.slots[0].ty));
    let mut filtered = old_carry;
    filtered.slots.retain(|(name, val)| {
        bounded
            .slots
            .iter()
            .find(|s| bounded.str(s.name) == name)
            .is_some_and(|s| val.conforms(&bounded, s.ty))
    });
    let restarted = WebRunner::boot_carrying(
        bounded.redecode().unwrap(),
        (),
        WebDom::with_monospace(),
        Default::default(),
        "/",
        filtered,
    )
    .unwrap();
    assert!(tree_texts(&restarted).contains("rows=1"));
    assert_eq!(tree_texts(&restarted), tree_texts(&cold));
}

#[test]
fn retained_answers_must_fit_the_replacement_plan() {
    for fits in [true, false] {
        let mut old = boot(contract::compile(&REPLY.replace("MAX", "")).unwrap());
        let body = if fits {
            br#"[{"id":1},{"id":2}]"#.as_slice()
        } else {
            br#"[{"id":1},{"id":2},{"id":3}]"#.as_slice()
        };
        let ticket = old.take_requests().pop().unwrap().ticket;
        old.fulfill(ticket, reply(body)).unwrap();
        let previous = old.resource("size").unwrap().clone();
        let bounded = contract::compile(&REPLY.replace("MAX", "2")).unwrap();
        assert_eq!(previous.conforms(&bounded, bounded.resources[0].ty), fits);
        if !fits {
            let mut next = boot(bounded);
            assert_eq!(next.resource("size"), Some(&Value::list(vec![])));
            assert_eq!(next.take_requests().len(), 1);
        }
    }
}

fn reply(body: &[u8]) -> Outcome {
    Outcome::Response(Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    })
}

fn module_plan(maximum: &str, default: &str) -> Plan {
    let source = format!(
        "component App\n  resource rows = read() as shape number[{maximum}] else empty()\n  action reload\n    refresh rows\n  view\n    column\n      text rows.length.toString()\n      text (match failure(rows) {{ case some(why) => why.code, case none => \"ok\" }})\n"
    );
    let mut builder =
        exact_plan::builder::PlanBuilder::from_plan(contract::compile(&source).unwrap());
    let source = builder
        .plan()
        .sources
        .iter()
        .position(|row| builder.plan().str(row.name) == "read")
        .unwrap();
    builder.module(
        exact_plan::SourcesId(source as u32),
        ("rows", "@fixture/rows"),
        "read",
        false,
        true,
        "always",
        "",
        &format!(r#"{{"default":{default},"kept":true}}"#),
    );
    builder.finish().unwrap()
}

#[test]
fn a_native_module_reply_reports_shape_and_keeps_the_last_value() {
    let plan = module_plan("2", "[]");
    let ty = plan.resources[0].ty;
    let ok = Value::list(vec![Value::Number(4.0), Value::Number(5.0)]);
    let over = Value::list(vec![
        Value::Number(1.0),
        Value::Number(2.0),
        Value::Number(3.0),
    ]);
    assert!(ok.conforms(&plan, ty));
    assert!(!over.conforms(&plan, ty));
    let why = conformance_mismatch(&plan, &over, ty);
    assert!(
        why.contains("list length 3 exceeds the declared maximum 2"),
        "{why}"
    );
}

#[test]
fn a_kept_module_answer_is_refused_before_the_first_frame() {
    let wide = module_plan("", "[1,2,3]");
    let narrow = module_plan("2", "[4]");
    let kept = Value::list((1..=3).map(|i| Value::Number(f64::from(i))).collect());
    assert!(kept.conforms(&wide, wide.resources[0].ty));
    assert!(!kept.conforms(&narrow, narrow.resources[0].ty));
}

#[test]
fn an_oversized_carried_tab_panel_uses_its_own_initializer() {
    const SOURCE: &str = r#"routes nav back="back"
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
  state rows: number[MAX] = INITIAL
  view
    text `rows=${rows.length}`
"#;
    let compiled = |maximum, initializer| {
        contract::compile(
            &SOURCE
                .replace("MAX", maximum)
                .replace("INITIAL", initializer),
        )
        .unwrap()
    };
    let bounded = compiled("2", "[1]");
    let cold = boot(bounded.clone());
    let next = WebRunner::boot_carrying(
        bounded.clone(),
        (),
        WebDom::with_monospace(),
        Default::default(),
        "/",
        Carried::default(),
    )
    .unwrap();
    let tree = tree_texts(&next);
    assert!(tree.contains("rows=1"), "{tree}");
    assert_eq!(tree, tree_texts(&cold));
    let rows_slot = bounded
        .slots
        .iter()
        .find(|s| bounded.str(s.name).contains("rows"))
        .unwrap();
    assert!(
        Value::list(vec![Value::Number(1.0), Value::Number(2.0)]).conforms(&bounded, rows_slot.ty)
    );
    assert!(!Value::list(vec![
        Value::Number(1.0),
        Value::Number(2.0),
        Value::Number(3.0)
    ])
    .conforms(&bounded, rows_slot.ty));
}

#[test]
fn a_non_list_cannot_fill_a_bounded_list_of_options() {
    let source = r#"component App
  state rows: number[] = [1, 2, 3]
  state n = 0
  action measure(xs: option<number[]>[1])
    n = xs.map(x => 0).length
  view
    button press=measure(some(rows))
      text `${n}`
"#;
    let error = contract::compile(source).unwrap_err();
    assert_eq!(error.id, "type-argument", "{error:?}");
}

#[test]
fn a_handler_binding_preserves_the_declared_maximum() {
    let source = r#"component App
  state rows: number[DECL] = [1, 2]
  state n = 0
  action take(xs: number[2])
    n = xs.length
  view
    button press=take(rows)
      text `${n}`
"#;
    for declaration in ["", "3"] {
        let error = contract::compile(&source.replace("DECL", declaration)).unwrap_err();
        assert_eq!(error.id, "type-argument", "{error:?}");
    }
    let plan = contract::compile(&source.replace("DECL", "2")).unwrap();
    let three = Value::list(vec![Value::Number(0.0); 3]);
    let param_ty = plan
        .param(
            plan.action(exact_plan::ActionsId(0))
                .params
                .iter()
                .next()
                .unwrap(),
        )
        .ty;
    assert!(!three.conforms(&plan, param_ty));
    let runner = boot(plan);
    assert_eq!(runner.slot("n"), Some(&Value::Number(0.0)));
}

const SHARED: &str = r#"component App
  state left: number[2] = [1]
  state right: number[2] = [2, 3]
  state nested: number[2][OUTER] = [[1, 2], [3, 4], [5, 6]]
  view
    Pair(left=left, right=right, nested=nested)
component Pair
  props
    left: number[2]
    right: number[2]
    nested: number[2][OUTER]
  derive result = EXPR
  view
    text `${result.length}`
"#;

#[test]
fn a_shared_concat_derive_settles_with_the_sum_of_its_bounds() {
    shared_bound("3", "left.concat(right)", Some(4));
}

#[test]
fn a_shared_flat_derive_settles_with_the_product_or_no_bound() {
    shared_bound("3", "nested.flat()", Some(6));
    shared_bound("", "nested.flat()", None);
}

fn shared_bound(outer: &str, expression: &str, expected: Option<u32>) {
    let plan =
        contract::compile(&SHARED.replace("OUTER", outer).replace("EXPR", expression)).unwrap();
    let derive = plan
        .derives
        .iter()
        .find(|row| row.unsettled && plan.str(row.name).contains("result"))
        .expect("a shared instance expression emitted by the lowerer");
    assert_eq!(
        plan.list_maximum(derive.ty).map(|n| n.get()),
        expected,
        "{expression}"
    );
    boot(plan);
}

#[test]
fn list_admission_checks_returns_props_fields_and_wrappers() {
    let source = r#"shape Record
  values: option<number[2]>

fn keep(flag: bool, small: number[1], large: number[3]): option<number[2]> =
  RETURN
component App
  state small: number[1] = [1]
  state large: number[3] = [1, 2, 3]
  state flag = true
  derive result = keep(flag, small, large)
  derive record = Record(values=FIELD)
  view
    column
      Child(rows=PROP)
      text (match result { case some(xs) => xs.length.toString(), case none => "" })
      text (match record.values { case some(xs) => xs.length.toString(), case none => "" })
component Child
  props
    rows: number[2]
  view
    text rows.length.toString()
"#;
    for (ret, field, prop, error) in [
        ("flag ? some(small) : none", "some(small)", "small", None),
        (
            "flag ? some(small) : some(large)",
            "none",
            "small",
            Some("type-fn-return"),
        ),
        ("none", "some(large)", "small", Some("type-argument")),
        ("none", "none", "flag ? small : large", Some("type-prop")),
    ] {
        let input = source
            .replace("RETURN", ret)
            .replace("FIELD", field)
            .replace("PROP", prop);
        let result = contract::compile(&input);
        assert_eq!(
            result.as_ref().err().map(|err| err.id.as_str()),
            error,
            "{input}\n{result:?}"
        );
    }
}

#[test]
fn a_called_action_preserves_the_declared_maximum() {
    let source = r#"component App
  state rows: number[CAP] = VALUES
  state n = 0
  action take(xs: number[2])
    n = xs.length
  action run
    take(rows)
  view
    button press=run
      text n.toString()
"#;
    let app = |cap, values| source.replace("CAP", cap).replace("VALUES", values);
    let error = contract::compile(&app("", "[1, 2, 3]")).unwrap_err();
    assert_eq!(error.id, "type-argument", "{error:?}");

    let mut runner = boot(contract::compile(&app("2", "[1, 2]")).unwrap());
    assert_eq!(runner.slot("n"), Some(&Value::Number(0.0)));
    runner.act("run", vec![]).unwrap();
    assert_eq!(runner.slot("n"), Some(&Value::Number(2.0)));
}

#[test]
fn a_typed_write_proves_list_bounds_beneath_items() {
    let source = r#"component App
  state rows: string[2][] = []
  state draft = "a,b,c"
  action save
    rows = [ITEM]
  view
    button press=save
      text rows.length.toString()
"#;
    let item = "draft.split(\",\")";
    let error = contract::compile(&source.replace("ITEM", item)).unwrap_err();
    assert_eq!(error.id, "type-assign", "{error:?}");
    let mut runner =
        boot(contract::compile(&source.replace("ITEM", &format!("{item}.slice(0, 2)"))).unwrap());
    runner.act("save", vec![]).unwrap();
    assert_eq!(
        runner.slot("rows"),
        Some(&Value::list(vec![Value::list(vec![
            Value::str("a"),
            Value::str("b")
        ])])),
    );
}

#[test]
fn a_snapshot_refresh_names_the_bounded_field_in_its_refusal() {
    let widget = contract::Widget {
        kind: "card".into(),
        title: None,
        description: None,
        families: vec!["systemSmall".into()],
        watch_families: vec![],
        component: "Card".into(),
        props: "Props".into(),
        refresh: "refresh".into(),
        requires_secrets: false,
        preview: serde_json::json!({"values": []}),
        configuration: None,
    };
    let plan = contract::snapshot::compile(
        "shape Props\n  values: number[2]\ncomponent Card\n  props\n    values: number[2]\n  view\n    text values.length.toString()\n",
        &widget,
    )
    .unwrap();
    let props_ty = plan.slots[0].ty;
    let entry = |count| Value::record(vec![Value::list(vec![Value::Number(1.0); count])]);
    assert!(entry(2).conforms(&plan, props_ty));
    assert!(!entry(3).conforms(&plan, props_ty));
    let error = conformance_mismatch(&plan, &entry(3), props_ty);
    assert!(
        error.contains(".values: list length 3 exceeds the declared maximum 2"),
        "{error}"
    );
}

#[test]
fn a_deferred_mutation_answer_names_the_bounded_list_in_its_refusal() {
    let plan = contract::compile(
        r#"component App
  mutation saved as shape number[2]
  action save
    send saved = post()
  view
    text pending(saved).toString()
"#,
    )
    .unwrap();
    let mut_ty = plan.mutations[0].ty;
    for count in [2, 3] {
        let value = Value::list(vec![Value::Number(1.0); count]);
        if count == 2 {
            assert!(value.conforms(&plan, mut_ty));
        } else {
            assert!(!value.conforms(&plan, mut_ty));
            let why = conformance_mismatch(&plan, &value, mut_ty);
            assert!(
                why.contains("list: list length 3 exceeds the declared maximum 2"),
                "{why}"
            );
        }
    }
}

#[test]
fn runtime_admission_table_names_registered_checks() {
    use std::{fs, path::Path};

    let document = include_str!("../../../llp/1172.024-verifiability-at-full-speed.rfc.md");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let registered = |file: &str, name: &str| {
        let Ok(source) = fs::read_to_string(root.join(file)) else {
            return false;
        };
        if file.ends_with(".rs") {
            let mut lines = source.lines().map(str::trim);
            while let Some(line) = lines.next() {
                if line == "#[test]"
                    && lines
                        .by_ref()
                        .find(|line| !line.starts_with("#["))
                        .and_then(|line| line.strip_prefix("fn "))
                        .and_then(|line| line.split_once('('))
                        .is_some_and(|(function, _)| function == name)
                {
                    return true;
                }
            }
            return false;
        }
        source.lines().map(str::trim_start).any(|line| {
            let declaration = line.strip_prefix("test(").or_else(|| {
                let (_, arguments) = line.strip_prefix("test.skipIf(")?.split_once(")(")?;
                Some(arguments)
            });
            let Some(declaration) = declaration else {
                return false;
            };
            if declaration.starts_with('\'') || declaration.starts_with('"') {
                return declaration[1..]
                    .split_once(&declaration[..1])
                    .is_some_and(|(title, _)| title == name);
            }
            let Some((mode, title)) = name.split_once(' ') else {
                return false;
            };
            matches!(mode, "release" | "development")
                && declaration
                    .strip_prefix('`')
                    .and_then(|template| {
                        template.strip_prefix("${mode} ").or_else(|| {
                            template.strip_prefix("${dev ? 'development' : 'release'} ")
                        })
                    })
                    .and_then(|template| template.split_once('`'))
                    .is_some_and(|(registered_title, _)| registered_title == title)
        })
    };

    let rows = document
        .lines()
        .skip_while(|line| {
            line.trim() != "| Executor | Runtime entry | Enforcing function | Test |"
        })
        .skip(2)
        .take_while(|line| line.trim_start().starts_with('|'));
    let mut count = 0;
    let mut missing = Vec::new();
    for row in rows {
        count += 1;
        let cell = row.split('|').nth(4).expect("the row names a test").trim();
        let (file, test) = cell.trim_matches('`').split_once('#').expect("file#test");
        if !registered(file, test) {
            missing.push(cell);
        }
    }
    assert!(
        count >= 30,
        "the runtime admission table has only {count} rows"
    );
    assert!(missing.is_empty(), "unregistered tests: {missing:?}");
    let carrier_source = include_str!("../../../web/src/list_maximum.rs");
    let carriers = carrier_source
        .split_once("enum Carrier {")
        .expect("static web carrier declarations")
        .1
        .split_once('}')
        .expect("end of carrier declarations")
        .0;
    let uncovered: Vec<_> = carriers
        .lines()
        .filter_map(|line| line.trim().strip_suffix(','))
        .filter(|carrier| !document.contains(&format!("`Carrier::{carrier}`")))
        .collect();
    assert!(uncovered.is_empty(), "unlisted web carriers: {uncovered:?}");

    let file = "contract/cli/tests/list_maximum.rs";
    assert!(registered(
        file,
        "a_host_action_argument_is_refused_before_its_action_runs"
    ));
    assert!(!registered(
        file,
        "a_host_action_argument_is_refused_before_its_action_runs_seed"
    ));
}
