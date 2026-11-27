//! The graph selects one of two typed value locations per root slot. New
//! payloads travel with the turn until its graph and scene have committed.
use crate::{binding_name, support, translate};
use exact_core::demand::bindings::{Binding, Bindings, Candidate, Source};
use exact_core::keyed::instances::{Context, Instances, LocalWrites};
use exact_core::scene_names::RegionPosition;

use exact_core::{
    demand::{CellId, Expr, RootKind},
    layout_seam::Constraints,
    vm::{text_opcode_table, PlanLoader, VmBudget},
    CoreFault, CoreSession, CoreVerdict, SlotId, Turn,
};
use exact_core_eval::{check_value, run, Scope, Step, Trap};
use exact_core_regions::mounted::{EventError, Sites};
use exact_plan::{ActionsId, DerivesId, EventKind, Opcode, Plan, SlotsId, Value};
use std::collections::{BTreeMap, BTreeSet};
use support::Field;

pub fn direct(body: &[u8], load: Opcode) -> Option<u32> {
    let [op, a, b, c, d, ret] = *body else {
        return None;
    };
    (op == load as u8 && ret == Opcode::Return as u8).then(|| u32::from_le_bytes([a, b, c, d]))
}

pub fn needs_session(p: &Plan, usage: &crate::Counts) -> bool {
    !p.regions.is_empty()
        || !p.slots.is_empty()
        || !p.actions.is_empty()
        || !p.derives.is_empty()
        || usage.keys().any(|key| match key.split_once('.') {
            Some(("prop", name)) => name != "text",
            Some(("opcode", name)) => {
                !matches!(name, "Str" | "Number" | "Return") && exact_core_eval::supports(name)
            }
            _ => false,
        })
}

const MAX_CLOCK: f64 = 9_007_199_254_740_991.;
#[derive(Clone, Copy)]
struct Derived {
    slot: SlotsId,
    alias: Option<CellId>,
}
enum Destination {
    Property(SlotId, Field),
    Derive(SlotsId, exact_plan::TypesId),
}
struct MountedRegion {
    render: exact_core_regions::template::Render,
    live: Instances<Value>,
    position: RegionPosition,
    program: exact_core_regions::template::Forest,
    reads: BTreeSet<usize>,
}
#[derive(Default)]
struct State {
    #[cfg(test)]
    evaluations: usize,
    region: Option<MountedRegion>,
    routes: Option<exact_core_eval::routes::Routes>,
    now_ms: f64,
    settled_ms: f64,
    graph: Bindings<Value, Vec<Step>, Destination>,
    derives: Vec<Option<Derived>>,
    executable: BTreeMap<u32, std::rc::Rc<[Step]>>,
    actions: Vec<Vec<Step>>,
}

pub struct Session<'p> {
    core: CoreSession,
    plan: &'p Plan,
    state: Option<State>,
    mounted: Sites,
    journal: Vec<String>,
    now_ms: f64,
}

pub type ActionError = exact_core::vm::action::ActionFault<ActionsId, EventError, Trap>;

