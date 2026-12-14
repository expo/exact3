//! Admission to ordered early input: a document whose every control and gesture target is
//! plain (LLP 1172.011.000 §9). The verdict is a function of the authored plan alone.
use crate::{active, plan::Plan, projection::props};
use exact_core_eval::{lower as lower_eval, run as eval_run, Scope, Step, Trap};
use exact_kernel_style::{NodeType, PropId};
use exact_plan::{
    ArmsId, BindingKind, Code, EventKind, HandlersRow, NodesId, NodesRow, Opcode, RegionKind,
    SlotsId, Stdlib, Value,
};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[derive(Deserialize)]
struct Rule<'a> {
    #[serde(borrow)]
    when: Vec<&'a str>,
    class: &'a str,
    #[serde(default)]
    awaited: bool,
    #[serde(borrow, default)]
    clause: Option<&'a str>,
}

#[derive(Clone, Copy, serde::Serialize)]
pub(crate) struct Decision {
    pub class: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awaited: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clause: Option<&'static str>,
}

/// The terminal's lines for the documents outside admission: the awaited row, the clause
/// that failed and the fix, one line for each clause.
pub(crate) fn notes<'a>(
    decisions: impl Iterator<Item = (&'a str, &'a Decision, Option<&'a exact_diag::Range>)>,
) -> String {
    let mut rows = BTreeMap::<_, Vec<String>>::new();
    for (file, decision, source) in decisions {
        if let (Some(awaited), Some(clause)) = (decision.awaited, decision.clause) {
            rows.entry((decision.class, clause, awaited))
                .or_default()
                .push(source.map_or_else(
                    || file.to_owned(),
                    |s| format!("{file} at {}:{}:{}", s.file, s.line, s.column),
                ));
        }
    }
    let mut text = String::new();
    for ((class, clause, awaited), files) in rows {
        let (row, fix) = awaited.split_once(": ").unwrap_or((awaited, ""));
        let fix = if clause == WRITER_ABSENT {
            REBUILD
        } else {
            fix
        };
        let more = files.len().saturating_sub(3);
        let named = files[..files.len() - more].join(", ");
        let rest = if more == 0 {
            String::new()
        } else {
            format!(" and {more} more")
        };
        text.push_str(&format!(
            "\nnote: {row} in {named}{rest} ({class}: {clause}): published without ordered early input; {fix}"
        ));
    }
    text
}

#[derive(Clone, Copy)]
enum Source {
    Node(usize),
    Binding(usize, BindingKind, u16),
    Handler(usize, EventKind),
    Region(usize),
    Slot(u32),
    Action(u32),
}

impl Source {
    fn binding(site: usize, binding: &exact_plan::BindingsRow) -> Self {
        Self::Binding(site, binding.kind, binding.id)
    }

    fn range(
        self,
        plan: &Plan,
        map: &contract::SourceMap,
        app: &std::path::Path,
    ) -> Option<exact_diag::Range> {
        let node = |site| map.node(site).map(|(path, (span, _))| (path, span));
        let (file, span) = match self {
            Self::Node(site) => node(site),
            Self::Binding(site, kind, id) => {
                map.binding_source(site, kind, id).or_else(|| node(site))
            }
            Self::Handler(site, event) => map.handler_source(site, event).or_else(|| node(site)),
            Self::Region(region) => map.region(region).map(|(path, (span, _))| (path, span)),
            Self::Slot(slot) => map.declared(plan.str(plan.slots[slot as usize].name)),
            Self::Action(action) => map.declared(plan.str(plan.actions[action as usize].name)),
        }?;
        crate::provenance::location(
            map,
            file,
            [span.line, span.col, span.line, span.end_col],
            app,
        )
        .ok()
    }
}

pub(crate) struct Admission {
    source: Option<Source>,
    pub decision: Decision,
    /// Whether the document has a control with state or a reader, or a gesture target.
    pub interactive: bool,
    pub fields: BTreeMap<usize, u32>,
    pub frozen: BTreeMap<usize, u32>,
}

impl Admission {
    pub(super) fn location(
        &self,
        plan: &Plan,
        map: &contract::SourceMap,
        app: &std::path::Path,
    ) -> Option<exact_diag::Range> {
        self.source?.range(plan, map, app)
    }
}

/// The document's one verdict. Every wrapper over the authored plan computes the same
/// verdict, because `classify` reads only the plan; a wrapper over an altered copy of the
/// plan is handed the document's verdict by `hand` before anything reads it.
pub(crate) fn for_plan<'a>(plan: &'a Plan) -> &'a Admission {
    verdict(plan)
}

fn verdict<'a>(plan: &'a Plan) -> &'a Rc<Admission> {
    plan.facts
        .early_input
        .get_or_init(|| Rc::new(classify(plan)))
}

/// Gives a wrapper that publishes part of `document` from an altered plan the document's
/// verdict: a split cold region and the route-lowered wrapper.
pub(crate) fn hand(document: &Plan, wrapper: &Plan) {
    let handed = wrapper.facts.early_input.set(Rc::clone(verdict(document)));
    debug_assert!(handed.is_ok(), "a wrapper classified its own part");
}

/// Whether the publisher gives this document the reference publisher's control bodies and
/// no recorder.
pub(crate) fn outside(plan: &Plan) -> bool {
    for_plan(plan).decision.awaited.is_some()
}

/// A publisher built with `EXACT_CONTROL_WRITER_ABSENT` set is this publisher without the
/// admitted writer: it admits no document, so every page takes the path of a page outside
/// admission, and each entry of the admitted writer refuses to run. A page outside
/// admission pays nothing for the admitted writer exactly when both publishers give it the
/// same bytes; the control sequences hold every such page to that.
const ABSENT: bool = option_env!("EXACT_CONTROL_WRITER_ABSENT").is_some();

/// What such a publisher says of itself: on the first line of its result, as the clause of
/// every document's decision, and where an entry of the admitted writer refuses to run.
const WRITER_ABSENT: &str = "this publisher was built without the admitted control writer";
const REBUILD: &str = "publish with a publisher built without EXACT_CONTROL_WRITER_ABSENT.";

