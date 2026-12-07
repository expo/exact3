//! The hidden grader: a task's acceptance script, in Contract's own test
//! steps, run against a plan on the copied runner with no host. A server
//! answers from the task's `answers.json`; `fail call` makes the next calls
//! to a source fail at the door. Every configuration is printed as a trace,
//! which the equivalence check compares between the two surfaces.

use contract_syntax::{CallFailure, File, Step, TapForm};
use exact_kernel::{Kernel, PropId, ViewId};
use exact_plan::{Plan, TypeKind, TypesId, Value};
use exact_runner::{Answer as Given, ControlValue, DataError, DataSource, Event, Runner};
use exact_runner::{FailureKind, Outcome as Reply, Request, Store};
use std::cell::RefCell;
use std::rc::Rc;

/// A task as the grader holds it.
#[derive(Debug, Clone)]
pub struct Task {
    /// The directory's name.
    pub id: String,
    /// The acceptance script's text.
    pub accept: String,
    /// The server's answers, `[{"source", "args", "reply"}]`.
    pub answers: serde_json::Value,
    /// Per test, the calls it must make in order (`source(args)`, or
    /// `{"optional": "source(args)"}` for one it may leave out), the
    /// platform commands, the location it ends at, what a cold open there
    /// shows, and the accessible labels of its controls:
    /// `{"test name": {"calls": [...], "url": "/", "labels": {"id": "…"}}}`.
    /// A task-wide `structure` names the reuse the program must show.
    pub effects: serde_json::Value,
}

impl Task {
    /// Read `tasks/<id>/`.
    pub fn load(dir: &std::path::Path) -> Result<Task, String> {
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).map_err(|e| format!("{f}: {e}"));
        let json = |f: &str| -> Result<serde_json::Value, String> {
            serde_json::from_str(&read(f)?).map_err(|e| format!("{f}: {e}"))
        };
        Ok(Task {
            id: dir.file_name().unwrap().to_string_lossy().into(),
            accept: read("accept.test.contract")?,
            answers: json("answers.json")?,
            effects: json("effects.json")?,
        })
    }
}

/// One requirement that did not hold: which test, which line, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub test: String,
    pub line: u32,
    pub reason: String,
}

/// What a run found: the trace of every configuration, and each failure.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub trace: Vec<String>,
    pub failures: Vec<Failure>,
}

/// A fault a test armed: `fail call "source" as kind times n`.
#[derive(Debug, Clone)]
struct Armed {
    source: String,
    kind: CallFailure,
    left: u32,
    times: u32,
    line: u32,
}

/// The server: answers by source and arguments, failures armed by tests,
/// every call made, in order, and each answer that does not fit the
/// program's reply type. A failed call is answered later, as Contract's
/// call carrier answers it: `held` keeps its typed error by request until
/// the grader lands it, through `landing`.
struct Server {
    plan: Plan,
    answers: Vec<Answer>,
    failing: Rc<RefCell<Vec<Armed>>>,
    calls: Rc<RefCell<Vec<String>>>,
    misfits: Rc<RefCell<Vec<String>>>,
    held: Vec<Option<DataError>>,
    landing: Option<DataError>,
}

impl Server {
    fn new(plan: &Plan, answers: &[Answer]) -> Server {
        Server {
            plan: plan.clone(),
            answers: answers.to_vec(),
            failing: Rc::default(),
            calls: Rc::default(),
            misfits: Rc::default(),
            held: Vec::new(),
            landing: None,
        }
    }

    /// Move the typed error a request's continuation holds to `landing`;
    /// the reply the runner is given for it.
    fn hand_off(&mut self, token: Option<u64>) -> Option<Reply> {
        let error = self.held.get_mut((token? as usize).checked_sub(1)?)?.take()?;
        let message = error.to_string();
        self.landing = Some(error);
        Some(Reply::Failed { kind: FailureKind::Unsupported, message })
    }
}

impl DataSource for Server {
    fn answer(&mut self, _: &mut Store, source: &str, args: &[Value]) -> Result<Given, DataError> {
        let mut failing = self.failing.borrow_mut();
        let Some(f) = failing.iter_mut().find(|f| f.source == source && f.left > 0) else {
            drop(failing);
            return self.query(source, args).map(Given::Now);
        };
        f.left -= 1;
        let key: Vec<String> = args.iter().map(text).collect();
        let call = format!("{source}({}) failed as {}", key.join(", "), f.kind.word());
        self.calls.borrow_mut().push(call);
        self.held.push(Some(declared(source, f.kind)));
        Ok(Given::Later(Request::continuation(self.held.len() as u64)))
    }

