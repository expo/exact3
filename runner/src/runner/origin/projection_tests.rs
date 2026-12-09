use super::*;
use crate::Outcome;
use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::TypeKind;

#[derive(Default)]
struct Stream {
    origin: Option<OriginState>,
}

impl Stream {
    fn origin_hooks() -> OriginHooks<Self> {
        OriginHooks::new(
            |_| CaptureEntry::PLAIN,
            |source: &Self| source.origin.as_ref(),
            |source: &mut Self| source.origin.as_mut(),
        )
    }

    fn selection() -> RunnerSelection<Self> {
        RunnerSelection::from(RunnerLinks::ALL).with_origin_hooks(Some(Self::origin_hooks()))
    }
}

impl DataSource for Stream {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!("the fixture answers with a stream")
    }

    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        Ok(Answer::stream(crate::Request::get(
            "https://example.test/heading",
        )))
    }

    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        let Outcome::Message(message) = outcome else {
            panic!("expected a stream message");
        };
        Ok(Value::str(&message.data).into())
    }
}

#[test]
fn an_equal_reply_preserves_status_captured_without_a_kernel_root() {
    let plan = contract::compile(
        r#"component App
  state zero = 1
  state window = [""]
  state collectionPending = false
  state collectionCurrent = false
  state collectionFailure = ""
  resource label = heading() as shape string else empty()
  view
    column
      if pending(label)
        text "pending"
      else
        for i in range(1 / zero) key=i
          text label
"#,
    )
    .unwrap();
    let slot = |name| {
        SlotsId(
            plan.slots
                .iter()
                .position(|row| plan.str(row.name) == name)
                .unwrap() as u32,
        )
    };
    let zero = slot("zero");
    let window = slot("window");
    let declaration = Declaration {
        name: "notes".into(),
        shape: exact_plan::TypesId(0),
        key: exact_plan::FieldsId(0),
        authority: 0,
        order: vec![],
        region: exact_plan::RegionsId(0),
        pitch: 48.,
        pending: slot("collectionPending"),
        current: slot("collectionCurrent"),
        failure: slot("collectionFailure"),
        sites: vec![],
        entities: vec![],
        served: None,
    };
    let mut runner = Runner::boot_fresh_with_delivery_linked(
        Stream::selection(),
        plan,
        Stream::default(),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    let [work]: [_; 1] = runner.take_requests().try_into().unwrap();
    let message = |id: &str| {
        Outcome::Message(crate::Message {
            id: id.into(),
            data: "same".into(),
            ..Default::default()
        })
    };
    assert!(runner.fulfill(work.ticket, message("1")).unwrap().is_some());
    assert!(!runner.resources[0].pending);

    runner.data.origin = Some(OriginState::new(
        declaration,
        window,
        0,
        Default::default(),
        384.,
        1,
        Draws::Replay(Default::default()),
    ));
    runner
        .origin_mut()
        .unwrap()
        .owe(vec![(zero, Value::Number(0.))]);
    let mounted = std::mem::replace(&mut runner.kernel, Kernel::with_monospace());
    assert!(runner.kernel().arena().roots().is_empty());
    let refused = runner.origin_publish().unwrap_err();
    assert!(format!("{refused:?}").contains("RangeCount"), "{refused:?}");
    assert!(runner.kernel().arena().roots().is_empty());
    assert_eq!(runner.slot("zero"), Some(&Value::Number(1.)));
    assert_eq!(runner.origin().unwrap().counts().publications, 1);
    runner.kernel = mounted;

    let target = Target::Resource(0);
    let before = runner.reply_value(target).cloned();
    assert!(runner.fulfill(work.ticket, message("2")).unwrap().is_some());
    assert!(!runner.resources[0].pending);
    assert_eq!(runner.reply_value(target), Some(&Value::str("same")));
    assert!(runner.origin_reply_status().is_some());
    let changed = runner.origin_reply_status_changed()
        || !crate::compare::equivalent_opt(&before, &runner.reply_value(target).cloned());
    if runner.origin_turn_ended(true, changed) {
        let _ = runner.origin_publish();
    }
    assert_eq!(runner.origin().unwrap().counts().publications, 1);
    assert_eq!(runner.slot("zero"), Some(&Value::Number(1.)));

    runner.resources[0].pending = true;
    assert!(runner.origin_reply_status_changed());
}

/// The state every runner below declares beside its own rows.
const HEAD: &str = r#"component App
  state zero = 1
  state ready = false
  state window = [""]
  state collectionPending = false
  state collectionCurrent = false
  state collectionFailure = ""
  resource label = heading() as shape string else empty()
"#;

fn slot_of(plan: &Plan, name: &str) -> SlotsId {
    let at = plan.slots.iter().position(|row| plan.str(row.name) == name);
    SlotsId(at.unwrap_or_else(|| panic!("slot {name}")) as u32)
}

/// A runner over `HEAD` and `rows`, with an origin collection that owes nothing yet, and
/// the request its `label` resource made at boot.
fn origin_runner(rows: &str) -> (Runner<Stream>, u64) {
    let plan = contract::compile(&format!("{HEAD}{rows}")).unwrap();
    let slot = |name| slot_of(&plan, name);
    let declaration = Declaration {
        name: "notes".into(),
        shape: exact_plan::TypesId(0),
        key: exact_plan::FieldsId(0),
        authority: 0,
        order: vec![],
        region: exact_plan::RegionsId(0),
        pitch: 48.,
        pending: slot("collectionPending"),
        current: slot("collectionCurrent"),
        failure: slot("collectionFailure"),
        sites: vec![],
        entities: vec![],
        served: None,
    };
    let window = slot("window");
    let stream = Stream::default();
    let kernel = Kernel::with_monospace();
    let mut runner = Runner::boot_fresh_with_delivery_linked(
        Stream::selection(),
        plan,
        stream,
        kernel,
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    let requests = runner.take_requests();
    let label = requests.into_iter().find(|r| r.target == "label").unwrap();
    let draws = Draws::Replay(Default::default());
    let state = OriginState::new(declaration, window, 0, Default::default(), 384., 1, draws);
    runner.data.origin = Some(state);
    (runner, label.ticket)
}

/// Publish `writes` as owed and return the refusal, with the label still pending.
fn refuse_owed(runner: &mut Runner<Stream>, writes: &[(&str, Value)]) -> String {
    let owed = writes
        .iter()
        .map(|(name, value)| (slot_of(&runner.plan, name), value.clone()))
        .collect();
    runner.origin_mut().unwrap().owe(owed);
    let refused = format!("{:?}", runner.origin_publish().unwrap_err());
    assert!(runner.resources[0].pending, "the label is still asked");
    assert!(runner.origin_reply_status().is_some());
    assert!(!runner.origin_reply_status_changed());
    refused
}

fn label_message(runner: &mut Runner<Stream>, ticket: u64) {
    let message = Outcome::Message(crate::Message {
        id: "1".into(),
        data: "same".into(),
        ..Default::default()
    });
    assert!(runner.fulfill(ticket, message).unwrap().is_some());
    assert!(!runner.resources[0].pending);
}

/// The projection reads `pending(detail)`, and `detail` was asked only because its gate read
/// `pending(label)` inside the refused settlement: the rollback leaves `detail` as it was, so
/// the label's reply is what lets the publication stand.
#[test]
fn a_resource_status_read_keeps_its_gate_status_reads() {
    let (mut runner, label) = origin_runner(
        r#"  resource detail = detail() when ready && pending(label) as shape string else empty()
  view
    column
      if pending(detail)
        for i in range(1 / zero) key=i
          text "never"
"#,
    );
    let owed = [("ready", Value::Bool(true)), ("zero", Value::Number(0.))];
    let refused = refuse_owed(&mut runner, &owed);
    assert!(refused.contains("RangeCount"), "{refused}");
    assert!(
        !runner.resources[1].pending,
        "the rollback keeps detail unasked"
    );
    label_message(&mut runner, label);
    assert!(runner.origin_reply_status_changed());
}

/// A gated resource's argument runs only while its gate holds: a refused argument keeps the
/// gate's status reads.
#[test]
fn a_refused_gated_argument_keeps_its_gate_status_reads() {
    let (mut runner, label) = origin_runner(
        r#"  resource detail = detail(range(1 / zero)) when ready && pending(label) as shape string else empty()
  view
    text label
"#,
    );
    let owed = [("ready", Value::Bool(true)), ("zero", Value::Number(0.))];
    let refused = refuse_owed(&mut runner, &owed);
    assert!(refused.contains("RangeCount"), "{refused}");
    label_message(&mut runner, label);
    assert!(runner.origin_reply_status_changed());
}

/// A `for` key that is no key refuses the update: the key's status reads are kept.
#[test]
fn an_invalid_for_key_keeps_its_status_reads() {
    let (mut runner, label) = origin_runner(
        r#"  view
    column
      for i in range(2) key=(pending(label) ? i / zero : i)
        text "row"
"#,
    );
    let refused = refuse_owed(&mut runner, &[("zero", Value::Number(0.))]);
    assert!(refused.contains("KeyKind"), "{refused}");
    label_message(&mut runner, label);
    assert!(runner.origin_reply_status_changed());
}

/// A family member's argument refuses, and its element came from a list that reads
/// `pending(label)`: the refusal keeps the list's status read.
#[test]
fn a_refused_member_argument_keeps_its_family_lists_status_reads() {
    let (mut runner, label) = origin_runner(
        r#"  state ids: string[] = ["a"]
  resource details = detail(u, range(1 / zero)) for u in (pending(label) ? ids : ids) as shape string
  view
    text label
"#,
    );
    let refused = refuse_owed(&mut runner, &[("zero", Value::Number(0.))]);
    assert!(refused.contains("RangeCount"), "{refused}");
    label_message(&mut runner, label);
    assert!(runner.origin_reply_status_changed());
}

/// An owed publication lists `a` and `b`, and `b`'s argument refuses. Only `a`'s key reads
/// `pending(label)`: the equal reply gives `a` the key `b` had, so `a`, whose argument
/// stands, makes the shared request, and the owed rows publish.
#[test]
fn a_refused_member_argument_keeps_its_earlier_elements_key_status_reads() {
    let (mut runner, label) = origin_runner(
        r#"  state ids: string[] = []
  resource details = detail(range(u == "b" ? 1 / zero : 1)) for u in ids key=(u == "a" && pending(label) ? "a" : "b") as shape string
  view
    text label
"#,
    );
    let ids = Value::list(vec![Value::str("a"), Value::str("b")]);
    let owed = [("ids", ids.clone()), ("zero", Value::Number(0.))];
    let refused = refuse_owed(&mut runner, &owed);
    assert!(refused.contains("RangeCount"), "{refused}");
    assert_eq!(runner.slot("ids"), Some(&Value::list(vec![])));
    label_message(&mut runner, label);
    assert!(runner.origin_reply_status_changed());
    assert!(runner.origin_turn_ended(true, true));
    runner.origin_publish().unwrap();
    assert_eq!(runner.slot("ids"), Some(&ids));
    assert_eq!(runner.slot("zero"), Some(&Value::Number(0.)));
}

/// A refused view reads `pending(details)`, a family whose key reads `pending(label)`: the
/// trace walks the family's list and the key of each element it lists.
#[test]
fn a_family_status_read_keeps_its_member_keys_status_reads() {
    let (mut runner, label) = origin_runner(
        r#"  state ids: string[] = ["a", "b"]
  resource details = detail(u) for u in ids key=(pending(label) ? u : u) as shape string
  view
    column
      if pending(details)
        for i in range(1 / zero) key=i
          text "never"
"#,
    );
    let refused = refuse_owed(&mut runner, &[("zero", Value::Number(0.))]);
    assert!(refused.contains("RangeCount"), "{refused}");
    label_message(&mut runner, label);
    assert!(runner.origin_reply_status_changed());
}

/// A refused view reads the last of `length` cached derives, the first of which reads
/// `pending(label)`: the chain is walked to its end at 70 and at 560 derives.
#[test]
fn a_long_cached_derive_chain_keeps_its_first_status_read() {
    for length in [70, 560] {
        let mut rows = String::from("  derive d0 = pending(label) ? 1 : 0\n");
        for k in 1..length {
            rows += &format!("  derive d{k} = d{} + 1\n", k - 1);
        }
        let last = length - 1;
        rows += &format!(
            "  view\n    column\n      if d{last} >= 0\n        for i in range(1 / zero) key=i\n          text \"never\"\n"
        );
        let (mut runner, label) = origin_runner(&rows);
        let refused = refuse_owed(&mut runner, &[("zero", Value::Number(0.))]);
        assert!(refused.contains("RangeCount"), "{refused}");
        label_message(&mut runner, label);
        assert!(runner.origin_reply_status_changed(), "{length} derives");
    }
}

/// A plan with no resource or mutation reads no reply status: its publication records no
/// reads, whatever the host links.
#[test]
fn a_plan_without_requests_records_no_reply_status() {
    let plan = contract::compile(
        r#"component App
  state zero = 1
  state window = [""]
  state collectionPending = false
  state collectionCurrent = false
  state collectionFailure = ""
  view
    column
      for i in range(1 / zero) key=i
        text "row"
"#,
    )
    .unwrap();
    let slot = |name| slot_of(&plan, name);
    let declaration = Declaration {
        name: "notes".into(),
        shape: exact_plan::TypesId(0),
        key: exact_plan::FieldsId(0),
        authority: 0,
        order: vec![],
        region: exact_plan::RegionsId(0),
        pitch: 48.,
        pending: slot("collectionPending"),
        current: slot("collectionCurrent"),
        failure: slot("collectionFailure"),
        sites: vec![],
        entities: vec![],
        served: None,
    };
    let (window, zero) = (slot("window"), slot("zero"));
    let stream = Stream::default();
    let mut runner = Runner::boot_fresh_with_delivery_linked(
        Stream::selection(),
        plan,
        stream,
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert!(runner.request_entry.is_some(), "every link is selected");
    let draws = Draws::Replay(Default::default());
    let state = OriginState::new(declaration, window, 0, Default::default(), 384., 1, draws);
    runner.data.origin = Some(state);
    assert!(runner.begin_projection_reads().is_none());
    runner
        .origin_mut()
        .unwrap()
        .owe(vec![(zero, Value::Number(0.))]);
    assert!(runner.origin_publish().is_err());
    assert!(runner.origin_reply_status().is_none());
    assert!(!runner.origin_reply_status_changed());
}

/// A trace's unsettled derive calls stay within the VM's bound for one evaluation.
fn within_call_bound(calls: usize) -> bool {
    calls <= CALLS + 1
}

/// The root of a DAG of `levels` unsettled derives, each reading the one below it twice,
/// traced under `limit`: the calls taken and the trace's result.
fn unsettled_dag(levels: u32, limit: usize) -> (usize, Result<crate::vm::Outcome, Trap>) {
    let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
    let ty = b.primitive(TypeKind::Number);
    let code = b.constant(&Value::Number(1.0));
    let mut d = b.derive("base", ty, code);
    b.set_derive_unsettled(d, None);
    for i in 1..levels {
        let mut body = Asm::default();
        body.load_derive(d).load_derive(d).simple(Opcode::Add);
        let code = b.code(body);
        d = b.derive(&format!("d{i}"), ty, code);
        b.set_derive_unsettled(d, None);
    }
    let mut root = Asm::default();
    root.load_derive(d);
    let root = b.code(root);
    let plan = b.finish().unwrap();
    let strings = crate::vm::intern(&plan);
    let env = test_env(&plan, &strings, &[], &[]);
    let reads = ProjectionReads::new(trace_projection_reads);
    let trace = Trace::new(&reads, None, limit);
    let result = trace.run(root, &env);
    (trace.calls.get(), result)
}

fn test_env<'a>(
    plan: &'a Plan,
    strings: &'a crate::vm::Strings,
    derives: &'a [Option<Value>],
    pending: &'a [bool],
) -> Env<'a> {
    Env {
        demand: None,
        plan,
        strings,
        router: None,
        lists: None,
        format: None,
        geometry: None,
        slots: &[],
        derives,
        resources: (&[]).into(),
        params: &[],
        frames: &[],
        now_ms: 0.0,
        pending_resources: pending.into(),
        current_resources: (&[]).into(),
        failed_resources: (&[]).into(),
        failed_why: (&[]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[]).into(),
    }
}

/// The trace shares one count of unsettled derive calls, so a DAG whose calls double at each
/// level stops at the VM's bound: 5 levels take 31 calls, 40 levels stop at the bound.
#[test]
fn an_unsettled_derive_dag_stops_at_the_call_limit() {
    let (calls, result) = unsettled_dag(5, CALLS);
    assert_eq!(
        (calls, result.map(|o| o.value)),
        (31, Ok(Value::Number(16.)))
    );
    let (calls, result) = unsettled_dag(40, CALLS);
    assert!(within_call_bound(calls), "{calls} calls");
    assert_eq!(calls, CALLS + 1);
    assert!(matches!(result, Err(Trap::CallLimit { .. })), "{result:?}");
}

/// The seed: a trace whose calls are not shared takes every call of the DAG, and the bound
/// refuses it at 18 levels.
#[test]
fn seeded_unbounded_trace_calls_are_refused() {
    let (calls, result) = unsettled_dag(18, usize::MAX);
    assert_eq!(calls, (1 << 18) - 1);
    assert!(result.is_ok());
    assert!(!within_call_bound(calls));
}

/// Each cached derive of a chain is walked once, from the top, so the first derive's status
/// read survives a chain far past the call depth: `n` bodies walked at 70 and at 560.
#[test]
fn a_cached_chain_is_walked_once_per_derive() {
    for length in [70u32, 560] {
        let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
        let ty = b.primitive(TypeKind::Number);
        let label = b.resource("label", "label", &[], ty, None);
        let mut first = Asm::default();
        first.pending_resource(label);
        let code = b.code(first);
        let mut d = b.derive("d0", ty, code);
        for k in 1..length {
            let mut body = Asm::default();
            body.load_derive(d);
            let code = b.code(body);
            d = b.derive(&format!("d{k}"), ty, code);
        }
        let mut root = Asm::default();
        root.load_derive(d).load_derive(d).simple(Opcode::Add);
        let root = b.code(root);
        let plan = b.finish().unwrap();
        let strings = crate::vm::intern(&plan);
        let derives = vec![Some(Value::Number(0.)); length as usize];
        let env = test_env(&plan, &strings, &derives, &[true]);
        let reads = ProjectionReads::new(trace_projection_reads);
        let trace = Trace::new(&reads, None, CALLS);
        assert!(trace.run(root, &env).is_ok());
        assert_eq!(trace.derives.borrow().len(), length as usize);
        assert_eq!(trace.calls.get(), 0, "a cached read is no call");
        let read = (Opcode::PendingResource, 0);
        assert!(reads.reads.borrow().contains(&read), "{length} derives");
    }
}

/// The root reads a cached derive, then an unsettled DAG of 40 levels that spends the trace's
/// count; the cached derive's body, walked after, calls an unsettled derive before it reads
/// `pending(label)`, so that read is never made. The reads are incomplete and compare as
/// changed; complete reads of nothing compare as unchanged.
#[test]
fn a_status_read_after_the_call_limit_compares_as_changed() {
    let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
    let ty = b.primitive(TypeKind::Number);
    let label = b.resource("label", "label", &[], ty, None);
    let one = b.constant(&Value::Number(1.0));
    let base = b.derive("base", ty, one);
    b.set_derive_unsettled(base, None);
    let mut heavy = base;
    for i in 1..40 {
        let mut body = Asm::default();
        body.load_derive(heavy)
            .load_derive(heavy)
            .simple(Opcode::Add);
        let code = b.code(body);
        heavy = b.derive(&format!("d{i}"), ty, code);
        b.set_derive_unsettled(heavy, None);
    }
    let mut body = Asm::default();
    let end = body.label();
    body.load_derive(base)
        .pending_resource(label)
        .jump_if_false(end)
        .place(end);
    let code = b.code(body);
    let cached = b.derive("cached", ty, code);
    let mut root = Asm::default();
    root.load_derive(cached)
        .load_derive(heavy)
        .simple(Opcode::Add);
    let root = b.code(root);
    let plan = b.finish().unwrap();
    let strings = crate::vm::intern(&plan);
    let derives = vec![Some(Value::Number(1.)); plan.derives.len()];
    let env = test_env(&plan, &strings, &derives, &[true]);
    let reads = ProjectionReads::new(trace_projection_reads);
    let trace = Trace::new(&reads, None, CALLS);
    let result = trace.run(root, &env);
    assert!(matches!(result, Err(Trap::CallLimit { .. })), "{result:?}");
    assert!(
        trace.derives.borrow().contains(&cached.0),
        "the body is walked"
    );
    let read = (Opcode::PendingResource, label.0 as u64);
    assert!(!reads.holds(read), "the read past the count is not made");
    let (runner, _) = origin_runner("  view\n    text label\n");
    let incomplete = capture_reply_status(&runner, reads);
    assert!(compare_reply_status(&incomplete, &runner));
    let complete = capture_reply_status(&runner, ProjectionReads::new(trace_projection_reads));
    assert!(!compare_reply_status(&complete, &runner));
}