impl Session<'_> {
    pub fn core(&self) -> &CoreSession {
        &self.core
    }
    /// Constrain every root to a new viewport in one layout turn.
    pub fn resize_roots(
        &mut self,
        roots: &[SlotId],
        space: Constraints,
    ) -> Result<(), CoreVerdict> {
        self.core.resize_roots(roots, space)
    }
    /// Freeze the reader for a host revision just taken.
    pub fn taken(
        &mut self,
        host: &mut exact_core::HostPublication,
        revision: Option<u64>,
    ) -> Result<(), CoreFault> {
        host.taken(&mut self.core, revision)
    }
    /// Settle the host's receipt for the revision in flight: present it, or recover.
    pub fn settle_receipt(
        &mut self,
        host: &mut exact_core::HostPublication,
        revision: u64,
        present: bool,
    ) -> Result<(), CoreFault> {
        host.settle(&mut self.core, revision, present)
    }
    /// Read the admitted router through Contract's settled router slot.
    pub fn route(&self) -> Option<(&exact_core_eval::routes::Routes, &Value)> {
        Some((
            self.state.as_ref()?.routes.as_ref()?,
            self.slot(self.plan.router?)?,
        ))
    }
    pub fn reader(&self) -> exact_core::scene_delta::ReaderProjection {
        self.core.reader()
    }
    pub fn take_revision(&mut self) -> Option<exact_core::scene_delta::PublishedRevision> {
        self.core.take_revision()
    }
    pub fn acknowledge(&mut self, epoch: u64) -> Result<(), CoreFault> {
        self.core.acknowledge(epoch)
    }
    pub fn slot(&self, id: SlotsId) -> Option<&Value> {
        if self.plan.slots.get(id.0 as usize)?.owner.is_some() {
            return None;
        }
        Some(&self.state.as_ref()?.graph.slots.get(id.0 as usize)?.value)
    }
    pub fn derive(&self, id: DerivesId) -> Option<&Value> {
        let state = self.state.as_ref()?;
        Some(&state.graph.slots[state.derives.get(id.0 as usize)?.as_ref()?.slot.0 as usize].value)
    }
    pub fn role(&self, id: SlotId) -> Option<(bool, Option<&str>)> {
        self.mounted
            .names
            .role(id)
            .or_else(|| self.core.repeated_row(id)?.text_role())
    }
    pub fn journal(&self) -> &[String] {
        &self.journal
    }
    fn position(&self) -> Option<RegionPosition> {
        Some(self.state.as_ref()?.region.as_ref()?.position)
    }
    pub fn observed_views(
        &self,
    ) -> impl Iterator<Item = (&str, Option<exact_core::scene_delta::Text>)> {
        self.mounted.names.views(&self.core, self.position())
    }
    pub fn target(&self, name: &str) -> Option<SlotId> {
        self.mounted.names.target(&self.core, self.position(), name)
    }
    pub fn handler(&self, target: SlotId, kind: EventKind) -> Option<ActionsId> {
        let site = self
            .occurrence(target)
            .map(|(id, _)| exact_plan::NodesId(*id));
        self.mounted
            .handler(self.plan, target, site, kind)
            .ok()
            .map(|h| h.action)
    }
    fn occurrence(&self, id: SlotId) -> Option<&(u32, Context<Value>)> {
        let r = self.state.as_ref()?.region.as_ref()?;
        let key = self.core.repeated_row(id)?.fields().first()?;
        let exact_core::keyed::Scalar::Utf8(key) = key else {
            return None;
        };
        r.live.site(key)
    }
    pub fn dispatch(
        &mut self,
        target: SlotId,
        kind: EventKind,
        payload: Option<Value>,
    ) -> Result<(), ActionError> {
        self.dispatch_at(target, kind, payload, None)
            .map(drop)
            .map_err(|e| match e {
                ActionError::Event(EventError::Argument(trap)) => ActionError::Trap(trap),
                other => other,
            })
    }
    /// Sample live time for this delivery and return the root slots its commit changed.
    pub fn dispatch_at(
        &mut self,
        target: SlotId,
        kind: EventKind,
        payload: Option<Value>,
        now: Option<f64>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let missing = ActionError::Event(EventError::UnknownTarget(target));
        self.sampled(now, missing, |s| {
            let (action, args, context) = s.invocation(target, kind, payload)?;
            s.invoke(action, &args, context, |_, _| Ok(()))
        })
    }
    /// Run one turn at the sampled live time; a refused turn keeps the earlier time.
    fn sampled<T>(
        &mut self,
        now: Option<f64>,
        missing: ActionError,
        turn: impl FnOnce(&mut Self) -> Result<T, ActionError>,
    ) -> Result<T, ActionError> {
        let old = self.now_ms;
        let sampled = now.filter(|t| (old..=MAX_CLOCK).contains(t)).unwrap_or(old);
        self.state.as_mut().ok_or(missing)?.now_ms = sampled;
        let result = turn(self);
        if result.is_ok() {
            self.now_ms = sampled;
        } else {
            self.state.as_mut().unwrap().now_ms = old;
        }
        result
    }
    fn invocation(
        &self,
        target: SlotId,
        kind: EventKind,
        payload: Option<Value>,
    ) -> Result<(ActionsId, Vec<Value>, Context<Value>), ActionError> {
        let state = self
            .state
            .as_ref()
            .ok_or(ActionError::Event(EventError::UnknownTarget(target)))?;
        let changes = BTreeMap::new();
        let mut snapshot = Image::new(state, &changes);
        let site = self.occurrence(target).map(|(id, f)| {
            snapshot.context = f.clone();
            exact_plan::NodesId(*id)
        });
        let (action, args) = self
            .mounted
            .invocation(self.plan, target, site, kind, payload, &mut snapshot)
            .map_err(ActionError::Event)?;
        Ok((action, args, snapshot.context))
    }

    /// The session clock, in milliseconds.
    pub fn now(&self) -> f64 {
        self.now_ms
    }
    /// Advance a hostless session with no admitted timers or continuations.
    pub fn advance(&mut self, delta: f64) -> Result<(), ActionError> {
        if !delta.is_finite() {
            return Err(ActionError::NonFiniteClock);
        }
        let now = self.now_ms + delta.max(0.);
        if now > MAX_CLOCK {
            return Err(ActionError::ClockOutOfRange);
        }
        self.now_ms = now;
        if let Some(state) = &mut self.state {
            state.now_ms = now;
        }
        Ok(())
    }

    pub fn action(&mut self, id: ActionsId, params: &[Value]) -> Result<(), ActionError> {
        self.invoke(id, params, Context::default(), |_, _| Ok(()))
            .map(drop)
    }
    fn invoke(
        &mut self,
        id: ActionsId,
        params: &[Value],
        context: Context<Value>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let row = self
            .plan
            .actions
            .get(id.0 as usize)
            .ok_or(ActionError::UnknownAction(id))?;
        if params.len() != row.params.len as usize {
            return Err(ActionError::Arity {
                action: self.plan.str(row.name).into(),
                expected: row.params.len as usize,
                actual: params.len(),
            });
        }
        for (id, value) in row.params.iter().zip(params) {
            let param = self.plan.param(id);
            let name = self.plan.str(param.name);
            check_value(self.plan, param.ty, value, name.starts_with('@'))
                .map_err(|e| ActionError::argument(e, self.plan.str(row.name), name))?;
        }
        let writes = |plan: &Plan, state: &State| {
            let snapshot = BTreeMap::new();
            let mut scope = Image::new(state, &snapshot);
            scope.context = context.clone();
            scope.params = params;
            scope.allowed = Some((plan, row.writes));
            run(&state.actions[id.0 as usize], plan, &mut scope).map_err(ActionError::Trap)?;
            Ok((scope.writes, scope.journal))
        };
        self.settle(&context, writes, before_settlement)
    }
    /// Apply a host's next router value to the already mounted document, at the live time
    /// sampled when the turn began.
    pub fn set_route(&mut self, value: Value, now: Option<f64>) -> Result<(), ActionError> {
        let slot = self.plan.router.ok_or(ActionError::MissingRouter)?;
        self.sampled(now, ActionError::MissingRouter, |s| {
            s.settle(
                &Context::default(),
                |_, _| Ok((vec![(slot, value)], Vec::new())),
                |_, _| Ok(()),
            )
            .map(drop)
        })
    }
    fn settle(
        &mut self,
        context: &Context<Value>,
        writes: impl FnOnce(&Plan, &State) -> Result<(Vec<(SlotsId, Value)>, Vec<String>), ActionError>,
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        let mut refusal = None;
        let mut refuse = |error, fault| {
            refusal = Some(error);
            fault
        };
        let result = self.core.turn(|turn| {
            let (writes, mut journal) =
                writes(self.plan, state).map_err(|e| refuse(e, CoreFault::InvalidPlan))?;
            let mut final_writes = BTreeMap::new();
            let mut locals = LocalWrites::new();
            for (id, value) in writes {
                if Some(id) == self.plan.router
                    && state
                        .routes
                        .as_ref()
                        .and_then(|r| r.router(&value))
                        .is_none()
                {
                    return Err(CoreFault::InvalidPlan);
                }
                let row = self.plan.slot(id);
                let name = self.plan.str(row.name);
                check_value(self.plan, row.ty, &value, false)
                    .map_err(|e| refuse(ActionError::write(e, name), CoreFault::TypeMismatch))?;
                final_writes.insert(id, value);
            }
            let clock = state.graph.clock_source();
            let clock_changed = state.now_ms != state.settled_ms;
            let mut affected = state.graph.clock_readers(clock_changed);
            let mut candidate = Candidate::default();
            for (id, value) in final_writes {
                if self.plan.slot(id).owner.is_none() {
                    candidate.stage(
                        &state.graph,
                        turn,
                        id.0 as usize,
                        value,
                        &mut affected,
                        exact_core_eval::equivalent,
                    )?;
                } else {
                    context.stage(&mut locals, id.0, value, exact_core_eval::equivalent)?;
                }
            }
            let mut names = self.mounted.names.clone();
            let mut runs = 0;

            while let Some(index) = affected.pop_first() {
                runs += 1;
                let binding = &state.graph.bindings[index];
                let mut scope = Image::new(state, &candidate.changes);
                let invalid = Trap::TypeMismatch {
                    pc: binding.body.last().map_or(0, |s| s.pc),
                    op: Opcode::Return,
                };
                let outcome = run(&binding.body, self.plan, &mut scope);
                let value = match outcome {
                    Err(e)
                        if e.refused()
                            && matches!(binding.target, Destination::Property(_, f) if f.unsets_on_refusal()) =>
                    {
                        None
                    }
                    other => {
                        Some(other.map_err(|trap| {
                            refuse(ActionError::Trap(trap), CoreFault::InvalidPlan)
                        })?)
                    }
                };
                journal.append(&mut scope.journal);
                candidate.subscribe(&state.graph, index, scope.reads);
                match binding.target {
                    Destination::Property(node, field) => {
                        crate::field::publish(field, turn, &mut names, node, value.as_ref())?
                    }
                    Destination::Derive(slot, ty) => {
                        let v = value.ok_or(CoreFault::TypeMismatch)?;
                        if !v.conforms(self.plan, ty) {
                            return Err(refuse(
                                ActionError::Trap(invalid),
                                CoreFault::TypeMismatch,
                            ));
                        }
                        candidate.stage(
                            &state.graph,
                            turn,
                            slot.0 as usize,
                            v,
                            &mut affected,
                            exact_core_eval::equivalent,
                        )?;
                    }
                }
            }
            let mut region_reads = None;
            if let Some(region) = &state.region {
                if !locals.is_empty()
                    || candidate.changes.keys().any(|id| region.reads.contains(id))
                    || clock_changed && region.reads.contains(&clock)
                {
                    let mut image = Image::new(state, &candidate.changes);
                    let (rows, mut live) = (region.render)(
                        &region.program,
                        self.plan,
                        &mut image,
                        &region.live,
                        &locals,
                    )
                    .map_err(|e| refuse(ActionError::Trap(e), CoreFault::InvalidPlan))?;
                    journal.append(&mut image.journal);
                    #[cfg(test)]
                    {
                        runs += work_tests::subtree_size(&rows);
                    }
                    exact_core::keyed::tree::reconcile(
                        turn,
                        region.position.parent,
                        rows,
                        &region.live,
                        &mut live,
                        Value::text,
                        crate::field::repeated,
                    )?;
                    region_reads = Some((image.reads, live));
                }
            }
            before_settlement(turn, state)?;
            let lines = once(journal);
            self.journal
                .try_reserve(lines.len())
                .map_err(|_| CoreFault::AllocationRefused)?;
            let written = candidate
                .written(self.plan.slots.len())
                .map(SlotsId)
                .collect();
            Ok((
                Prepared {
                    candidate,
                    region_reads,
                    names,
                    runs,
                    lines,
                },
                written,
            ))
        });
        let (prepared, written) = result.map_err(|v| refusal.unwrap_or(ActionError::Core(v)))?;
        install(state, &mut self.mounted, &mut self.journal, prepared);
        Ok(written)
    }
}