    fn parse(
        &mut self,
        _: &mut Store,
        source: &str,
        _: &[Value],
        _: Reply,
    ) -> Result<Given, DataError> {
        Err(self
            .landing
            .take()
            .unwrap_or_else(|| DataError::Interface(format!("{source}: no answer landed"))))
    }

    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        let key: Vec<String> = args.iter().map(text).collect();
        let call = format!("{source}({})", key.join(", "));
        // The server's state: the last answer to this call whose `after`
        // call has already succeeded.
        let made = self.calls.borrow();
        let next = (0..self.answers.len()).rev().find(|i| {
            let a = &self.answers[*i];
            a.0 == source && a.1 == key && a.4.as_ref().is_none_or(|after| made.contains(after))
        });
        drop(made);
        self.calls.borrow_mut().push(call.clone());
        match next.map(|i| &self.answers[i]) {
            Some((_, _, ty, reply, _)) => value(&self.plan, *ty, reply).map_err(|e| {
                let why = format!(
                    "the server's answer to {call} does not fit the program's reply type: {e}"
                );
                self.misfits.borrow_mut().push(why.clone());
                DataError::BadArguments(why)
            }),
            None => Err(DataError::Unavailable(format!("no answer for {call}"))),
        }
    }

    fn grants(&self) -> &str {
        ""
    }
}

/// The reply Contract's test driver lands for a call failure of `kind`: the
/// error of that kind, its message naming it, as the call carrier gives it
/// to the runner. No kind becomes another, nor a network failure; the
/// runner shows each as an `error` whose message names the kind.
fn declared(source: &str, kind: CallFailure) -> DataError {
    let word = |name: &str| format!("{source}: the verification world returned {name}");
    match kind {
        CallFailure::UnknownSource => DataError::UnknownSource(word("UnknownSource")),
        CallFailure::BadArguments => DataError::BadArguments(word("BadArguments")),
        CallFailure::Unavailable => DataError::Unavailable(word("Unavailable")),
    }
}

/// A value's text, as calls and the trace print it.
pub fn text(v: &Value) -> String {
    match v {
        Value::Number(n) => format!("{n}"),
        Value::Bool(b) => format!("{b}"),
        Value::Unit => "()".into(),
        Value::Option(None) => "none".into(),
        Value::Option(Some(x)) => format!("some({})", text(x)),
        Value::List(items) => {
            format!("[{}]", items.iter().map(text).collect::<Vec<_>>().join(", "))
        }
        Value::Record(fields) => {
            format!("{{{}}}", fields.iter().map(text).collect::<Vec<_>>().join(", "))
        }
        v => format!("{:?}", v.as_str().unwrap_or_default()),
    }
}

/// A JSON value as a value of type `ty`.
fn value(plan: &Plan, ty: TypesId, v: &serde_json::Value) -> Result<Value, String> {
    let row = plan.type_(ty);
    Ok(match row.kind {
        TypeKind::Number => Value::Number(v.as_f64().ok_or("not a number")?),
        TypeKind::Bool => Value::Bool(v.as_bool().ok_or("not a bool")?),
        TypeKind::String => Value::str(v.as_str().ok_or("not a string")?),
        TypeKind::Unit => Value::Unit,
        TypeKind::Option => match (v, row.elem) {
            (serde_json::Value::Null, _) => Value::Option(None),
            (x, Some(e)) => Value::some(value(plan, e, x)?),
            _ => return Err("an option without an element type".into()),
        },
        TypeKind::List => {
            let e = row.elem.ok_or("a list without an element type")?;
            let items = v.as_array().ok_or("not a list")?;
            Value::list(items.iter().map(|x| value(plan, e, x)).collect::<Result<_, _>>()?)
        }
        TypeKind::Record => Value::record(
            (row.fields.iter())
                .map(|f| value(plan, plan.field(f).ty, &v[plan.str(plan.field(f).name)]))
                .collect::<Result<_, _>>()?,
        ),
    })
}