/// The first statement of each entry of the admitted writer: its recorder, its drain and
/// its bodies. No page outside admission reaches one.
pub(crate) fn writer() {
    assert!(!ABSENT, "{WRITER_ABSENT}");
}

/// Whether this publisher was built without the admitted writer, as what it says of itself.
pub(crate) fn absent() -> Option<&'static str> {
    ABSENT.then_some(WRITER_ABSENT)
}

/// Heads a result with what a publisher without the admitted writer says of itself, so no
/// publication from such a build passes for the ordinary publisher's: the first line of the
/// plain output and the result's first key. A refused operation's result stays null.
pub(crate) fn mark(text: &mut String, result: &mut serde_json::Value, absent: Option<&str>) {
    if let Some(absent) = absent {
        text.insert_str(0, &format!("{absent}\n"));
        if !result.is_null() {
            result["admitted_control_writer"] = format!("absent: {absent}").into();
        }
    }
}

/// A rule's decision. A publisher without the admitted writer admits no document and gives
/// every decision that one clause, so every document's note names the build.
fn decide(rule: &Rule<'static>, absent: Option<&'static str>) -> Decision {
    Decision {
        class: rule.class,
        awaited: (rule.awaited || absent.is_some()).then_some(AWAITED),
        clause: absent.or(rule.clause),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Text,
    Choice,
}

/// A text field, one of the four discrete controls, or a control of a kind not recognised.
/// A native button is a gesture target, not a control.
fn control(plan: &Plan, site: usize, node: &NodesRow) -> Option<Option<Kind>> {
    if node.node_type == NodeType::TextInput as u8 {
        return Some(Some(Kind::Text));
    }
    if node.node_type != NodeType::Control as u8 {
        return None;
    }
    match literal_type(plan, site) {
        Some("button") => None,
        Some("checkbox" | "switch" | "range" | "select") => Some(Some(Kind::Choice)),
        _ => Some(None),
    }
}

/// The literal `type` of a native control, read from the plan without lowering: lowering
/// asks for the verdict.
fn literal_type<'a>(plan: &'a Plan, site: usize) -> Option<&'a str> {
    let binding = props::binding(plan, site, PropId::Type)?;
    let mut code = exact_plan::bytecode::instructions(plan.code(binding.expr));
    let (text, end) = (code.next()?.ok()?, code.next()?.ok()?);
    (text.op == Opcode::Str && end.op == Opcode::Return && code.next().is_none())
        .then(|| plan.str(exact_plan::StrId(text.args[0] as u32)))
}

fn model(plan: &Plan, site: usize) -> Vec<exact_plan::BindingsRow> {
    [PropId::Checked, PropId::Value]
        .into_iter()
        .filter_map(|prop| props::binding(plan, site, prop))
        .filter(|b| !exact_plan::bytecode::is_literal(plan, plan.code(b.expr)))
        .collect()
}

fn bound_slot(plan: &Plan, site: usize, binding: &exact_plan::BindingsRow) -> Option<u32> {
    if let Some((Opcode::LoadSlot, slot)) = crate::bindings::stops::direct_read(plan, binding.expr)
    {
        return Some(slot);
    }
    // A numeric range binds its HTML value through the scalar string conversion.
    if literal_type(plan, site) != Some("range") {
        return None;
    }
    let code = active::walk(plan, vec![binding.expr]);
    match code.as_slice() {
        [load, cast, ret]
            if load.op == Opcode::LoadSlot
                && cast.op == Opcode::Call
                && cast.args[0] == exact_plan::Stdlib::ToString as u64
                && ret.op == Opcode::Return =>
        {
            Some(load.args[0] as u32)
        }
        _ => None,
    }
}

/// The reader is exactly "store the argument in this slot": one parameter, no authored
/// argument, one write, and a body of the load, the store and the return.
fn stores_argument(plan: &Plan, handler: &HandlersRow, slot: u32) -> bool {
    let action = plan.action(handler.action);
    let code = active::walk(plan, vec![action.body]);
    handler.args.len == 0
        && action.params.len == 1
        && action
            .writes
            .iter()
            .map(|w| plan.write(w).slot.0)
            .eq([slot])
        && matches!(code.as_slice(), [load, store, ret]
            if load.op == Opcode::LoadParam
                && load.args[0] == 0
                && store.op == Opcode::StoreSlot
                && store.args[0] == u64::from(slot)
                && ret.op == Opcode::Return)
}

/// The elements and regions a node sits in, at every depth.
fn enclosing(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let (mut nodes, mut regions) = (BTreeSet::new(), BTreeSet::new());
    let mut pending = vec![(parent, arm)];
    while let Some((parent, arm)) = pending.pop() {
        if let Some(id) = parent {
            if nodes.insert(id.0 as usize) {
                let node = plan.node(id);
                pending.push((node.parent, node.arm));
            }
        }
        if let Some(id) = arm {
            let region = plan.arms[id.0 as usize].region.0 as usize;
            if regions.insert(region) {
                pending.push((plan.regions[region].parent, plan.regions[region].arm));
            }
        }
    }
    (nodes, regions)
}

/// Every expression a node carries: its attributes, its styles and its drawing arguments.
fn codes(plan: &Plan, node: &NodesRow) -> Vec<(exact_plan::BindingsRow, Code)> {
    let mut codes: Vec<_> = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .map(|b| (b, b.expr))
        .collect();
    if let (Some(surface), Some(first)) = (node.surface, codes.first().copied()) {
        for arg in plan.surfaces[surface.0 as usize].args.iter() {
            codes.push((first.0, plan.surface_args[arg.0 as usize].expr));
        }
    }
    codes
}

/// Evaluates pure `When`/`Match` guard expressions at initial root state `S_0` for routed
/// cold documents so controls and gesture targets inside provably unmounted cold-absent
/// branches (e.g. a closed modal) are excluded from `owners` and `judged`.
struct ColdS0<'a> {
    plan: &'a Plan<'a>,
    slots: Vec<Value>,
    known_slots: Vec<bool>,
    derives: RefCell<Vec<Option<Value>>>,
}

struct S0Scope<'a>(&'a ColdS0<'a>);