struct Prepared {
    candidate: Candidate<Value>,
    region_reads: Option<(BTreeSet<usize>, Instances<Value>)>,
    names: exact_core::scene_names::Names,
    #[cfg_attr(not(test), allow(dead_code))]
    runs: usize,
    lines: Vec<String>,
}
fn install(state: &mut State, sites: &mut Sites, journal: &mut Vec<String>, prepared: Prepared) {
    state.settled_ms = state.now_ms;
    #[cfg(test)]
    {
        state.evaluations += prepared.runs;
    }
    sites.names = prepared.names;
    journal.extend(prepared.lines);
    prepared.candidate.install(&mut state.graph);
    if let (Some(r), Some((reads, live))) = (&mut state.region, prepared.region_reads) {
        r.reads = reads;
        r.live = live;
    }
}

struct Image<'a> {
    journal: Vec<String>,
    context: Context<Value>,
    state: &'a State,
    changes: &'a BTreeMap<usize, Value>,
    reads: BTreeSet<usize>,
    params: &'a [Value],
    allowed: Option<(&'a Plan, exact_plan::WritesRange)>,
    writes: Vec<(SlotsId, Value)>,
}
impl<'a> Image<'a> {
    fn new(state: &'a State, changes: &'a BTreeMap<usize, Value>) -> Self {
        Self {
            state,
            context: Default::default(),
            journal: Vec::new(),
            changes,
            reads: BTreeSet::new(),
            params: &[],
            allowed: None,
            writes: Vec::new(),
        }
    }
}
impl Scope for Image<'_> {
    fn refuse(&mut self, intent: &str, message: &str) {
        self.journal
            .push(format!("router {intent} refused: {message}"));
    }
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }
    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        if !self
            .allowed
            .is_some_and(|(p, range)| range.iter().any(|id| p.write(id).slot == slot))
        {
            return Err(Trap::WriteNotDeclared { pc, slot: slot.0 });
        }
        if self.state.graph.slots[slot.0 as usize].cell.is_none()
            && self.context.owner_slot(slot.0).is_none()
        {
            return Err(Trap::BadScope { pc, depth: 0 });
        }
        self.writes.push((slot, value));
        Ok(())
    }
    fn clock(&mut self) -> Option<f64> {
        self.reads.insert(self.state.graph.clock_source());
        Some(self.state.now_ms)
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.state.routes.as_ref()
    }
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        let graph = &self.state.graph;
        let index = id.0 as usize;
        if graph.slots.get(index).is_some_and(|s| s.cell.is_none()) {
            return self
                .context
                .owner_slot(id.0)
                .map(|(_, v)| v.clone())
                .ok_or(Trap::BadScope { pc, depth: 0 });
        }
        graph
            .read(index, self.changes, &mut self.reads)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .item(depth)
            .map(|(v, _)| v.clone())
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.context
            .item(depth)
            .map(|(_, i)| Value::Number(i as f64))
            .ok_or(Trap::BadScope { pc, depth })
    }
    fn executable(&self, id: u32) -> Option<std::rc::Rc<[Step]>> {
        self.state.executable.get(&id).cloned()
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        self.context.cut(region)
    }
    fn derive(&mut self, i: u32, pc: usize) -> Result<Value, Trap> {
        let derived = self
            .state
            .derives
            .get(i as usize)
            .and_then(Option::as_ref)
            .ok_or(Trap::Malformed { pc })?;
        self.slot(derived.slot, pc)
    }
}