/// A server answer: source, argument texts, reply type, reply, and the
/// call that must have succeeded before it is given.
type Answer = (String, Vec<String>, TypesId, serde_json::Value, Option<String>);

/// The task's answers typed by the plan's sources, and each answer the
/// program's sources cannot take (a different arity or argument type):
/// the program's failure, not the task's. Malformed answers are the task's.
fn answers(plan: &Plan, task: &Task) -> Result<(Vec<Answer>, Vec<String>), String> {
    let list = task.answers.as_array().ok_or("answers.json: not a list")?;
    let (mut out, mut misfits) = (Vec::new(), Vec::new());
    for a in list {
        let source = a["source"].as_str().ok_or("answers.json: an answer without a source")?;
        let args = a["args"].as_array().ok_or("answers.json: an answer without args")?;
        // A source the program never calls is no requirement of the answers.
        let Some(row) = plan.sources.iter().find(|r| plan.str(r.name) == source) else {
            continue;
        };
        let params: Vec<TypesId> = row.params.iter().map(|p| plan.source_param(p).ty).collect();
        if params.len() != args.len() {
            misfits.push(format!(
                "the program's source `{source}` takes {} arguments; the server's answer gives {}",
                params.len(),
                args.len()
            ));
            continue;
        }
        let key = (params.iter().zip(args))
            .map(|(t, v)| value(plan, *t, v).map(|v| text(&v)))
            .collect::<Result<Vec<_>, _>>();
        match key {
            Ok(key) => out.push((
                source.to_string(),
                key,
                row.ty,
                a["reply"].clone(),
                a["after"].as_str().map(String::from),
            )),
            Err(e) => misfits.push(format!(
                "the program's source `{source}` takes arguments the server's answer {args:?} does not fit: {e}"
            )),
        }
    }
    Ok((out, misfits))
}

/// How many rounds of landing a step may take before the app counts as
/// never settling.
pub const DRAIN: usize = 32;

/// The test name a compiler refusal of a candidate carries.
pub const COMPILES: &str = "the program compiles";

/// Grade a candidate in the syntax tree both surfaces lower to: its
/// behaviour on the plan it compiles to and its structure, in one outcome.
/// Each refusal of the compiler is a failure of the candidate.
pub fn grade_candidate(file: &File, task: &Task) -> Result<Outcome, String> {
    let mut outcome = match crate::compile::compile(file.clone()) {
        Ok(plan) => run(&plan, task)?,
        Err(refused) => Outcome {
            trace: Vec::new(),
            failures: (refused.iter())
                .map(|e| Failure {
                    test: COMPILES.into(),
                    line: e.span.line,
                    reason: format!("{}: {}", e.id, e.message),
                })
                .collect(),
        },
    };
    outcome.failures.extend(crate::structure::check(file, task));
    Ok(outcome)
}

/// Run every test of `task` against `plan`.
pub fn run(plan: &Plan, task: &Task) -> Result<Outcome, String> {
    run_within(plan, task, DRAIN)
}

