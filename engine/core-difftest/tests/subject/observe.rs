//! Drive a case through the session's own entry points and print what the
//! core publishes, in the reference's observation format. Text and order come
//! from the subject's mirror; slots and derives from the session's accessors.
use super::mirror::Mirror;
use contract_difftest::{observe::quote, observe::value, script::Case, script::Event};
use exact_plan::{DerivesId, Plan, SlotsId};
use exact_data_seam::DataSource;

/// A corruption of what the core hands the subject, for the seeds.
#[derive(Clone, Copy, Default)]
pub struct Seed {
    /// Replace these bytes of every published delta by the same number of others.
    pub text: Option<(&'static str, &'static str)>,
    /// Issue one effect at boot.
    pub effect: bool,
    pub skip_delivery: bool,
    /// Refuse boot with this cause.
    pub boot: Option<&'static str>,
    /// Replace this text in every slot and derive line the core reports.
    pub state: Option<(&'static str, &'static str)>,
}

/// Why the subject could not observe a case fully.
#[derive(Debug, PartialEq)]
pub enum Gap {
    /// The session has no entry point for this event.
    Delivery(String),
    /// The case supplies launch facts the hostless boot does not take.
    Launch,
    /// The published deltas do not apply to the subject's copy.
    Publication(String),
}

pub struct Observation {
    pub lines: Vec<String>,
    /// The step count observed before a gap stopped the subject.
    pub gap: Option<(usize, Gap)>,
}

fn refusal(
    error: exact_core_plan::ActionError,
    records: &[exact_core::journal::TurnRecord],
) -> String {
    use exact_core_eval::Trap;
    use exact_core_plan::ActionError;
    use exact_core_regions::mounted::EventError;
    match error {
        // Argument validation has the same named error and runs before opening a turn.
        ActionError::NonFiniteValue { .. } if matches!(records, [record] if record.refusal == Some(exact_core::RefusalCause::Fault(exact_core::CoreFault::TypeMismatch))) => {
            "# refused: a write of a number that is not finite".into()
        }
        ActionError::NonFiniteValue { .. } if records.is_empty() => {
            "# refused: an argument of the wrong type".into()
        }
        // A row's initializer is refused by its region, where a write is a type fault.
        ActionError::NonFiniteValue { name } if matches!(records, [record] if record.refusal == Some(exact_core::RefusalCause::Fault(exact_core::CoreFault::InvalidPlan))) =>
        {
            format!("# refused: slot `{name}` initialized with a number that is not finite")
        }
        ActionError::Trap(Trap::Reader { cause, .. }) => {
            refusal(ActionError::Trap(*cause), records)
        }
        ActionError::Trap(Trap::RangeCount {
            non_finite: false, ..
        })
        | ActionError::Event(EventError::Argument(Trap::RangeCount {
            non_finite: false, ..
        })) => "# refused: `range` of a count that is not a whole number at least 0".into(),
        ActionError::Trap(Trap::NonFiniteSourceArgument { .. }) => {
            "# refused: a source argument contains a non-finite number".into()
        }
        ActionError::Trap(Trap::NonFiniteKey { .. }) => {
            "# refused: a row key that is not finite".into()
        }
        ActionError::NonFiniteDerive { name } => {
            format!("# refused: derive `{name}` holds a number that is not finite")
        }
        other => format!("#! {other:?}"),
    }
}

#[test]
fn a_nonfinite_argument_and_write_with_the_same_name_have_distinct_evidence() {
    use exact_plan::{ActionsId, Value};
    let plan = contract::compile(
        r#"component App
  state n = 0
  state other = 0
  action input(n: number)
    other = n
  action edit(v: number)
    n = v * v
  view
    text n.toString()
"#,
    )
    .unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let mut run = |action, n| {
        let before = session.core().outcomes().len();
        let error = session
            .action(ActionsId(action), &[Value::Number(n)])
            .unwrap_err();
        refusal(error, &session.core().outcomes()[before..])
    };
    assert_eq!(
        run(0, f64::INFINITY),
        "# refused: an argument of the wrong type"
    );
    assert_eq!(
        run(1, f64::MAX),
        "# refused: a write of a number that is not finite"
    );
    assert_eq!(session.slot(SlotsId(0)), Some(&Value::Number(0.)));
}