/// Boot only with the evaluator and launch roots supplied by this product.
pub fn boot_selected<'p>(
    p: &'p Plan,
    id: impl Into<exact_core::layout_seam::SessionInputs>,
    space: Constraints,
    location: &str,
    now_ms: f64,
    links: crate::Links,
) -> Result<Session<'p>, String> {
    if !(0. ..=MAX_CLOCK).contains(&now_ms) {
        return Err("launch clock must fit the exact nonnegative millisecond range".into());
    }
    let mut session = Session {
        plan: p,
        now_ms,
        journal: Vec::new(),
        core: id.into().session(),
        state: None,
        mounted: Sites::default(),
    };
    let core = &mut session.core;
    let admission = links.admit(p)?;
    admission.require_supported()?;
    let (order, marker) = translate::schedule(p);
    let stateful = needs_session(p, &admission.used);
    let layout = translate::scene(
        p,
        space,
        support::lookup,
        &mut Default::default(),
        stateful,
        &order,
    )?;
    if !stateful {
        session.mounted.names = core
            .boot_named(&layout, |i| {
                p.node(order[i])
                    .bindings
                    .iter()
                    .any(|b| p.binding(b).kind == exact_plan::BindingKind::Prop)
            })
            .map_err(|e| format!("core boot refused: {e:?}"))?;
        return Ok(session);
    }
    let (routes, router) = if p.router.is_some() {
        let (routes, initial) = links.routes.ok_or("link the declared router")?(p, location)?;
        (Some(routes), Some(initial))
    } else {
        (None, None)
    };
    let mut journal: Vec<String> = routes
        .iter()
        .filter_map(|r| r.launch_refusal().map(String::from))
        .collect();
    let lower = links.body;
    let mut state = State {
        settled_ms: now_ms,
        now_ms,
        routes,
        derives: vec![None; p.derives.len()],
        graph: Bindings::new(p.slots.len() + p.derives.len()),
        ..State::default()
    };
    let changes = BTreeMap::new();
    for (i, row) in p.derives.iter().enumerate().filter(|(_, r)| r.unsettled) {
        state
            .executable
            .insert(i as u32, lower(p.code(row.body))?.into());
    }
    for (i, row) in p.slots.iter().enumerate() {
        if row.owner.is_some() {
            state.graph.slots.push(Source {
                cell: None,
                value: Value::Unit,
            });
            continue;
        }
        let mut scope = Image::new(&state, &changes);
        let value = if Some(SlotsId(i as u32)) == p.router {
            router.clone().ok_or("missing route table")?
        } else {
            run(&lower(p.code(row.init))?, p, &mut scope).map_err(|e| format!("slot {i}: {e:?}"))?
        };
        journal.append(&mut scope.journal);
        if !value.conforms(p, row.ty) {
            return Err(format!("slot {i} initializer violates its declared type"));
        }
        state
            .graph
            .source(core, value)
            .map_err(|e| format!("{e:?}"))?;
    }
    for index in crate::code::derive_order(p)? {
        let row = &p.derives[index];
        if row.unsettled {
            continue;
        }
        let derived = if let Some(slot) = direct(p.code(row.body), Opcode::LoadSlot).map(SlotsId) {
            lower(p.code(row.body))?;
            let cell = core
                .derive(Expr::Read(
                    state.graph.slots[slot.0 as usize]
                        .cell
                        .ok_or("root derive reads an owned slot")?,
                ))
                .map_err(|e| format!("{e:?}"))?;
            Derived {
                slot,
                alias: Some(cell),
            }
        } else {
            let name = p.str(row.name);
            let body = lower(p.code(row.body))?;
            let mut image = Image::new(&state, &changes);
            let value = run(&body, p, &mut image).map_err(|e| format!("derive {name}: {e:?}"))?;
            if !value.conforms(p, row.ty) {
                return Err(format!("derive {name} violates its declared type"));
            }
            journal.append(&mut image.journal);
            let reads = image.reads;
            let slot = SlotsId(
                state
                    .graph
                    .source(core, value)
                    .map_err(|e| format!("{e:?}"))?,
            );
            state.graph.subscribe(Binding {
                target: Destination::Derive(slot, row.ty),
                body,
                reads,
            });
            Derived { slot, alias: None }
        };
        state.derives[index] = Some(derived);
    }
    for row in &p.actions {
        state.actions.push(lower(p.code(row.body))?);
    }
    let mut region = if let Some((parent, cut)) = marker {
        let link = links.regions.ok_or("link the declared region")?;
        let program = (link.lower)(p, lower)?;
        let mut image = Image::new(&state, &changes);
        let (rows, live) = (link.render)(
            &program,
            p,
            &mut image,
            &Instances::default(),
            &LocalWrites::new(),
        )
        .map_err(|e| format!("region: {e:?}"))?;
        journal.append(&mut image.journal);
        Some((parent, cut, rows, program, image.reads, live))
    } else {
        None
    };
    let mut owner = None;
    let table = text_opcode_table();
    let layout = PlanLoader::load(&layout, &table).map_err(|e| format!("{e:?}"))?;
    let mut mounted = Sites::new(p, lower)?;
    let mut fields = Vec::with_capacity(order.len());
    for &id in &order {
        let mut bindings = Vec::new();
        for index in p.node(id).bindings.iter() {
            let b = p.binding(index);
            let Some(field) = support::lookup(&binding_name(&b)).and_then(|r| r.field(b.written))
            else {
                continue;
            };
            let body = lower(p.code(b.expr))?;
            let mut image = Image::new(&state, &changes);
            let value = match run(&body, p, &mut image) {
                Err(e) if e.refused() && field.unsets_on_refusal() => None,
                v => Some(v.map_err(|e| format!("binding {}: {e:?}", index.0))?),
            };
            journal.append(&mut image.journal);
            bindings.push((field, value, body, image.reads));
        }
        fields.push(bindings);
    }
    core.turn(|turn| {
        for cell in state.derives.iter().flatten().filter_map(|d| d.alias) {
            turn.retain(cell, RootKind::Settlement)?;
        }
        turn.execute_mounted(&layout, &table, VmBudget::default(), |turn, index, site| {
            let id = order[index];
            let bindings = &mut fields[index];
            let control = crate::sites::literal_prop(p, &p.node(id), "type");
            mounted.mount(p, site, id, control)?;
            for (field, value, body, reads) in bindings.drain(..) {
                crate::field::publish(field, turn, &mut mounted.names, site, value.as_ref())?;
                if !reads.is_empty() {
                    state.graph.subscribe(Binding {
                        target: Destination::Property(site, field),
                        body,
                        reads,
                    });
                }
            }
            if let Some((parent, cut, ..)) = &region {
                if order[index] == *parent {
                    owner = Some(site);
                }
                if index + 1 == *cut {
                    exact_core::keyed::tree::attach(turn, owner.ok_or(CoreFault::InvalidPlan)?)?;
                }
            }
            Ok(())
        })?;
        if let Some((_, cut, rows, program, reads, mut live)) = region.take() {
            let parent = owner.ok_or(CoreFault::InvalidPlan)?;
            exact_core::keyed::tree::reconcile(
                turn,
                parent,
                rows,
                &Default::default(),
                &mut live,
                Value::text,
                crate::field::repeated,
            )?;
            state.region = Some(MountedRegion {
                render: links.regions.unwrap().render,
                live,
                program,
                position: RegionPosition { parent, cut },
                reads,
            });
        }
        Ok(())
    })
    .map_err(|e| format!("core boot refused: {e:?}"))?;
    session.state = Some(state);
    session.mounted = mounted;
    session.journal = once(journal);
    Ok(session)
}

/// Each distinct refusal is journaled once per commit.
fn once(mut lines: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    lines.retain(|line| seen.insert(line.clone()));
    lines
}

#[cfg(test)]
#[path = "state_work_tests.rs"]
mod work_tests;