/// [`run`], each step allowed `rounds` rounds of landing.
pub fn run_within(plan: &Plan, task: &Task, rounds: usize) -> Result<Outcome, String> {
    let tests = contract::tests(&task.accept)
        .map_err(|e| format!("{}: acceptance script: {e}", task.id))?;
    let (answers, misfits) = answers(plan, task)?;
    let mut outcome = Outcome::default();
    for t in &tests {
        let want = &task.effects[&t.name];
        if !want.is_object() {
            return Err(format!(
                "{}: effects.json declares nothing for the test {:?}",
                task.id, t.name
            ));
        }
        let server = Server::new(plan, &answers);
        let (failing, calls, wrong) =
            (server.failing.clone(), server.calls.clone(), server.misfits.clone());
        outcome.trace.push(format!("== test {}", t.name));
        let first = outcome.trace.len();
        let failure = |line: u32, reason: String| Failure { test: t.name.clone(), line, reason };
        let mut found: Vec<Failure> =
            misfits.iter().map(|m| failure(t.span.line, m.clone())).collect();
        let launch = t.steps.iter().take_while(|s| contract_syntax::is_launch(s)).count();
        let mut at = "/".to_string();
        for s in &t.steps[..launch] {
            match s {
                Step::At { location, .. } => at = location.clone(),
                Step::FailCall { .. } => arm(&failing, s),
                Step::BeforeData { .. } => {}
                other => {
                    return Err(format!(
                        "{}: a launch line the grader cannot run: {}",
                        task.id,
                        other.kind()
                    ))
                }
            }
        }
        let booted = Runner::boot_stored(
            plan.clone(),
            server,
            Kernel::with_monospace(),
            Vec::new(),
            Default::default(),
            &at,
        );
        let mut r = match booted {
            Ok(r) => r,
            Err(e) => {
                outcome.trace.push(format!("boot refused {e:?}"));
                found.push(failure(t.span.line, format!("the app did not open at {at}: {e:?}")));
                outcome.failures.extend(found);
                continue;
            }
        };
        let mut labels = Labels::new(&want["labels"]);
        let mut url = at.clone();
        let mut printed = 0;
        let trace = &mut outcome.trace;
        let unsettled = settle(&mut r, rounds, trace, &mut url, (&calls, &mut printed), None);
        found.extend(unsettled.map(|why| failure(t.span.line, why)));
        found.extend(labels.check(&r).into_iter().map(|why| failure(t.span.line, why)));
        for s in &t.steps[launch..] {
            let line = s.span().line;
            let refused = match step(&mut r, s, &failing) {
                Ok(refused) => refused,
                Err(check) => {
                    found.extend(check.map(|why| failure(line, why)));
                    continue;
                }
            };
            outcome.trace.push(format!("== {}", label(s)));
            if let Some(e) = &refused {
                found.push(failure(line, format!("the app refused `{}`: {e}", label(s))));
            }
            let trace = &mut outcome.trace;
            let unsettled =
                settle(&mut r, rounds, trace, &mut url, (&calls, &mut printed), refused);
            found.extend(unsettled.map(|why| failure(line, why)));
            found.extend(labels.check(&r).into_iter().map(|why| failure(line, why)));
        }
        found.extend(labels.unseen().into_iter().map(|why| failure(t.span.line, why)));
        for f in failing.borrow().iter().filter(|f| f.left == f.times) {
            found.push(failure(
                f.line,
                format!(
                    "`fail call \"{}\" as {} times {}` matched no call: the program never asked `{}`",
                    f.source,
                    f.kind.word(),
                    f.times,
                    f.source
                ),
            ));
        }
        found.extend(wrong.borrow().iter().map(|w| failure(t.span.line, w.clone())));
        if let Some(expected) = want["calls"].as_array() {
            let made = calls.borrow().clone();
            let expected = expected_calls(expected)
                .map_err(|e| format!("{}: effects.json, the test {:?}: {e}", task.id, t.name))?;
            if !fits(&made, &expected) {
                let shown: Vec<String> = (expected.iter())
                    .map(|(c, optional)| match optional {
                        true => format!("{c} (optional)"),
                        false => c.clone(),
                    })
                    .collect();
                found.push(failure(
                    t.span.line,
                    format!("the calls made were {made:?}, not {shown:?}"),
                ));
            }
        }
        if let Some(expected) = want["commands"].as_array() {
            let expected: Vec<String> =
                expected.iter().filter_map(|c| c.as_str().map(String::from)).collect();
            let made: Vec<String> = (outcome.trace.iter().skip(first))
                .filter_map(|l| l.strip_prefix("command ").map(String::from))
                .collect();
            if made != expected {
                found.push(failure(
                    t.span.line,
                    format!("the platform commands were {made:?}, not {expected:?}"),
                ));
            }
        }
        if let Some(expected) = want["url"].as_str() {
            if url != expected {
                found
                    .push(failure(t.span.line, format!("the test ended at {url}, not {expected}")));
            }
        }
        // The location opens the same screen cold (P10): each named
        // element shows what it shows in the live run.
        if let Some(ids) = want["cold"].as_array() {
            let ids: Vec<&str> = ids.iter().filter_map(|i| i.as_str()).collect();
            if let Err(why) = round_trip(plan, &answers, (&r, rounds), &url, &ids) {
                found.push(failure(t.span.line, why));
            }
        }
        outcome.failures.extend(found);
    }
    Ok(outcome)
}

