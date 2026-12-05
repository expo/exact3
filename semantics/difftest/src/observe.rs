//! The runner's half of a differential run: boot the plan, deliver each
//! event, and print what `Contract.Observe.lines` prints for the same
//! configuration (`semantics/Contract/Observe.lean` is the format's
//! definition).

use crate::oracle::Oracle;
use crate::script::Event;
use exact_engine_api::host_seams::web_runtime::{
    ControlValue, WebDom as Kernel, WebError as RunnerError, WebEvent as HostEvent,
    WebRunner as Runner, TIMER_FIRE_LIMIT,
};
use exact_engine_api::host_seams::DataSource;
use exact_plan::{Plan, Value};
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::PropId;

/// A number as the observation prints it: its IEEE bits, NaN canonical.
pub fn number(n: f64) -> String {
    let bits = if n.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        n.to_bits()
    };
    format!("n{bits:016x}")
}

/// A string as the observation quotes it.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u00{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A value as the observation prints it.
pub fn value(v: &Value) -> String {
    match v {
        Value::Number(n) => number(*n),
        Value::Bool(b) => b.to_string(),
        v if v.is_str() => quote(v.as_str().unwrap_or_default()),
        Value::Unit => "()".into(),
        Value::Option(None) => "none".into(),
        Value::Option(Some(inner)) => format!("some({})", value(inner)),
        Value::List(items) => {
            let parts: Vec<String> = items.iter().map(value).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Record(items) => {
            let parts: Vec<String> = items.iter().map(value).collect();
            format!("{{{}}}", parts.join(","))
        }
        _ => "?".into(),
    }
}

/// Every live element in structural preorder.
fn preorder<D: DataSource>(r: &Runner<D>) -> Vec<ViewId> {
    fn walk<D: DataSource>(r: &Runner<D>, id: ViewId, out: &mut Vec<ViewId>) {
        out.push(id);
        if let Some(n) = r.kernel().node(id) {
            for c in n.children() {
                walk(r, c, out);
            }
        }
    }
    let mut out = Vec::new();
    for root in r.roots() {
        walk(r, root, &mut out);
    }
    out
}

/// The elements an observation shows, in preorder: every live element but
/// a virtualized list's descendants, which are the rows its window lays out
/// (`Contract.Observe.viewLines` leaves them out too).
fn observed<D: DataSource>(r: &Runner<D>) -> Vec<ViewId> {
    fn walk<D: DataSource>(r: &Runner<D>, windowed: &[ViewId], id: ViewId, out: &mut Vec<ViewId>) {
        out.push(id);
        if windowed.contains(&id) {
            return;
        }
        if let Some(n) = r.kernel().node(id) {
            for c in n.children() {
                walk(r, windowed, c, out);
            }
        }
    }
    let windowed: Vec<ViewId> = r.collections().iter().map(|c| c.view).collect();
    let mut out = Vec::new();
    for root in r.roots() {
        walk(r, &windowed, root, &mut out);
    }
    out
}

fn find<D: DataSource>(r: &Runner<D>, test_id: &str) -> Option<ViewId> {
    preorder(r).into_iter().find(|&id| {
        r.kernel()
            .node(id)
            .is_some_and(|n| n.props.str(PropId::TestId) == Some(test_id))
    })
}

/// Boot `plan` against `oracle`, on the device store the oracle holds,
/// building every tab panel then when the host would (a prerendered page).
pub(crate) fn boot(plan: Plan, oracle: Oracle) -> Result<Runner<Oracle>, RunnerError> {
    let snapshot = oracle.snapshot();
    let every = oracle.prerendered;
    let launch = oracle.launch.clone();
    let mut r = exact_engine_api::host_seams::time::launching_with(launch, || {
        Runner::boot_stored(
            plan,
            oracle,
            Kernel::with_monospace(),
            snapshot,
            Default::default(),
            "/",
        )
    })?;
    // Use the web's module answers on both evaluators, independent of the
    // build platform. Re-ask any module sources already answered at boot.
    r.set_module_target("web");
    if let (_, Some(error)) = r.apply_announced() {
        return Err(error);
    }
    if every {
        r.build_every_tab()?;
    }
    Ok(r)
}

/// The state, commands and view lines of one configuration.
pub(crate) fn state<D: DataSource>(r: &mut Runner<D>, plan: &Plan, out: &mut Vec<String>) {
    for (i, row) in plan.slots.iter().enumerate() {
        let id = exact_plan::SlotsId(i as u32);
        if row.owner.is_some() || plan.locale == Some(id) || plan.format == Some(id) {
            continue;
        }
        let name = plan.str(row.name);
        if let Some(v) = r.slot(name) {
            out.push(format!("slot {name} {}", value(v)));
        }
    }
    // What the store keeps for each persisted state (LLP 1116 D5).
    for row in plan.slots.iter().filter(|s| s.persist) {
        let name = plan.str(row.name);
        let kept = r.persisted(name).map_or("-".to_string(), |v| value(&v));
        out.push(format!("store {name} {kept}"));
    }
    for d in &plan.derives {
        if d.owner.is_some() {
            continue;
        }
        let name = plan.str(d.name);
        if let Some(v) = r.derive(name) {
            out.push(format!("derive {name} {}", value(v)));
        }
    }
    for res in &plan.resources {
        if res.owner.is_some() {
            continue;
        }
        let name = plan.str(res.name);
        if let Some(v) = r.resource(name) {
            out.push(format!("resource {name} {}", value(v)));
        }
    }
    // Each queue's waiting sends (LLP 1092 D12), in declaration order.
    let queued = r.queued();
    for m in (plan.mutations.iter()).filter(|m| m.mode == exact_plan::MutationMode::Queue) {
        let name = plan.str(m.name);
        let n = queued
            .iter()
            .find(|(q, _)| q == name)
            .map_or(0, |(_, n)| *n);
        out.push(format!("queued {name} {n}"));
    }
    // The runner's own scroll to a fragment (LLP 1153 D5) is a host's effect
    // of a router change once its content settles, which the semantics leaves
    // out as it leaves out the change a host is sent: no app wrote it.
    for c in (r.take_commands().into_iter()).filter(|c| c.name != "scrollToFragment") {
        let args: String = c.args.iter().map(|a| format!(" {}", value(a))).collect();
        out.push(format!("command {}{args}", c.name));
    }
    for id in observed(r) {
        let Some(n) = r.kernel().node(id) else {
            continue;
        };
        if let Some(t) = n.props.str(PropId::TestId) {
            // A `time`'s text is the runner's live time (LLP 1126 D6), a
            // presentation the semantics leaves out (`OMITTED_KINDS`).
            let live = n.props.str(PropId::SemanticTag) == Some("time")
                && n.props.get(PropId::Datetime).is_some();
            let text = (n.props.str(PropId::Text))
                .filter(|_| !live)
                .map_or("-".to_string(), quote);
            out.push(format!("view {} {text}", quote(t)));
        }
    }
}

/// Boot `plan` against `oracle`, deliver `events`, and return the
/// observation lines and the source (with its transcript).
///
/// An event is delivered as every host delivers one, at the current time
/// (`Runner::dispatch_at`): the work already due fires first, then the
/// event, which runs even when that work refused (`Contract.Observe.dispatchAt`).
pub fn run(plan: Plan, oracle: Oracle, events: &[Event]) -> (Vec<String>, Option<Oracle>) {
    let (mut driver, mut out) = Driver::new(plan, oracle);
    for event in events {
        out.extend(driver.step(event));
    }
    (out, Some(driver.oracle))
}

/// A booted runner. Each delivery returns exactly one block of [`run`]'s observation.
pub struct Driver {
    plan: Plan,
    runner: Option<Runner<Oracle>>,
    oracle: Oracle,
}

/// A rendered test target and the actions its input handlers name.
#[derive(Clone, Debug)]
pub struct Control {
    pub id: String,
    pub press: Option<String>,
    pub input: Option<String>,
}

impl Driver {
    /// Boot once, retaining the oracle even when boot refuses.
    pub fn new(plan: Plan, oracle: Oracle) -> (Self, Vec<String>) {
        let kept = oracle.handle();
        let mut out = vec!["== boot".into()];
        let runner = match boot(plan.clone(), oracle) {
            Err(e) => {
                out.extend(["outcome refused".into(), format!("# {e:?}")]);
                None
            }
            Ok(mut r) => {
                out.push("outcome ok".into());
                trapped(&r, 0, &mut out);
                for res in &plan.resources {
                    // Only what the runner answers itself: one of the app's
                    // sources may be asked nothing at boot (a closed `when`,
                    // LLP 1161.002) and asked of the oracle later.
                    if answers_itself(&plan, res) {
                        let name = plan.str(res.name);
                        // Only an answer: a read held, refused or failed shows
                        // its placeholder, which `failed`, `pending` and
                        // `current` read as no answer; with no fact the
                        // semantics leaves a module's read out.
                        let unanswered = r.resource_is_placeholder(name)
                            || r.failed_resources().iter().any(|(n, _)| *n == name)
                            || r.pending().iter().any(|(n, _)| n == name);
                        if let Some(v) = r.resource(name).filter(|_| !unanswered).cloned() {
                            r.data()
                                .facts
                                .borrow_mut()
                                .push((name.to_string(), res.ty, v));
                        }
                    }
                }
                state(&mut r, &plan, &mut out);
                Some(r)
            }
        };
        (
            Self {
                plan,
                runner,
                oracle: kept,
            },
            out,
        )
    }

    /// Whether another event can be delivered.
    pub fn live(&self) -> bool {
        self.runner.is_some()
    }

    /// Deliver one event; a refused boot returns no further blocks.
    pub fn step(&mut self, event: &Event) -> Vec<String> {
        if !self.live() {
            return Vec::new();
        }
        let r = self.runner.as_mut().expect("live runner");
        let mut before = Vec::new();
        state(r, &self.plan, &mut before);
        let mut out = vec![format!("== {}", event.label())];
        let journaled = r.journal_start() + r.journal().count();
        let ((result, receipts), ran) = r.trace_commits(|r| apply(r, event));
        let traced = ran
            .iter()
            .filter(|l| l.starts_with("ran ") && l.ends_with(" ok"))
            .count();
        let interrupted = match result {
            Ok(()) => {
                out.push("outcome ok".into());
                false
            }
            Err(DeliveryError::Runner(e)) => {
                out.extend(["outcome refused".into(), format!("# {e:?}")]);
                false
            }
            Err(DeliveryError::HeldInputLimit) => {
                out.extend([
                    "outcome interrupted".into(),
                    format!("# input still held after {} resumptions; inspect the due tasks and continuations", TIMER_FIRE_LIMIT),
                ]);
                true
            }
        };
        out.extend(ran);
        trapped(r, journaled, &mut out);
        let mut after = Vec::new();
        state(r, &self.plan, &mut after);
        let moved_without_trace = traced == 0 && before != after;
        if (receipts > traced || moved_without_trace) && !out.iter().any(|l| l == OMITTED_COMMIT) {
            out.push(OMITTED_COMMIT.into());
        }
        if moved_without_trace && !out.iter().any(|l| l == "untraced configuration moved") {
            out.push("untraced configuration moved".into());
        }
        out.extend(module_moved(r, &self.plan));
        out.extend(after);
        if interrupted {
            self.runner = None;
        }
        out
    }

    pub(crate) fn mutation_requests(&self) -> u64 {
        self.runner.as_ref().map_or(0, Runner::mutation_requests)
    }

    pub(crate) fn soon(&self) -> Option<f64> {
        let r = self.runner.as_ref().filter(|_| self.live())?;
        let now = r.now_ms();
        r.tasks()
            .into_iter()
            .filter_map(|(_, at)| at)
            .filter(|at| at.is_finite() && now < *at && *at <= now + 1.0)
            .reduce(f64::max)
            .map(|at| at - now)
    }

    /// Controls among the same live elements whose `view` lines the observation prints.
    pub fn controls(&self) -> Vec<Control> {
        let Some(r) = self.runner.as_ref().filter(|_| self.live()) else {
            return Vec::new();
        };
        let mut seen = std::collections::BTreeSet::new();
        observed(r)
            .into_iter()
            .filter_map(|view| {
                let id = r
                    .kernel()
                    .node(view)?
                    .props
                    .str(PropId::TestId)?
                    .to_string();
                if !seen.insert(id.clone()) {
                    return None;
                }
                let (node, _) = r.site_of(view)?;
                let action = |kind| {
                    self.plan
                        .node(node)
                        .handlers
                        .iter()
                        .map(|h| self.plan.handler(h))
                        .find(|h| h.event == kind)
                        .map(|h| self.plan.str(self.plan.action(h.action).name).to_string())
                };
                Some(Control {
                    id,
                    press: action(exact_plan::EventKind::Press),
                    input: action(exact_plan::EventKind::Input)
                        .or_else(|| action(exact_plan::EventKind::Change)),
                })
            })
            .collect()
    }
}

/// The bindings that trapped since journal line `from` (counted from boot),
/// as `#` notes: each row was unset and the runner went on (LLP 1017.003
/// D3), which `compare` reads where the runner passed an evaluation bound.
fn trapped(r: &Runner<Oracle>, from: usize, out: &mut Vec<String>) {
    let skip = from.saturating_sub(r.journal_start());
    for line in r
        .journal()
        .skip(skip)
        .filter(|l| l.contains(" trapped Trap("))
    {
        out.push(format!("# {line}"));
    }
}

/// The plan node of the first element with `test_id` after `events`, by
/// the same boot and delivery as [`run`]: where a step's target or a
/// differing view line was declared (`contract::SourceMap::node`).
pub fn site(plan: Plan, oracle: Oracle, events: &[Event], test_id: &str) -> Option<usize> {
    let mut r = boot(plan, oracle).ok()?;
    for e in events {
        if matches!(apply(&mut r, e).0, Err(DeliveryError::HeldInputLimit)) {
            return None;
        }
    }
    let view = find(&r, test_id)?;
    r.site_of(view).map(|(node, _)| node.0 as usize)
}

#[derive(Debug)]
pub(crate) enum DeliveryError {
    Runner(RunnerError),
    HeldInputLimit,
}

/// One event at the runner's current time, as a host delivers it: a host
/// attaches a listener only where the view handles the event
/// (`Runner::handlers_of`), so an event the view has no handler for reaches
/// nothing and fires nothing due; one it handles fires what is due first
/// (`Runner::dispatch_at`), and the event's refusal, else the due work's, is
/// the outcome (`Contract.Observe.dispatchAt`).
fn deliver<D: DataSource>(
    r: &mut Runner<D>,
    view: ViewId,
    event: HostEvent,
) -> (Result<(), DeliveryError>, usize) {
    let kind = match &event {
        HostEvent::Press => Some(exact_plan::EventKind::Press),
        HostEvent::Change(_) => Some(exact_plan::EventKind::Change),
        HostEvent::Input(_) => Some(exact_plan::EventKind::Input),
        _ => None,
    };
    if !kind.is_some_and(|k| r.handlers_of(view).contains(&k)) {
        let result = r.dispatch(view, event);
        let receipts = usize::from(result.is_ok());
        return (result.map(drop).map_err(DeliveryError::Runner), receipts);
    }
    let now = r.now_ms();
    let handler = std::sync::Arc::new(std::sync::OnceLock::new());
    let outcome = handler.clone();
    let mut advanced = r.dispatch_at_with_receipt(view, event, now, move |stood| {
        let _ = outcome.set(stood);
    });
    let mut receipts = 0;
    let mut refusal = None;
    for resumes in 0..=TIMER_FIRE_LIMIT {
        receipts += advanced.receipts.len();
        if handler.get() == Some(&false) {
            return (
                Err(DeliveryError::Runner(
                    advanced.error.expect("the handler refused"),
                )),
                receipts,
            );
        }
        refusal = refusal.or(advanced.error);
        if !advanced.needs_apply || handler.get().is_some() {
            return (
                refusal.map_or(Ok(()), |e| Err(DeliveryError::Runner(e))),
                receipts,
            );
        }
        if resumes == TIMER_FIRE_LIMIT {
            break;
        }
        // Observe the held input in this step. Stop at its receipt so any
        // work it arms is observed separately by the script's landing.
        advanced = r.advance_one_timed(now);
    }
    (Err(DeliveryError::HeldInputLimit), receipts)
}

/// Whether the runner answers resource `res` itself, so that its boot value
/// is a host fact: one of its own sources (but a transport's or MIDI port's,
/// which change as they play), or a single read of a native module's name,
/// which the module's substitute answers (`runner/src/runner/modules.rs`).
/// A module read per element (`each`) has no one fact; the semantics leaves
/// it out (`module` in the oracle's text).
fn answers_itself(plan: &Plan, res: &exact_plan::ResourcesRow) -> bool {
    let source = plan.str(res.source);
    (exact_plan::runner_owned_source(source) && !matches!(source, "exactTransport" | "exactMIDI"))
        || (plan.module_named(source).is_some() && res.each.len == 0)
}

/// The start of the note a step carries when a module's read holds other
/// than at boot.
pub const MODULE_MOVED: &str = "# outside: a module's answer moved";

/// A [`MODULE_MOVED`] note for each module read whose value is no longer its
/// boot fact: the module's state is the runner's (a permission, a preferred
/// value, a send's answer), and the semantics holds the boot answer, so what
/// the step shows from here on is outside it.
fn module_moved(r: &mut Runner<Oracle>, plan: &Plan) -> Vec<String> {
    let facts = r.data().facts.clone();
    let facts = facts.borrow();
    facts
        .iter()
        .filter(|(name, _, _)| {
            plan.resources.iter().any(|res| {
                plan.str(res.name) == name && plan.module_named(plan.str(res.source)).is_some()
            })
        })
        .filter(|(name, _, boot)| r.resource(name).map(value) != Some(value(boot)))
        .map(|(name, _, _)| {
            format!("{MODULE_MOVED}: resource {name} no longer holds its boot answer")
        })
        .collect()
}

/// Commit kinds for which the semantics has no branch (LLP 1151 D3).
pub const OMITTED_KINDS: &[&str] = &[
    "a transport's or MIDI port's answer",
    "a re-ask",
    "a wake's delivery and expiry",
    "a drop deadline",
    "a transport-end action",
    "the advance tail's presence",
    "polls",
    "live times",
    "text-axis frames",
];

/// A receipt with no modeled commit. Property checks must exclude this step from `after`.
pub const OMITTED_COMMIT: &str = "# a commit the semantics has no branch for";

/// Deliver a primitive event, retaining successful receipts even when a later commit refuses.
pub(crate) fn apply<D: DataSource>(
    r: &mut Runner<D>,
    e: &Event,
) -> (Result<(), DeliveryError>, usize) {
    match e {
        Event::Tap(t) | Event::Type(t, _) => match find(r, t) {
            Some(view) => deliver(
                r,
                view,
                match e {
                    Event::Type(_, s)
                        if r.handlers_of(view).contains(&exact_plan::EventKind::Input) =>
                    {
                        HostEvent::Input(ControlValue::Text(s.clone()))
                    }
                    Event::Type(_, s) => HostEvent::Change(ControlValue::Text(s.clone())),
                    _ => HostEvent::Press,
                },
            ),
            None => (Err(DeliveryError::Runner(RunnerError::UnknownView(0))), 0),
        },
        Event::Clock(ms) | Event::TestClock(ms) => {
            let a = r.advance_timed(r.now_ms() + ms);
            (
                a.error.map_or(Ok(()), |e| Err(DeliveryError::Runner(e))),
                a.receipts.len(),
            )
        }
        Event::Land | Event::InputLand => {
            let a = r.land_then();
            (
                a.error.map_or(Ok(()), |e| Err(DeliveryError::Runner(e))),
                a.receipts.len(),
            )
        }
    }
}