pub fn observe(plan: &Plan, case: &Case, seed: Seed) -> Observation {
    let mut out = Observation {
        lines: vec!["== boot".into()],
        gap: None,
    };
    let launch = &case.launch;
    if launch.time.is_some() || launch.place.is_some() || !launch.shared.is_empty() {
        out.gap = Some((0, Gap::Launch));
        return out;
    }
    let booted = match seed.boot {
        Some(cause) => Err(cause.to_string()),
        None => exact_core_link::boot_at(
            plan,
            1,
            Default::default(),
            "/",
            launch.clock.unwrap_or(0.0),
            exact_core_plan::StyleColumn::Web,
        ),
    };
    let mut session = match booted {
        Ok(session) => session,
        Err(cause) => {
            out.lines.push("outcome refused".into());
            // A boot refusal the core states in the reference's terms.
            let stated = (cause.starts_with("derive `")
                && cause.ends_with("holds a number that is not finite"))
                || (cause.starts_with("slot `")
                    && cause.ends_with("initialized with a number that is not finite"));
            let mark = if stated { "# refused:" } else { "#!" };
            out.lines.push(format!("{mark} {cause}"));
            return out;
        }
    };
    out.lines.push("outcome ok".into());
    let mut mirror = Mirror::default();
    let mut oracle = (!plan.resources.is_empty() || !plan.mutations.is_empty())
        .then(|| contract_difftest::oracle::Oracle::for_case(plan, case));
    let mut effects = 0;
    let mut extra = seed.effect.then_some(u64::MAX);
    if let Err(e) = settle(&mut session, &mut oracle)
        .and_then(|()| publish(&mut session, &mut mirror, seed))
        .and_then(|()| {
            step(
                plan,
                &session,
                &mirror,
                &mut effects,
                extra.take(),
                &mut out.lines,
            )
        })
    {
        out.gap = Some((1, Gap::Publication(e)));
        return out;
    }
    for (i, event) in case.events.iter().enumerate() {
        let mut scheduled = vec![];
        let mut handler = None;
        let mut cause = None;
        let mut argument_refusal = false;
        let result = match event {
            Event::Clock(ms) | Event::TestClock(ms) => {
                land(plan, &mut session, &mut oracle, &mut scheduled)
                    .and_then(|()| session.advance(*ms).map_err(|e| refusal(e, &[])))
            }
            Event::Tap(name) | Event::Type(name, _) if !seed.skip_delivery => {
                let text = match event {
                    Event::Type(_, s) => Some(s),
                    _ => None,
                };
                session
                    .target(name)
                    .ok_or_else(|| format!("# refused: no element `{name}`"))
                    .and_then(|id| {
                        use exact_plan::EventKind::{Change, Input, Press};
                        let kind = if text.is_none() {
                            Press
                        } else if session.handler(id, Input).is_some() {
                            Input
                        } else {
                            Change
                        };
                        use exact_core_plan::ActionError;
                        use exact_core_regions::mounted::EventError;
                        let before = session.core().outcomes().len();
                        // Read before the turn: a handler may remove the node it is on.
                        let bound = session.handler(id, kind);
                        let result = session.dispatch_at(
                            id,
                            kind,
                            text.map(|s| exact_plan::Value::str(s)),
                            None,
                        );
                        argument_refusal =
                            matches!(result, Err(ActionError::Event(EventError::Argument(_))));
                        if argument_refusal || !matches!(result, Err(ActionError::Event(_))) {
                            handler = bound;
                        }
                        result.map(drop).map_err(|e| match e {
                            ActionError::Event(EventError::MissingHandler(missing)) => {
                                format!("# refused: `{name}` has no {} handler", missing.name())
                            }
                            other => refusal(other, &session.core().outcomes()[before..]),
                        })
                    })
            }
            Event::Land | Event::InputLand => land(plan, &mut session, &mut oracle, &mut scheduled),
            _ => {
                out.gap = Some((i + 1, Gap::Delivery(event.label())));
                return out;
            }
        };
        out.lines.push(format!("== {}", event.label()));
        let verdict = match result {
            Ok(()) => "ok",
            Err(e) => {
                cause = Some(e);
                "refused"
            }
        };
        out.lines.push(format!("outcome {verdict}"));
        if let Some(e) = &cause {
            out.lines.push(e.clone());
        }
        out.lines.extend(scheduled);
        if let Some(id) = handler {
            out.lines.push(format!(
                "ran handler {} {verdict}",
                plan.str(plan.action(id).name)
            ));
            if let Some(e) = &cause {
                let reason = e.strip_prefix("# ").filter(|_| argument_refusal);
                out.lines.push(reason.map_or_else(
                    || e.clone(),
                    |r| format!("# refused: arguments refused: {r}"),
                ));
            }
        }
        if let Err(e) = settle(&mut session, &mut oracle)
            .and_then(|()| publish(&mut session, &mut mirror, seed))
            .and_then(|()| step(plan, &session, &mirror, &mut effects, None, &mut out.lines))
        {
            out.gap = Some((i + 2, Gap::Publication(e)));
            return out;
        }
    }
    if let Some((from, to)) = seed.state {
        for line in &mut out.lines {
            if line.starts_with("slot ") || line.starts_with("derive ") {
                *line = line.replace(from, to);
            }
        }
    }
    out
}