/// The calls a test expects, in order: `"source(args)"`, or
/// `{"optional": "source(args)"}` for one the program may make or leave out.
fn expected_calls(list: &[serde_json::Value]) -> Result<Vec<(String, bool)>, String> {
    (list.iter())
        .map(|c| match (c.as_str(), c["optional"].as_str()) {
            (Some(call), _) => Ok((call.to_string(), false)),
            (None, Some(call)) => Ok((call.to_string(), true)),
            _ => Err(format!("a call is a string or {{\"optional\": string}}, not {c}")),
        })
        .collect()
}

/// Whether `made` is `want` with some of its optional calls left out.
fn fits(made: &[String], want: &[(String, bool)]) -> bool {
    match want.split_first() {
        None => made.is_empty(),
        Some(((call, optional), rest)) => {
            (made.first() == Some(call) && fits(&made[1..], rest))
                || (*optional && fits(made, rest))
        }
    }
}

/// Arm the fault a `fail call` line declares.
fn arm(failing: &Rc<RefCell<Vec<Armed>>>, s: &Step) {
    if let Step::FailCall { source, kind, times, span } = s {
        let armed = Armed {
            source: source.clone(),
            kind: *kind,
            left: *times,
            times: *times,
            line: span.line,
        };
        failing.borrow_mut().push(armed);
    }
}

/// The accessible labels a test requires, `{"testId": "label"}`: each
/// control shows its label in every configuration it is shown in, and is
/// shown at least once.
struct Labels {
    want: Vec<(String, String)>,
    seen: Vec<bool>,
    wrong: Vec<bool>,
}

impl Labels {
    fn new(want: &serde_json::Value) -> Labels {
        let want: Vec<(String, String)> = (want.as_object().into_iter().flatten())
            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
            .collect();
        Labels { seen: vec![false; want.len()], wrong: vec![false; want.len()], want }
    }

    /// Each wrong label shown now, once per control.
    fn check(&mut self, r: &Runner<Server>) -> Vec<String> {
        let mut out = Vec::new();
        for (i, (id, label)) in self.want.iter().enumerate() {
            let Some(view) = find(r, id) else { continue };
            self.seen[i] = true;
            let node = r.kernel().node(view).expect("a live view");
            let has = node.props.str(PropId::AccessibilityLabel);
            if has != Some(label.as_str()) && !self.wrong[i] {
                self.wrong[i] = true;
                out.push(match has {
                    Some(has) => format!("`{id}`'s accessible label is {has:?}, not {label:?}"),
                    None => format!("`{id}` has no accessible label; expected {label:?}"),
                });
            }
        }
        out
    }

    fn unseen(&self) -> Vec<String> {
        (self.want.iter().zip(&self.seen))
            .filter(|(_, seen)| !**seen)
            .map(|((id, label), _)| {
                format!("`{id}` is never shown, so its accessible label {label:?} is not there")
            })
            .collect()
    }
}

/// One step: `Ok(None)` delivered, `Ok(Some(why))` refused, `Err(_)` an
/// expectation, with the failure when it did not hold.
fn step(
    r: &mut Runner<Server>,
    s: &Step,
    failing: &Rc<RefCell<Vec<Armed>>>,
) -> Result<Option<String>, Option<String>> {
    let deliver = |r: &mut Runner<Server>, target: &str, e: Event| match find(r, target) {
        Some(view) => Ok(r.dispatch(view, e).err().map(|e| format!("{e:?}"))),
        None => Ok(Some(format!("no element with testId `{target}` is shown"))),
    };
    match s {
        Step::Tap { target, form: TapForm::Press, modifiers, .. } if modifiers.is_empty() => {
            deliver(r, target, Event::Press)
        }
        Step::Type { target, text, append: false, .. } => {
            let Some(view) = find(r, target) else {
                return Ok(Some(format!("no element with testId `{target}` is shown")));
            };
            let input = r.handlers_of(view).contains(&exact_plan::EventKind::Input);
            let v = ControlValue::Text(text.clone());
            Ok(r.dispatch(view, if input { Event::Input(v) } else { Event::Change(v) })
                .err()
                .map(|e| format!("{e:?}")))
        }
        Step::Back { .. } => match visit_top(r).map(|id| r.host_back(id)) {
            Some(Ok(Some(_))) => Ok(None),
            Some(Err(e)) => Ok(Some(format!("{e:?}"))),
            _ => Ok(Some("there is nothing to go back to".into())),
        },
        Step::Clock { arg, .. } => {
            let ms = arg.strip_prefix('+').and_then(|m| m.parse::<f64>().ok());
            let Some(ms) = ms else {
                return Ok(Some(format!("`clock {arg}`: the grader takes `clock +ms`")));
            };
            Ok(r.advance_timed(r.now_ms() + ms).error.map(|e| format!("{e:?}")))
        }
        Step::FailCall { .. } => {
            arm(failing, s);
            Err(None)
        }
        Step::ExpectText { target, value, .. } => match find(r, target).map(|v| shown(r, v)) {
            Some(text) if &text == value => Err(None),
            Some(text) => Err(Some(format!("`{target}` shows {text:?}, not {value:?}"))),
            None => Err(Some(format!("`{target}` is not shown; expected {value:?}"))),
        },
        Step::ExpectTree { target, present, .. } => match (find(r, target).is_some(), present) {
            (true, false) => Err(Some(format!("`{target}` is shown; expected it missing"))),
            (false, true) => Err(Some(format!("`{target}` is not shown; expected it present"))),
            _ => Err(None),
        },
        other => Ok(Some(format!("a step the grader cannot run: {}", other.kind()))),
    }
}