impl Scope for S0Scope<'_> {
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        let idx = slot.0 as usize;
        if self.0.known_slots.get(idx).copied().unwrap_or(false) {
            Ok(self.0.slots[idx].clone())
        } else {
            Err(Trap::Malformed { pc })
        }
    }
    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        if let Some(val) = self.0.derives.borrow()[index as usize].clone() {
            return Ok(val);
        }
        let d = &self.0.plan.derives[index as usize];
        if d.owner.is_some() || d.unsettled {
            return Err(Trap::Malformed { pc });
        }
        let val = self.0.eval(d.body).ok_or(Trap::Malformed { pc })?;
        self.0.derives.borrow_mut()[index as usize] = Some(val.clone());
        Ok(val)
    }
    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        let body = self.0.plan.derives.get(id as usize)?.body;
        lower_eval(self.0.plan.code(body)).ok().map(Rc::from)
    }
    fn cut(&self, _region: Option<u32>) -> Option<u16> {
        Some(0)
    }
}

impl<'a> ColdS0<'a> {
    fn new(plan: &'a Plan<'a>) -> Option<Self> {
        if plan.facts.route_arms.is_none() || !plan.resources.is_empty() {
            return None;
        }
        let mut s0 = Self {
            plan,
            slots: vec![Value::Unit; plan.slots.len()],
            known_slots: vec![false; plan.slots.len()],
            derives: RefCell::new(vec![None; plan.derives.len()]),
        };
        for (i, s) in plan.slots.iter().enumerate() {
            if plan.router == Some(SlotsId(i as u32)) || s.owner.is_some() || s.persist {
                continue;
            }
            let ops = active::walk(plan, vec![s.init]);
            if ops.iter().any(|ins| {
                matches!(
                    ins.op,
                    Opcode::LoadSlot
                        | Opcode::LoadDerive
                        | Opcode::LoadResource
                        | Opcode::PendingResource
                        | Opcode::HasMoreResource
                        | Opcode::CappedResource
                        | Opcode::PendingMoreResource
                        | Opcode::FailedMoreResource
                        | Opcode::FailureMoreResource
                        | Opcode::FailedResource
                        | Opcode::FailureResource
                        | Opcode::CurrentResource
                        | Opcode::PendingMutation
                        | Opcode::FailedMutation
                        | Opcode::FailureMutation
                )
            }) {
                continue;
            }
            if let Ok(steps) = lower_eval(plan.code(s.init)) {
                if let Ok(val) = eval_run(&steps, plan, &mut S0Scope(&s0)) {
                    s0.slots[i] = val;
                    s0.known_slots[i] = true;
                }
            }
        }
        Some(s0)
    }

    fn pure_s0(&self, code: Code) -> bool {
        active::walk(self.plan, vec![code])
            .iter()
            .all(|ins| match ins.op {
                Opcode::LoadSlot => self
                    .known_slots
                    .get(ins.args[0] as usize)
                    .copied()
                    .unwrap_or(false),
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::PendingMutation
                | Opcode::FailedMutation
                | Opcode::FailureMutation
                | Opcode::LoadParam
                | Opcode::LoadItem
                | Opcode::LoadIndex
                | Opcode::LoadBound => false,
                Opcode::LoadDerive => {
                    let Some(d) = self.plan.derives.get(ins.args[0] as usize) else {
                        return false;
                    };
                    d.owner.is_none() && !d.unsettled
                }
                Opcode::Call => !Stdlib::from_wire(ins.args[0] as u8).is_some_and(|f| {
                    matches!(
                        f,
                        Stdlib::PerformanceNow
                            | Stdlib::SearchParam
                            | Stdlib::Fragment
                            | Stdlib::SharedFiles
                            | Stdlib::Frame
                            | Stdlib::Measure
                            | Stdlib::RangeFrame
                            | Stdlib::ElementFromPoint
                            | Stdlib::ElementsFromPoint
                            | Stdlib::QuerySelectorAll
                            | Stdlib::Top
                            | Stdlib::Stack
                    )
                }),
                _ => true,
            })
    }

    fn eval(&self, code: Code) -> Option<Value> {
        if !self.pure_s0(code) {
            return None;
        }
        let steps = lower_eval(self.plan.code(code)).ok()?;
        eval_run(&steps, self.plan, &mut S0Scope(self)).ok()
    }

    fn absent(&self, mut parent: Option<NodesId>, mut arm: Option<ArmsId>) -> bool {
        loop {
            if let Some(arm_id) = arm {
                let reg_id = self.plan.arm(arm_id).region;
                let region = self.plan.region(reg_id);
                if self.plan.route_arm(reg_id.0).is_none()
                    && matches!(region.kind, RegionKind::When | RegionKind::Match)
                {
                    if let Some(arm_idx) = region.arms.iter().position(|a| a == arm_id) {
                        if let Some(val) = self.eval(region.subject) {
                            let unmatched = match (region.kind, val) {
                                (RegionKind::When, Value::Bool(cond)) => {
                                    (arm_idx == 0 && !cond) || (arm_idx == 1 && cond)
                                }
                                (RegionKind::Match, Value::Option(None)) => arm_idx == 0,
                                (RegionKind::Match, Value::Option(Some(_))) => arm_idx == 1,
                                _ => false,
                            };
                            if unmatched {
                                return true;
                            }
                        }
                    }
                }
                parent = region.parent;
                arm = region.arm;
            } else if let Some(pid) = parent {
                let node = self.plan.node(pid);
                parent = node.parent;
                arm = node.arm;
            } else {
                return false;
            }
        }
    }
}