fn land(
    plan: &Plan,
    session: &mut exact_core_plan::Session,
    oracle: &mut Option<contract_difftest::oracle::Oracle>,
    ran: &mut Vec<String>,
) -> Result<(), String> {
    for _ in 0..exact_plan_analysis::TIMER_FIRE_LIMIT {
        let Some((_, due)) = session.due().filter(|(at, _)| *at <= session.now()) else {
            return Ok(());
        };
        if matches!(due, exact_core_plan::Due::LiveTime) {
            let from = session.core().outcomes().len();
            session
                .run_due()
                .map_err(|e| refusal(e, &session.core().outcomes()[from..]))?;
            continue;
        }
        let (kind, name) = match due {
            exact_core_plan::Due::Then(i) => {
                ("then", plan.action(plan.mutations[i].then.unwrap()).name)
            }
            exact_core_plan::Due::Queue(i) => ("queue", plan.mutations[i].name),
            exact_core_plan::Due::Timer(i) => ("task", plan.action(plan.timers[i].action).name),
            exact_core_plan::Due::Poll(i) => ("poll", plan.resources[i].name),
            exact_core_plan::Due::LiveTime => unreachable!(),
        };
        let from = session.core().outcomes().len();
        let result = session
            .run_due()
            .map_err(|e| refusal(e, &session.core().outcomes()[from..]))
            .and_then(|_| settle(session, oracle));
        let outcome = if result.is_ok() { "ok" } else { "refused" };
        ran.push(format!("ran {kind} {} {outcome}", plan.str(name)));
        if let Err(e) = &result {
            ran.push(e.clone());
        }
        result?;
    }
    if session.due().is_none_or(|(at, _)| at > session.now()) {
        Ok(())
    } else {
        Err("# refused: too many timer fires".into())
    }
}

fn settle(
    session: &mut exact_core_plan::Session,
    oracle: &mut Option<contract_difftest::oracle::Oracle>,
) -> Result<(), String> {
    let Some(oracle) = oracle else {
        return Ok(());
    };
    for _ in 0..64 {
        let calls = session.take_calls();
        if calls.is_empty() {
            return Ok(());
        }
        for issue in calls {
            if !matches!(
                session.work_state(issue.capability),
                exact_core_plan::TicketState::Live
            ) {
                continue;
            }
            let exact_plan::Value::List(args) =
                exact_plan::Value::from_bytes(&issue.call.args).map_err(|e| e.to_string())?
            else {
                return Err("encoded call arguments are not a list".into());
            };
            let answer = oracle
                .query(&issue.call.source, &args)
                .map_err(|e| format!("{e:?}"))?;
            session
                .settle_answer(issue.capability, Some(answer))
                .map_err(|e| format!("{e:?}"))?;
        }
    }
    Err("synchronous answers did not settle in 64 rounds".into())
}