/// The selected visit's id, read from the router's value.
fn visit_top(r: &Runner<Server>) -> Option<u64> {
    match r.route_top_value()? {
        Value::Record(fields) => match fields.first()? {
            Value::Number(n) => Some(*n as u64),
            _ => None,
        },
        _ => None,
    }
}

/// Land everything due, at most `rounds` rounds: why the app did not
/// settle, if it did not (a refusal while landing, or work still landing).
fn drain(r: &mut Runner<Server>, rounds: usize) -> Option<String> {
    for _ in 0..rounds {
        let replied = match reply(r) {
            Ok(replied) => replied,
            Err(why) => return Some(why),
        };
        let landed = r.land_then();
        if let Some(e) = landed.error {
            return Some(format!("landing what was sent was refused: {e:?}"));
        }
        if landed.receipts.is_empty() && !replied {
            return None;
        }
    }
    Some(format!("the app was still landing work after {rounds} rounds"))
}

/// Land each failed call's typed error, as Contract's call carrier does:
/// whether there was one, or why one could not land.
fn reply(r: &mut Runner<Server>) -> Result<bool, String> {
    let requests = r.take_requests();
    for out in &requests {
        let Some(failed) = r.data().hand_off(out.request.continuation) else {
            return Err(format!("`{}` asked a request the grader holds no reply for", out.target));
        };
        if let Err(e) = r.fulfill(out.ticket, failed) {
            return Err(format!("landing what was sent was refused: {e:?}"));
        }
    }
    Ok(!requests.is_empty())
}

/// Land what the step sent, then print the configuration; why the app did
/// not settle, if it did not.
fn settle(
    r: &mut Runner<Server>,
    rounds: usize,
    trace: &mut Vec<String>,
    url: &mut String,
    calls: (&Rc<RefCell<Vec<String>>>, &mut usize),
    refused: Option<String>,
) -> Option<String> {
    let unsettled = drain(r, rounds);
    if let Some(change) = r.take_router_change() {
        *url = change.location();
    }
    if let Some(why) = refused {
        trace.push(format!("refused {why}"));
    }
    if let Some(why) = &unsettled {
        trace.push(format!("unsettled {why}"));
    }
    trace.push(format!("url {url}"));
    let made = calls.0.borrow();
    trace.extend(made[*calls.1..].iter().map(|c| format!("call {c}")));
    *calls.1 = made.len();
    for c in r.take_commands() {
        trace.push(format!(
            "command {} {}",
            c.name,
            c.args.iter().map(text).collect::<Vec<_>>().join(" ")
        ));
    }
    for v in preorder(r) {
        let node = r.kernel().node(v).expect("a live view");
        if let Some(id) = node.props.str(PropId::TestId) {
            trace.push(format!("view {id} {:?}", shown(r, v)));
        }
    }
    unsettled
}