fn classify(plan: &Plan) -> Admission {
    let mut facts = BTreeMap::new();
    let routed = plan.router.is_some();
    let reads = |code: Code| active::access(plan, code, Opcode::LoadSlot);
    let cold_s0 = ColdS0::new(plan);
    let in_doc = |parent: Option<NodesId>, arm: Option<ArmsId>| {
        (plan.facts.route_arms.is_none() || crate::regions::included(plan, parent, arm))
            && !cold_s0.as_ref().is_some_and(|s0| s0.absent(parent, arm))
    };
    // Each control: its one binding to state is its value or checked, loading directly a
    // root slot that no other control binds.
    let mut owners = BTreeMap::new();
    let mut controls = BTreeMap::new();
    for (site, node) in plan.nodes.iter().enumerate() {
        if !in_doc(node.parent, node.arm) {
            continue;
        }
        let Some(kind) = control(plan, site, &node) else {
            continue;
        };
        let bound = model(plan, site);
        let reads = |event: EventKind| {
            let mut handlers = node.handlers.iter();
            handlers.any(|id| plan.handler(id).event == event)
        };
        let reader = reads(EventKind::Input) || reads(EventKind::Change);
        let reader_at = if reads(EventKind::Input) {
            Source::Handler(site, EventKind::Input)
        } else if reader {
            Source::Handler(site, EventKind::Change)
        } else {
            Source::Node(site)
        };
        let bound_at = bound
            .first()
            .map_or(reader_at, |binding| Source::binding(site, binding));
        // An open change offer is retired at a persisted pagehide without delivery, so a
        // text field read only by `change` can lose a draft across a kept history entry.
        if kind == Some(Kind::Text) && reads(EventKind::Change) && !reads(EventKind::Input) {
            facts.entry("change-only").or_insert(reader_at);
        }
        if bound.is_empty() && !reader {
            // A literal or unbound control nobody reads holds no state of the app.
            if kind.is_none() && !node.handlers.is_empty() {
                facts.entry("indirect").or_insert(Source::Node(site));
            }
            controls.insert(site, None);
            continue;
        }
        if reader {
            facts
                .entry(if kind == Some(Kind::Text) {
                    "text"
                } else {
                    "choice"
                })
                .or_insert(reader_at);
        }
        let slot = match (kind, bound.as_slice()) {
            (Some(_), [binding]) => bound_slot(plan, site, binding).filter(|slot| {
                let slot = &plan.slots[*slot as usize];
                slot.owner.is_none() && !slot.persist
            }),
            _ => None,
        };
        let Some(slot) = slot else {
            facts.entry("indirect").or_insert(bound_at);
            controls.insert(site, None);
            continue;
        };
        if crate::admission::repeated(plan, node.parent, node.arm) {
            facts.entry("repeated").or_insert(bound_at);
        }
        if owners.insert(slot, site).is_some() {
            facts.entry("shared").or_insert(bound_at);
        }
        if !reader {
            // A bound control nobody reads has no reader that stores its argument.
            facts.entry("reader").or_insert(bound_at);
        }
        controls.insert(site, Some(slot));
    }
    // Each control's reader stores its argument in the control's slot and does nothing
    // else, and nothing but that reader, on that control, assigns the slot.
    let mut own = BTreeMap::new();
    for (&slot, &site) in &owners {
        for id in plan.node(NodesId(site as u32)).handlers.iter() {
            let handler = plan.handler(id);
            if !matches!(handler.event, EventKind::Input | EventKind::Change) {
                continue;
            }
            if !stores_argument(plan, &handler, slot) {
                facts
                    .entry("reader")
                    .or_insert(Source::Action(handler.action.0));
            }
            if own
                .insert(handler.action.0, (slot, site))
                .is_some_and(|other| other != (slot, site))
            {
                facts
                    .entry("foreign")
                    .or_insert(Source::Handler(site, handler.event));
            }
        }
    }
    // Actions reachable ONLY from `mutation.then` cannot fire before cold adoption and
    // drain complete, because no network reply is delivered before boot.
    let mut live_triggers = BTreeSet::new();
    let mut excluded_route_handlers = BTreeSet::new();
    for node in plan.nodes.iter() {
        let included = in_doc(node.parent, node.arm);
        for id in node.handlers.iter() {
            let aid = plan.handler(id).action.0;
            if included {
                live_triggers.insert(aid);
            } else {
                excluded_route_handlers.insert(aid);
            }
        }
    }
    let async_elsewhere: Vec<u32> = plan
        .timers
        .iter()
        .map(|t| t.action.0)
        .chain(plan.module_events.iter().map(|m| m.action.0))
        .chain(plan.tools.iter().map(|t| t.action.0))
        .chain(plan.sequences.iter().filter_map(|s| s.ended).map(|a| a.0))
        .collect();
    live_triggers.extend(async_elsewhere.iter().copied());
    let then_only: BTreeSet<u32> = plan
        .mutations
        .iter()
        .filter_map(|m| m.then)
        .map(|a| a.0)
        .filter(|aid| !live_triggers.contains(aid) && !excluded_route_handlers.contains(aid))
        .collect();
    for (action, row) in plan.actions.iter().enumerate() {
        let aid = action as u32;
        if then_only.contains(&aid)
            || (plan.facts.route_arms.is_some()
                && excluded_route_handlers.contains(&aid)
                && !live_triggers.contains(&aid))
        {
            continue;
        }
        let assigned = row.writes.iter().map(|w| plan.write(w).slot.0);
        let reader = own.get(&aid);
        if assigned
            .filter(|slot| owners.contains_key(slot))
            .any(|slot| reader.is_none_or(|(own, _)| *own != slot))
        {
            facts.entry("foreign").or_insert(Source::Action(aid));
        }
    }
    if let Some(action) = async_elsewhere
        .iter()
        .find(|action| own.contains_key(action))
    {
        facts.entry("foreign").or_insert(Source::Action(*action));
    }
    if let Some(m) = plan
        .mutations
        .iter()
        .find(|m| owners.contains_key(&m.slot.0))
    {
        facts.entry("foreign").or_insert(Source::Slot(m.slot.0));
    }
    // Each gesture: a press is on a button or, on a routed page, a discrete control; its
    // action reads controls' slots directly; the slots it assigns change during a replay.
    let mut targets = BTreeSet::new();
    let mut read = BTreeSet::new();
    let mut replayed: BTreeSet<u32> = owners.keys().copied().collect();
    let mut recorded = false;
    for (site, node) in plan.nodes.iter().enumerate() {
        if !in_doc(node.parent, node.arm) {
            continue;
        }
        for id in node.handlers.iter() {
            let handler = plan.handler(id);
            if own.get(&handler.action.0).is_some_and(|(_, owner)| {
                *owner != site || !matches!(handler.event, EventKind::Input | EventKind::Change)
            }) {
                facts
                    .entry("foreign")
                    .or_insert(Source::Handler(site, handler.event));
            }
            if !matches!(
                handler.event,
                EventKind::Press
                    | EventKind::Submit
                    | EventKind::Key
                    | EventKind::Keycapture
                    | EventKind::Keyup
            ) {
                continue;
            }
            targets.insert(site);
            if handler.event == EventKind::Press {
                let button = crate::projection::nodes::plan_element(plan, &node)
                    .is_ok_and(|(tag, _)| tag == "button");
                let discrete = routed && control(plan, site, &node) == Some(Some(Kind::Choice));
                if !button && !discrete {
                    facts
                        .entry("other-target")
                        .or_insert(Source::Handler(site, handler.event));
                }
            }
            if matches!(handler.event, EventKind::Press | EventKind::Submit) {
                recorded = true;
                let action = plan.action(handler.action);
                replayed.extend(action.writes.iter().map(|w| plan.write(w).slot.0));
            }
            for code in active::handler_codes(plan, &handler) {
                for derive in active::access(plan, code, Opcode::LoadDerive) {
                    if reads(plan.derives[derive as usize].body)
                        .iter()
                        .any(|s| owners.contains_key(s))
                    {
                        facts
                            .entry("derived")
                            .or_insert(Source::Handler(site, handler.event));
                    }
                }
                read.extend(reads(code));
            }
        }
    }
    if let Some(&source) = facts.get("choice").filter(|_| !recorded) {
        facts.insert("unrecorded", source);
    }
    // Nothing else about a control or a gesture target reads state a replay changes: a
    // slot a control binds, or one a recorded press or submit assigns.
    let changes = |code: Code| reads(code).iter().any(|slot| replayed.contains(slot));
    if let Some(slot) = plan.router.filter(|slot| replayed.contains(&slot.0)) {
        // The route decides which panes are present and can act.
        facts
            .entry("dependent-presence")
            .or_insert(Source::Slot(slot.0));
    }
    let judged: BTreeSet<usize> = controls.keys().copied().chain(targets).collect();
    for &site in &judged {
        let node = plan.node(NodesId(site as u32));
        let slot = controls.get(&site).copied().flatten();
        for (binding, code) in codes(plan, &node) {
            // The model binding, and a row the compiler implies from it, load the control's
            // own slot.
            let own = slot.is_some()
                && code == binding.expr
                && binding.kind == BindingKind::Prop
                && bound_slot(plan, site, &binding) == slot
                && (!binding.written
                    || [PropId::Checked as u16, PropId::Value as u16].contains(&binding.id));
            if !own && changes(code) {
                facts
                    .entry("dependent-attribute")
                    .or_insert(Source::binding(site, &binding));
            }
        }
        let (elements, regions) = enclosing(plan, node.parent, node.arm);
        if let Some(region) = regions.into_iter().find(|region| {
            let region = &plan.regions[*region];
            changes(region.subject) || changes(region.key)
        }) {
            facts
                .entry("dependent-presence")
                .or_insert(Source::Region(region));
        }
        if let Some(source) = elements.into_iter().find_map(|element| {
            codes(plan, &plan.node(NodesId(element as u32)))
                .into_iter()
                .find(|(_, code)| changes(*code))
                .map(|(binding, _)| Source::binding(element, &binding))
        }) {
            facts.entry("dependent-ancestor").or_insert(source);
        }
    }
    // Its options and children, and the regions among them.
    for (site, node) in plan.nodes.iter().enumerate() {
        if !in_doc(node.parent, node.arm) {
            continue;
        }
        let (elements, _) = enclosing(plan, node.parent, node.arm);
        if judged.contains(&site) || !elements.iter().any(|element| judged.contains(element)) {
            continue;
        }
        if let Some((binding, _)) = codes(plan, &node)
            .into_iter()
            .find(|(_, code)| changes(*code))
        {
            facts
                .entry("dependent-children")
                .or_insert(Source::binding(site, &binding));
        }
    }
    for (index, region) in plan.regions.iter().enumerate() {
        if !in_doc(region.parent, region.arm) {
            continue;
        }
        let (elements, _) = enclosing(plan, region.parent, region.arm);
        if elements.iter().any(|element| judged.contains(element))
            && (changes(region.subject) || changes(region.key))
        {
            facts
                .entry("dependent-children")
                .or_insert(Source::Region(index));
        }
    }
    let rules: Vec<Rule<'static>> = serde_json::from_str(include_str!("admission.json")).unwrap();
    let rule = rules
        .into_iter()
        .find(|r| r.when.iter().all(|fact| facts.contains_key(fact)))
        .expect("the empty condition covers every plan");
    let decision = decide(&rule, absent());
    let awaited = decision.awaited.is_some();
    let fields: BTreeMap<_, _> = owners
        .iter()
        .filter(|(slot, _)| !awaited && read.contains(slot))
        .map(|(&slot, &site)| (site, slot))
        .collect();
    // A native click toggles a discrete control before its change reader receives the value.
    let frozen = fields
        .iter()
        .filter(|(site, _)| {
            routed
                && plan
                    .node(NodesId(**site as u32))
                    .handlers
                    .iter()
                    .any(|id| plan.handler(id).event == EventKind::Press)
        })
        .map(|(&site, &slot)| (site, slot))
        .collect();
    Admission {
        source: rule
            .when
            .first()
            .and_then(|fact| facts.get(fact))
            .copied()
            .filter(|_| rule.awaited && absent().is_none()),
        frozen,
        interactive: !owners.is_empty() || !judged.is_empty(),
        decision,
        fields,
    }
}