fn publish(
    session: &mut exact_core_plan::Session,
    mirror: &mut Mirror,
    seed: Seed,
) -> Result<(), String> {
    let Some(revision) = session.take_revision() else {
        return Ok(());
    };
    let mut bytes = revision.delta.encode().map_err(|e| format!("{e:?}"))?;
    if let Some((from, to)) = seed.text {
        assert_eq!(from.len(), to.len());
        let at = bytes
            .windows(from.len())
            .position(|w| w == from.as_bytes())
            .expect("the seeded text is published");
        bytes[at..at + to.len()].copy_from_slice(to.as_bytes());
    }
    mirror.apply(&bytes)?;
    session
        .acknowledge(revision.epoch)
        .map_err(|e| format!("{e:?}"))
}

/// The state after a step: slots, derives, the effects the step issued, then
/// each identified node and each text node of the published scene, in preorder.
pub fn step(
    plan: &Plan,
    session: &exact_core_plan::Session,
    mirror: &Mirror,
    effects: &mut usize,
    extra: Option<u64>,
    out: &mut Vec<String>,
) -> Result<(), String> {
    state(plan, session, mirror, effects, extra, out)?;
    for (id, text) in mirror.preorder()? {
        if session.role(id).is_some_and(|role| role.0) {
            out.push(format!("text {}", quote(text)));
        }
    }
    Ok(())
}

pub fn state(
    plan: &Plan,
    session: &exact_core_plan::Session,
    mirror: &Mirror,
    effects: &mut usize,
    extra: Option<u64>,
    out: &mut Vec<String>,
) -> Result<(), String> {
    for (i, slot) in plan.slots.iter().enumerate() {
        if slot.owner.is_some() {
            continue;
        }
        let v = session
            .slot(SlotsId(i as u32))
            .ok_or("unsettled root slot")?;
        out.push(format!("slot {} {}", plan.str(slot.name), value(v)));
    }
    for (i, derive) in plan.derives.iter().enumerate() {
        if derive.unsettled {
            continue;
        }
        let v = session
            .derive(DerivesId(i as u32))
            .ok_or("unsettled derive")?;
        out.push(format!("derive {} {}", plan.str(derive.name), value(v)));
    }
    for (i, resource) in plan.resources.iter().enumerate() {
        let v = session.resource_value(i).ok_or("unsettled resource")?;
        out.push(format!("resource {} {}", plan.str(resource.name), value(v)));
    }
    for (i, mutation) in plan.mutations.iter().enumerate() {
        if mutation.mode == exact_plan::MutationMode::Queue {
            out.push(format!(
                "queued {} {}",
                plan.str(mutation.name),
                session.queued(i)
            ));
        }
    }
    let issued = session.core().effects();
    for effect in issued[(*effects).min(issued.len())..].iter().chain(&extra) {
        out.push(format!("command #{effect}"));
    }
    *effects = issued.len();
    for (id, text) in mirror.preorder()? {
        let (shows, test_id) = session
            .role(id)
            .ok_or("a published node the session does not know")?;
        if test_id != mirror.test_id(id) {
            return Err(format!("published identifier differs at {id:?}"));
        }
        if let Some(test_id) = mirror.test_id(id) {
            let text = if shows { quote(text) } else { "-".into() };
            out.push(format!("view {} {text}", quote(test_id)));
        }
    }
    Ok(())
}

/// Boot and record one hostless publication, for the direct action tests.
pub fn publish_now(session: &mut exact_core_plan::Session, mirror: &mut Mirror) {
    publish(session, mirror, Seed::default()).unwrap();
}

/// Boot, then run each named action through the session's action entry point.
pub fn turns(plan: &Plan, actions: &[&str]) -> Observation {
    let mut session = exact_core_link::boot(
        plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let mut mirror = Mirror::default();
    let mut lines = vec!["== boot".into(), "outcome ok".into()];
    publish_now(&mut session, &mut mirror);
    step(plan, &session, &mirror, &mut 0, None, &mut lines).unwrap();
    for name in actions {
        let id = (plan.actions.iter())
            .position(|a| plan.str(a.name) == *name)
            .expect("a declared action");
        lines.push("== action".into());
        match session.action(
            exact_plan::ActionsId(id as u32),
            &[exact_plan::Value::str("")],
        ) {
            Ok(()) => lines.push("outcome ok".into()),
            Err(e) => lines.extend(["outcome refused".into(), format!("#! {e:?}")]),
        }
        publish_now(&mut session, &mut mirror);
        step(plan, &session, &mirror, &mut 0, None, &mut lines).unwrap();
    }
    Observation { lines, gap: None }
}
