use exact_kernel::Kernel;
use exact_plan::{Plan, Value};
use exact_runner::{runner::RunnerError, Outcome, Response, Runner};

fn action(body: &str) -> String {
    format!(
        "component App\n  state rows: number[2] = [1]\n  state attempted = false\n  action write(xs: number[])\n    attempted = true\n    rows = {body}\n  view\n    text `\u{24}{{rows.length}}`\n"
    )
}

fn boot(plan: Plan) -> Runner<()> {
    Runner::boot(
        plan.redecode().unwrap(),
        (),
        Kernel::with_monospace(),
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

    let mut runner = boot(contract::compile(&action("rows.concat(xs)")).unwrap());
    let before = exact_runner::agent::state(&runner);
    let violation = runner.act(
        "write",
        vec![Value::list(vec![Value::Number(2.0), Value::Number(3.0)])],
    );
    assert!(matches!(violation, Err(RunnerError::SlotType { slot }) if slot == "rows"));
    assert_eq!(exact_runner::agent::state(&runner), before);

    runner
        .act("write", vec![Value::list(vec![Value::Number(2.0)])])
        .unwrap();
    assert_eq!(runner.slot("attempted"), Some(&Value::Bool(true)));
    assert_eq!(
        runner.slot("rows"),
        Some(&Value::list(vec![Value::Number(1.0), Value::Number(2.0)]))
    );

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
    let shaped = exact_runner::runner::decode_source_reply(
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
    assert!(carry
        .store
        .iter()
        .any(|(name, value)| name.ends_with(".rows") && value == b"[1,2,3]"));
    let bounded = saved("2").replace("rows = [1, 2, 3]", "rows = [2]");
    let plan = contract::compile(&bounded).unwrap();
    for carrying in [true, false] {
        let mut input = carry.clone();
        if !carrying {
            input.slots.clear();
        }
        let runner = Runner::boot_carrying(
            plan.redecode().unwrap(),
            (),
            Kernel::with_monospace(),
            &input,
            Default::default(),
            "/",
        )
        .unwrap();
        assert_eq!(
            runner.slot("rows"),
            Some(&Value::list(vec![Value::Number(1.0)]))
        );
    }
}

#[test]
fn a_host_action_argument_is_refused_before_its_action_runs() {
    let source = action("xs").replace("xs: number[]", "xs: number[2]");
    let mut runner = boot(contract::compile(&source).unwrap());
    let before = exact_runner::agent::state(&runner);
    let refused = runner.act("write", vec![Value::list(vec![Value::Number(0.0); 3])]);
    assert!(matches!(
        refused,
        Err(RunnerError::ArgumentType { action, param }) if action == "write" && param == "xs"
    ));
    assert_eq!(exact_runner::agent::state(&runner), before);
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
    assert!(exact_runner::surface_record::decode(&plan, ty, Some(r#"{"rows":[1,2]}"#)).is_ok());
    let refused =
        exact_runner::surface_record::decode(&plan, ty, Some(r#"{"rows":[1,2,3]}"#)).unwrap_err();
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
                kind: exact_runner::FailureKind::Aborted,
                message: "request aborted".into(),
            },
            "error",
        ),
    ] {
        runner.act("save", vec![]).unwrap();
        let ticket = runner.take_requests().pop().unwrap().ticket;
        runner.fulfill(ticket, outcome).unwrap();
        let state = exact_runner::agent::state(&runner);
        assert!(state.contains("saved"), "{state:?}");
        assert_eq!(
            runner.slot("saved"),
            Some(&Value::some(Value::list(vec![
                Value::Number(1.0),
                Value::Number(2.0)
            ])))
        );
        let tree = exact_runner::agent::tree(&runner);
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
    text `${tags.length}`
"#;
    let plan = contract::compile(source).unwrap().redecode().unwrap();
    for (launch, accepted) in [("/?tags=a%2Cb", true), ("/?tags=a%2Cb%2Cc", false)] {
        let mut runner = Runner::boot(
            plan.clone(),
            (),
            Kernel::with_monospace(),
            Default::default(),
            launch,
        )
        .unwrap();
        let change = runner.act("capture", vec![]);
        assert_eq!(change.is_ok(), accepted, "{change:?}");
        let expected = if accepted {
            vec![Value::str("a"), Value::str("b")]
        } else {
            vec![]
        };
        assert_eq!(runner.slot("tags"), Some(&Value::list(expected)));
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
    let mut restarted = Runner::boot_checkpoint(
        plan,
        (),
        Kernel::with_monospace(),
        &checkpoint,
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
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
    assert!(exact_runner::agent::tree(&old).contains("rows=3"));
    let bounded = contract::compile(&SOURCE.replace("MAX", "2").replace("ITEMS", "[1]")).unwrap();
    assert!(bounded.slots[0].late);
    let cold = boot(bounded.clone());
    let restarted = Runner::boot_carrying(
        bounded.redecode().unwrap(),
        (),
        Kernel::with_monospace(),
        &old.carry(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert!(exact_runner::agent::tree(&restarted).contains("rows=1"));
    assert_eq!(
        exact_runner::agent::tree(&restarted),
        exact_runner::agent::tree(&cold)
    );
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
        let carry = old.carry();
        let previous = old.resource("size").unwrap();
        assert_eq!(carry.resources[0].3, *previous);
        let mut next = Runner::boot_carrying(
            contract::compile(&REPLY.replace("MAX", "2")).unwrap(),
            (),
            Kernel::with_monospace(),
            &carry,
            Default::default(),
            "/",
        )
        .unwrap();
        if fits {
            assert_eq!(next.resource("size"), Some(previous));
            assert!(next.take_requests().is_empty());
        } else {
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
    let mut runner = boot(module_plan("2", "[]"));
    runner.bind_extensions(&["rows"], &[]);
    for (body, expected) in [
        (b"[4,5]".as_slice(), "ok"),
        (b"[1,2,3]".as_slice(), "shape"),
    ] {
        runner.act("reload", vec![]).unwrap();
        let requests = runner.take_requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].request.is_native());
        runner.fulfill(requests[0].ticket, reply(body)).unwrap();
        let tree = exact_runner::agent::tree(&runner);
        assert!(tree.contains(expected), "{tree}");
        assert_eq!(
            runner.resource("rows"),
            Some(&Value::list(vec![Value::Number(4.0), Value::Number(5.0)]))
        );
    }
    assert!(runner
        .journal()
        .any(|line| line.contains("list length 3 exceeds the declared maximum 2")));
}

#[test]
fn a_kept_module_answer_is_refused_before_the_first_frame() {
    let old = boot(module_plan("", "[1,2,3]"));
    assert_eq!(
        old.resource("rows"),
        Some(&Value::list(
            (1..=3).map(|i| Value::Number(f64::from(i))).collect()
        ))
    );
    let snapshot = old.store().snapshot();
    assert_eq!(snapshot.len(), 1, "{snapshot:?}");
    let next = Runner::boot_stored(
        module_plan("2", "[4]"),
        (),
        Kernel::with_monospace(),
        snapshot,
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(
        next.resource("rows"),
        Some(&Value::list(vec![Value::Number(4.0)]))
    );
    assert!(next
        .journal()
        .any(|line| line.contains("did not use its kept answer")));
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
    for (initial, expected) in [("[1,2]", "rows=2"), ("[1,2,3]", "rows=1")] {
        let old = boot(compiled("", initial));
        let carry = old.carry();
        assert_eq!(carry.panels.len(), 1, "{carry:?}");
        assert_eq!(carry.panels[0].0, "panel-first");
        let next = Runner::boot_carrying(
            bounded.clone(),
            (),
            Kernel::with_monospace(),
            &carry,
            Default::default(),
            "/",
        )
        .unwrap();
        let tree = exact_runner::agent::tree(&next);
        assert!(tree.contains(expected), "{tree}");
        if initial == "[1,2,3]" {
            assert_eq!(tree, exact_runner::agent::tree(&cold));
        }
    }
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
    let mut runner = boot(contract::compile(&source.replace("DECL", "2")).unwrap());
    let three = Value::list(vec![Value::Number(0.0); 3]);
    assert!(runner.act("take", vec![three]).is_err());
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

struct RowsReply {
    ready: bool,
    value: Value,
}

impl exact_runner::DataSource for RowsReply {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, exact_runner::DataError> {
        Ok(self.value.clone())
    }

    fn ready(&self) -> bool {
        self.ready
    }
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
    let timeline = |count| {
        Value::list(vec![Value::record(vec![
            Value::Number(1.0),
            Value::record(vec![Value::list(vec![Value::Number(1.0); count])]),
        ])])
    };
    let mut runner = Runner::boot(
        plan,
        RowsReply {
            ready: true,
            value: timeline(2),
        },
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let refresh = |runner: &mut Runner<RowsReply>| {
        runner.snapshot_timeline(
            1.0,
            vec![],
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            |_, _| panic!("a synchronous snapshot makes no request"),
        )
    };
    assert!(refresh(&mut runner).is_ok());
    runner.data().value = timeline(3);
    let error = refresh(&mut runner).unwrap_err();
    assert!(
        error.contains(".values: list length 3 exceeds the declared maximum 2"),
        "{error}"
    );
    runner.data().value = timeline(2);
    assert!(refresh(&mut runner).is_ok());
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
    for count in [2, 3] {
        let value = Value::list(vec![Value::Number(1.0); count]);
        let mut runner = Runner::boot(
            plan.redecode().unwrap(),
            RowsReply {
                ready: false,
                value: value.clone(),
            },
            Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap();
        runner.act("save", vec![]).unwrap();
        assert_eq!(runner.slot("saved"), Some(&Value::Option(None)));
        runner.data().ready = true;
        runner
            .data_ready()
            .unwrap()
            .expect("settles the deferred mutation");
        if count == 2 {
            assert_eq!(runner.slot("saved"), Some(&Value::some(value)));
        } else {
            assert_eq!(runner.slot("saved"), Some(&Value::Option(None)));
            let journal = runner.journal().collect::<Vec<_>>();
            assert!(journal.iter().any(|line| line.contains("list: list length 3 exceeds the declared maximum 2")), "{journal:?}");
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