const AWAITED: &str = "early-control-interference: bind each control's value or checked to its own root state, make its reader only store its argument there, read a text field at input, let nothing else about a control or a button read state a control or a press changes, and read state directly from a button or discrete control.";

#[cfg(test)]
mod tests {
    use super::*;

    fn class(routes: bool, state: &str, view: &str) -> &'static str {
        let routes = if routes {
            "routes nav\n  home \"/\"\n"
        } else {
            ""
        };
        let source = format!("{routes}component App\n{state}  view\n    column\n{view}");
        let raw = contract::compile(&source).expect(&source);
        for_plan(&Plan::new(&raw)).decision.class
    }

    const PAIR: &str = "  state a = false\n  state b = false\n  state saved = \"\"\n  action setA(v: bool)\n    a = v\n  action setB(v: bool)\n    b = v\n  action save\n    saved = `${a},${b}`\n";
    const TEXT: &str =
        "  state name = \"\"\n  state saved = \"\"\n  action save\n    saved = name\n";
    const SAVE: &str = "      button \"Save\" press=save\n";

    fn boxes(second: &str) -> String {
        format!(
            "      input type=\"checkbox\" checked=a change=setA aria-label=\"A\"\n{second}{SAVE}"
        )
    }

    #[test]
    fn a_page_of_plain_controls_is_admitted_routed_or_not() {
        let plain = boxes("      input type=\"checkbox\" checked=b change=setB aria-label=\"B\"\n");
        assert_eq!(class(true, PAIR, &plain), "choices");
        assert_eq!(class(false, PAIR, &plain), "choices");
        let field = format!("  action edit(v: string)\n    name = v\n{TEXT}");
        let view = format!("      input value=name input=edit aria-label=\"Name\"\n{SAVE}");
        assert_eq!(class(true, &field, &view), "editors");
        assert_eq!(class(false, &field, &view), "editors");
        assert_eq!(class(true, TEXT, SAVE), "no-reader");
    }

    #[test]
    fn a_numeric_range_binds_its_slot_through_the_string_conversion() {
        let state = "  state amount = 1\n  state saved = 0\n  action edit(v: number)\n    amount = v\n  action save\n    saved = amount\n";
        let view = format!(
            "      input type=\"range\" value=amount input=edit aria-label=\"Amount\"\n{SAVE}"
        );
        assert_eq!(class(true, state, &view), "choices");
        let offset = view.replace("value=amount", "value=(amount + 1)");
        assert_eq!(class(true, state, &offset), "indirect-binding");
    }

    /// Each clause of the definition refuses the page that fails it alone.
    #[test]
    fn each_clause_refuses_a_control_that_is_not_plain() {
        let second = |rest: &str| {
            boxes(&format!(
                "      input type=\"checkbox\" checked=b change=setB aria-label=\"B\"{rest}\n"
            ))
        };
        for (clause, routed, state, view) in [
            ("dependent-attribute", true, PAIR.to_string(), second(" disabled=a")),
            ("dependent-attribute", false, PAIR.to_string(), second(" disabled=a")),
            ("dependent-attribute", true, PAIR.to_string(), second(" inert=a")),
            (
                "dependent-presence",
                true,
                PAIR.to_string(),
                boxes("      if !a\n        input type=\"checkbox\" checked=b change=setB aria-label=\"B\"\n"),
            ),
            (
                "dependent-ancestor",
                true,
                PAIR.to_string(),
                boxes("      column inert=a\n        input type=\"checkbox\" checked=b change=setB aria-label=\"B\"\n"),
            ),
            ("shared-slot", true, PAIR.to_string(), second("").replace("checked=b", "checked=a")),
            ("indirect-binding", true, PAIR.to_string(), second("").replace("checked=b", "checked=(!b)")),
            (
                "foreign-writer",
                true,
                PAIR.replace("    saved = `${a},${b}`\n", "    saved = `${a},${b}`\n    b = false\n"),
                second(""),
            ),
            (
                "reader-form",
                true,
                PAIR.replace("    b = v\n", "    if v\n      b = v\n"),
                second(""),
            ),
            (
                "reader-form",
                true,
                PAIR.replace("    b = v\n", "    b = v\n    saved = \"b\"\n"),
                second(""),
            ),
            (
                "reader-form",
                true,
                PAIR.replace("  action setB(v: bool)\n    b = v\n", ""),
                second("").replace(" change=setB", ""),
            ),
            (
                "foreign-writer",
                true,
                PAIR.to_string(),
                second("").replace(" change=setB", ""),
            ),
            (
                "gesture-derive",
                true,
                format!("  derive shown = a\n{}", PAIR.replace("${a},", "${shown},")),
                second(""),
            ),
            (
                "unrecorded-choice",
                true,
                PAIR.to_string(),
                second("").replace(SAVE, ""),
            ),
        ] {
            assert_eq!(class(routed, &state, &view), clause, "{state}{view}");
        }
        let field = format!("  action edit(v: string)\n    name = v\n{TEXT}");
        let view =
            format!("      input value=name input=edit press=save aria-label=\"Name\"\n{SAVE}");
        assert_eq!(class(true, &field, &view), "gesture-target");
        // A text field read only by `change` is refused, routed or not; one read at input
        // as well is plain.
        let offered = view.replace(" input=edit press=save", " change=edit");
        assert_eq!(class(true, &field, &offered), "change-only-text");
        assert_eq!(class(false, &field, &offered), "change-only-text");
        let both = view.replace(" input=edit press=save", " input=edit change=edit");
        assert_eq!(class(true, &field, &both), "editors");
        let refuses = format!("  state zero = 0\n  action edit(v: string)\n    name = v\n    saved = `${{1 / zero}}`\n{TEXT}");
        let view = format!("      input value=name input=edit aria-label=\"Name\"\n{SAVE}");
        assert_eq!(class(true, &refuses, &view), "reader-form");
    }

    /// A slot a recorded press assigns changes during a replay as a control's slot does.
    #[test]
    fn a_press_that_assigns_state_a_control_depends_on_is_refused() {
        let state = PAIR
            .replace(
                "    saved = `${a},${b}`\n",
                "    saved = `${a},${b}`\n    busy = true\n",
            )
            .replace("  state saved", "  state busy = false\n  state saved");
        let view = boxes(
            "      input type=\"checkbox\" checked=b change=setB disabled=busy aria-label=\"B\"\n",
        );
        assert_eq!(class(true, &state, &view), "dependent-attribute");
        let state = format!("  action go\n    nav = push(nav, \"/\")\n{PAIR}");
        let view = boxes("      button \"Go\" press=go\n");
        assert_eq!(class(true, &state, &view), "dependent-presence");
    }

    /// The plain build line of a page with these two checkboxes.
    fn terminal(second: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let manifest = r#"{"name":"Note","app":{"id":"dev.exact.fixture.note","name":"Note"}}"#;
        std::fs::write(dir.path().join("app.json"), manifest).unwrap();
        let source = format!("routes nav\n  home \"/\"\ncomponent App\n  state a = false\n  state b = false\n  state saved = false\n  action edit(v: bool)\n    a = v\n  action other(v: bool)\n    b = v\n  action save\n    saved = a\n  view\n    column\n      input type=\"checkbox\" checked=a change=edit aria-label=\"A\"\n      input type=\"checkbox\" checked={second} aria-label=\"B\"\n      button \"Save\" press=save\n");
        std::fs::write(dir.path().join("app.contract"), source).unwrap();
        let built = crate::build(&crate::Build {
            app: dir.path().into(),
            out: dir.path().join("site"),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        built.text
    }

    #[test]
    fn the_terminal_names_the_failed_clause_only_outside_admission() {
        let shared = terminal("a change=edit");
        let (built, note) = shared.split_once('\n').expect(&shared);
        assert!(built.starts_with("Built "), "{shared}");
        assert!(
            note.starts_with("note: early-control-interference in "),
            "{shared}"
        );
        assert!(note.contains("index.html"), "{shared}");
        assert!(note.contains("(shared-slot: two controls bind one state slot): published without ordered early input; bind each control's value or checked to its own root state"), "{shared}");
        let own = terminal("b change=other");
        assert!(own.starts_with("Built ") && !own.contains('\n'), "{own}");
    }

    #[test]
    fn indirect_model_note_locates_the_first_written_value_in_its_own_file() {
        let fixture = tempfile::tempdir().unwrap();
        let dir = fixture.path();
        std::fs::write(
            dir.join("app.json"),
            r#"{"name":"Note","app":{"id":"dev.exact.fixture.note","name":"Note"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("app.contract"),
            "use Fields from \"./fields.contract\"\ncomponent App\n  view\n    Fields()\n",
        )
        .unwrap();
        let component = r#"component Fields
  state draft = ""
  action edit(v: string)
    draft = v
  view
    column
      input aria-label="First" value=draft input=edit
      input aria-label="Älpha" value=(draft == "" ? "empty" : draft) input=edit
      input aria-label="Last" value=(draft == "" ? "empty" : draft) input=edit
"#;
        std::fs::write(dir.join("fields.contract"), component).unwrap();
        let file = format!(
            "{}/fields.contract",
            dir.file_name().unwrap().to_str().unwrap()
        );
        let expected = component
            .lines()
            .nth(7)
            .unwrap()
            .split_once("value=")
            .unwrap()
            .0
            .chars()
            .count()
            + 1;
        for development in [false, true] {
            let built = crate::build(&crate::Build {
                app: dir.into(),
                out: dir.join(format!("site-{development}")),
                development,
                fragment: None,
            });
            assert_eq!(built.exit_code, 0, "{:?}", built.findings);
            assert!(
                built.text.contains(&format!(
                    "index.html at {file}:8:{expected} (indirect-binding:"
                )),
                "{}",
                built.text
            );
            let source = &built.result["control_needs"]["index.html"]["early_input_source"];
            assert_eq!(source["file"], file);
            assert_eq!(source["column"], expected);
            assert_eq!(
                &component[source["start"].as_u64().unwrap() as usize
                    ..source["end"].as_u64().unwrap() as usize],
                "value"
            );
        }
    }

    /// A publisher built without the admitted writer cannot publish unnoticed (LLP
    /// 1172.011.000 §9): every rule's decision, an admitted class's included, is outside
    /// admission with the one clause that names the build, so every document with a decision
    /// gets a note whose fix is the build's; and the result is headed by the same words. Seeds,
    /// each refused: the ordinary publisher's decision of an admitted class has no clause and
    /// no note, and its result carries no mark.
    #[test]
    fn seeded_publisher_without_the_admitted_writer_says_so_of_every_document() {
        let rules: Vec<Rule<'static>> =
            serde_json::from_str(include_str!("admission.json")).unwrap();
        assert!(rules.iter().any(|rule| !rule.awaited));
        let mut seeded = 0;
        for rule in &rules {
            let decision = decide(rule, Some(WRITER_ABSENT));
            assert_eq!(decision.clause, Some(WRITER_ABSENT), "{}", rule.class);
            let note = notes([("index.html", &decision, None)].into_iter());
            let expected = format!("\nnote: early-control-interference in index.html ({}: {WRITER_ABSENT}): published without ordered early input; {REBUILD}", rule.class);
            assert_eq!(note, expected);
            let ordinary = decide(rule, None);
            assert_eq!(ordinary.clause, rule.clause, "{}", rule.class);
            assert_eq!(ordinary.awaited.is_some(), rule.awaited, "{}", rule.class);
            if !rule.awaited {
                assert_eq!(notes([("index.html", &ordinary, None)].into_iter()), "");
                seeded += 1;
            }
        }
        assert_eq!(seeded, 4, "the admitted classes");
        let headed = |absent| {
            let (mut text, mut result) =
                ("Built 1 file".to_owned(), serde_json::json!({"closure": 1}));
            mark(&mut text, &mut result, absent);
            (text, serde_json::to_string(&result).unwrap())
        };
        assert_eq!(
            headed(None),
            ("Built 1 file".into(), r#"{"closure":1}"#.into())
        );
        let (text, result) = headed(Some(WRITER_ABSENT));
        assert_eq!(text, format!("{WRITER_ABSENT}\nBuilt 1 file"));
        assert!(
            result.starts_with(
                r#"{"admitted_control_writer":"absent: this publisher was built without"#
            ),
            "{result}"
        );
        // This test binary is the ordinary publisher.
        assert_eq!(absent(), None);
    }

    /// A refused operation's result is null, and a publisher without the admitted writer
    /// leaves it null: the text's first line says what the build is. Seed, refused: the
    /// mark written into a null result, which makes a refusal read as a result.
    #[test]
    fn seeded_mark_leaves_a_refused_result_null() {
        let (mut text, mut result) = ("refused".to_owned(), serde_json::Value::Null);
        mark(&mut text, &mut result, Some(WRITER_ABSENT));
        assert_eq!(text, format!("{WRITER_ABSENT}\nrefused"));
        assert!(result.is_null(), "{result}");
    }

    #[test]
    fn seeded_route_scoped_and_mutation_then_admission() {
        let with_then = concat!(
            "type Reply = {\n  ok: bool,\n}\n",
            "source sendVip(email: string) -> Reply:\n  url \"https://example.test/vip\"\n  method \"POST\"\n  body json\n",
            "routes nav\n  home \"/\" render=build\n  other \"/other\" render=build\n",
            "component App\n",
            "  state email = \"\"\n",
            "  state other = \"\"\n",
            "  state sent = false\n",
            "  mutation vip as shape Reply then afterVip\n",
            "  action editEmail(v: string)\n    email = v\n",
            "  action editOther(v: string)\n    other = v\n",
            "  action submitVip\n    send vip = sendVip(email)\n",
            "  action afterVip\n    sent = true\n    email = \"\"\n",
            "  view\n    column\n",
            "      if top(nav).name == \"home\"\n",
            "        input value=email input=editEmail aria-label=\"Email\"\n",
            "        button \"Join\" press=submitVip\n",
            "      if top(nav).name == \"other\"\n",
            "        input value=other input=editOther aria-label=\"A\"\n",
            "        input value=other input=editOther aria-label=\"B\"\n",
        );
        let raw = contract::compile(with_then).unwrap();
        let base = Plan::new(&raw);
        assert_eq!(for_plan(&base).decision.class, "shared-slot");

        let home_runner = base.boot("/").unwrap();
        let mut home_plan = Plan::for_projection(&base, home_runner.plan());
        home_plan.facts.route_arms = Some(crate::regions::selection(&base, &home_runner));
        assert_eq!(for_plan(&home_plan).decision.class, "editors");
        assert!(!outside(&home_plan));

        let other_runner = base.boot("/other").unwrap();
        let mut other_plan = Plan::for_projection(&base, other_runner.plan());
        other_plan.facts.route_arms = Some(crate::regions::selection(&base, &other_runner));
        assert_eq!(for_plan(&other_plan).decision.class, "shared-slot");
        assert!(outside(&other_plan));

        let sync_clear = with_then.replace(
            "button \"Join\" press=submitVip",
            "button \"Join\" press=submitVip\n        button \"Reset\" press=afterVip",
        );
        let raw_sync = contract::compile(&sync_clear).unwrap();
        let base_sync = Plan::new(&raw_sync);
        let home_sync_runner = base_sync.boot("/").unwrap();
        let mut home_sync_plan = Plan::for_projection(&base_sync, home_sync_runner.plan());
        home_sync_plan.facts.route_arms =
            Some(crate::regions::selection(&base_sync, &home_sync_runner));
        assert_eq!(for_plan(&home_sync_plan).decision.class, "foreign-writer");
        assert!(outside(&home_sync_plan));
    }

    #[test]
    fn seeded_cold_absent_modal_control_exclusion() {
        let base_src = concat!(
            "routes nav\n  home \"/\" render=build\n  order \"/order\" render=build\n",
            "component App\n",
            "  state activeItemId = \"\"\n",
            "  state modifierNotes = \"\"\n",
            "  state customerName = \"\"\n",
            "  state showCheckout = true\n",
            "  state placed = \"\"\n",
            "  derive activeItem = activeItemId == \"\" ? none : some(activeItemId)\n",
            "  action openItem(id: string)\n    activeItemId = id\n    modifierNotes = \"\"\n",
            "  action editNotes(v: string)\n    modifierNotes = v\n",
            "  action editName(v: string)\n    customerName = v\n",
            "  action toggleCheckout\n    showCheckout = !showCheckout\n",
            "  action submitOrder\n    placed = customerName\n",
            "  view\n    column\n",
            "      if top(nav).name == \"home\"\n",
            "        text \"Home\"\n",
            "      if top(nav).name == \"order\"\n",
            "        button \"Customize\" press=openItem(\"d0\")\n",
            "        input value=customerName input=editName aria-label=\"Customer name\"\n",
            "        button \"Place Order\" press=submitOrder\n",
            "        match activeItem\n",
            "          case some(item)\n",
            "            input value=modifierNotes input=editNotes aria-label=\"Notes\"\n",
            "          case none\n",
            "            column\n",
        );
        {
            let raw = contract::compile(base_src).unwrap();
            let base = Plan::new(&raw);
            let runner = base.boot("/order").unwrap();
            let mut order_plan = Plan::for_projection(&base, runner.plan());
            order_plan.facts.route_arms = Some(crate::regions::selection(&base, &runner));
            assert_eq!(for_plan(&order_plan).decision.class, "editors");
            assert!(!outside(&order_plan));
        }
        {
            let seed1 = base_src.replace(
                "        match activeItem\n          case some(item)\n            input value=modifierNotes input=editNotes aria-label=\"Notes\"\n          case none\n            column\n",
                "        input value=modifierNotes input=editNotes aria-label=\"Notes\"\n",
            );
            let raw = contract::compile(&seed1).unwrap();
            let base = Plan::new(&raw);
            let runner = base.boot("/order").unwrap();
            let mut order_plan = Plan::for_projection(&base, runner.plan());
            order_plan.facts.route_arms = Some(crate::regions::selection(&base, &runner));
            assert_eq!(for_plan(&order_plan).decision.class, "foreign-writer");
            assert!(outside(&order_plan));
        }
        {
            let seed2 = base_src.replace(
                "        input value=customerName input=editName aria-label=\"Customer name\"\n",
                "        button \"Toggle\" press=toggleCheckout\n        if showCheckout\n          input value=customerName input=editName aria-label=\"Customer name\"\n",
            );
            let raw = contract::compile(&seed2).unwrap();
            let base = Plan::new(&raw);
            let runner = base.boot("/order").unwrap();
            let mut order_plan = Plan::for_projection(&base, runner.plan());
            order_plan.facts.route_arms = Some(crate::regions::selection(&base, &runner));
            assert_eq!(for_plan(&order_plan).decision.class, "dependent-presence");
            assert!(outside(&order_plan));
        }
    }
}