/// A cold boot at `url` shows each of `ids` as the live run shows it.
fn round_trip(
    plan: &Plan,
    answers: &[Answer],
    (live, rounds): (&Runner<Server>, usize),
    url: &str,
    ids: &[&str],
) -> Result<(), String> {
    let mut cold = Runner::boot_stored(
        plan.clone(),
        Server::new(plan, answers),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        url,
    )
    .map_err(|e| format!("opening {url} cold was refused: {e:?}"))?;
    if let Some(why) = drain(&mut cold, rounds) {
        return Err(format!("opening {url} cold: {why}"));
    }
    let read = |r: &Runner<Server>| -> Vec<Option<String>> {
        ids.iter().map(|id| find(r, id).map(|v| shown(r, v))).collect()
    };
    let (a, b) = (read(live), read(&cold));
    if a != b {
        return Err(format!("opening {url} cold shows {b:?} for {ids:?}, not {a:?}"));
    }
    Ok(())
}

/// The text a person reads at `v`: its own, else its descendants' in
/// order, else a field's value.
fn shown(r: &Runner<Server>, v: ViewId) -> String {
    fn walk(k: &Kernel, v: ViewId, out: &mut Vec<String>) {
        let Some(n) = k.node(v) else { return };
        if let Some(t) = n.props.str(PropId::Text) {
            out.push(t.to_string());
        }
        for c in n.children() {
            walk(k, c, out);
        }
    }
    let mut out = Vec::new();
    walk(r.kernel(), v, &mut out);
    if out.is_empty() {
        if let Some(value) = r.kernel().node(v).and_then(|n| n.props.str(PropId::Value)) {
            return value.to_string();
        }
    }
    out.join(" ")
}

fn preorder(r: &Runner<Server>) -> Vec<ViewId> {
    fn walk(k: &Kernel, v: ViewId, out: &mut Vec<ViewId>) {
        out.push(v);
        if let Some(n) = k.node(v) {
            for c in n.children() {
                walk(k, c, out);
            }
        }
    }
    let mut out = Vec::new();
    for root in r.roots() {
        walk(r.kernel(), root, &mut out);
    }
    out
}

fn find(r: &Runner<Server>, id: &str) -> Option<ViewId> {
    preorder(r)
        .into_iter()
        .find(|v| r.kernel().node(*v).is_some_and(|n| n.props.str(PropId::TestId) == Some(id)))
}

fn label(s: &Step) -> String {
    match s {
        Step::Tap { target, .. } => format!("tap {target}"),
        Step::Type { target, text, .. } => format!("type {target} {text:?}"),
        Step::Clock { arg, .. } => format!("clock {arg}"),
        other => other.kind().to_string(),
    }
}

/// Whether two runs of one task are the same run: the first line where
/// their traces part, with the test it belongs to.
pub fn compare(a: &Outcome, b: &Outcome) -> Result<(), String> {
    let mut test = "";
    for (i, (x, y)) in a.trace.iter().zip(&b.trace).enumerate() {
        test = x.strip_prefix("== test ").unwrap_or(test);
        if x != y {
            return Err(format!("in the test {test:?}, trace line {i}: {x:?} against {y:?}"));
        }
    }
    match a.trace.len() == b.trace.len() {
        true => Ok(()),
        false => Err(format!("the traces have {} and {} lines", a.trace.len(), b.trace.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At the reply boundary each declared kind is its own typed error, held
    /// until the grader lands it and then given to the runner as it is.
    #[test]
    fn a_failed_call_keeps_its_declared_kind_at_the_reply() {
        let app = "component App\n  view\n    text \"x\"\n";
        let plan = crate::compile::compile_contract(app).unwrap();
        let why = |kind: &str| format!("loadNotes: the verification world returned {kind}");
        for (kind, want) in [
            (CallFailure::Unavailable, DataError::Unavailable(why("Unavailable"))),
            (CallFailure::BadArguments, DataError::BadArguments(why("BadArguments"))),
            (CallFailure::UnknownSource, DataError::UnknownSource(why("UnknownSource"))),
        ] {
            let mut server = Server::new(&plan, &[]);
            let span = Default::default();
            arm(
                &server.failing,
                &Step::FailCall { source: "loadNotes".into(), kind, times: 1, span },
            );
            let given = server.answer(&mut Store::default(), "loadNotes", &[]);
            let Ok(Given::Later(request)) = given else { panic!("{kind:?}: {given:?}") };
            assert_eq!(server.held, [Some(want.clone())]);
            let failed = server.hand_off(request.continuation).expect("held");
            assert_eq!(server.held, [None]);
            let landed = server.parse(&mut Store::default(), "loadNotes", &[], failed);
            assert_eq!(landed.err(), Some(want));
        }
    }
}
