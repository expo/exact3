//! The graph selects one of two typed value locations per root slot. New
//! payloads travel with the turn until its graph and scene have committed.
use crate::{binding_name, code, support, translate};
use exact_core::{
    demand::{CellId, DemandValue, Expr, RootKind},
    layout_seam::Constraints,
    vm::{text_opcode_table, PlanLoader, VmBudget},
    CoreFault, CoreSession, CoreVerdict, SlotId, Turn,
};
use exact_core_eval::{check_value, run, Scope, Step, Trap, ValueError};
use exact_plan::{ActionsId, BindingsId, DerivesId, Opcode, Plan, SlotsId, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn alias(body: &[u8]) -> Option<SlotsId> {
    let [op, a, b, c, d, ret] = *body else {
        return None;
    };
    (op == Opcode::LoadSlot as u8 && ret == Opcode::Return as u8)
        .then(|| SlotsId(u32::from_le_bytes([a, b, c, d])))
}

pub fn needs_session(p: &Plan, usage: &crate::Counts) -> bool {
    !p.regions.is_empty()
        || usage.contains_key("prop.testId")
        || !p.handlers.is_empty()
        || !p.slots.is_empty()
        || !p.actions.is_empty()
        || !p.derives.is_empty()
        || usage
            .keys()
            .filter_map(|key| key.strip_prefix("opcode."))
            .any(|name| {
                !matches!(name, "Str" | "Number" | "Return") && exact_core_eval::supports(name)
            })
}

const MAX_CLOCK: f64 = 9_007_199_254_740_991.;
struct Slot {
    cell: CellId,
    values: [Value; 2],
}
enum Derived {
    Alias(CellId, SlotsId),
    Fixed(Value),
}
impl Derived {
    fn cell(&self) -> Option<CellId> {
        match self {
            Self::Alias(cell, _) => Some(*cell),
            Self::Fixed(_) => None,
        }
    }
}
struct Binding {
    body: Vec<Step>,
    node: SlotId,
    reads: BTreeSet<SlotsId>,
    shown: bool,
}
struct MountedRegion {
    link: crate::RegionLinks,
    program: exact_core_regions::Region,
    parent: SlotId,
    reads: BTreeSet<SlotsId>,
}
struct State {
    region: Option<MountedRegion>,
    routes: Option<exact_core_eval::routes::Routes>,
    now_ms: f64,
    settled_ms: f64,
    slots: Vec<Slot>,
    derives: Vec<Derived>,
    actions: Vec<Vec<Step>>,
    bindings: Vec<Binding>,
    readers: Vec<BTreeSet<usize>>,
    /// Text binding executions and region rows evaluated by committed turns.
    #[cfg(debug_assertions)]
    runs: usize,
}

pub struct Session<'p> {
    core: CoreSession,
    plan: &'p Plan,
    state: Option<State>,
    mounted: Vec<Mounted>,
    now_ms: f64,
    journal: Vec<String>,
}

struct Mounted {
    text: bool,
    test_id: Option<exact_plan::StrId>,
    scene: SlotId,
}

#[derive(Debug, PartialEq)]
pub enum ActionError {
    UnknownAction(ActionsId),
    Trap(Trap),
    Core(CoreVerdict),
    Arity {
        action: String,
        expected: usize,
        actual: usize,
    },
    ArgumentType {
        action: String,
        param: String,
    },
    NonFiniteValue {
        name: String,
    },
    SlotType {
        slot: String,
    },
    StringTooLong {
        name: String,
    },
    NonFiniteClock,
    ClockOutOfRange,
}

// Source and alias cells carry the same selector. Each slot owns both
// payload locations, so writes over a long-lived session cannot grow a pool.
fn bank(v: DemandValue) -> usize {
    match v {
        DemandValue::Bool(bit) => usize::from(bit),
        _ => unreachable!("Contract source selector"),
    }
}

impl Session<'_> {
    pub fn core(&self) -> &CoreSession {
        &self.core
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
        let slot = self.state.as_ref()?.slots.get(id.0 as usize)?;
        Some(&slot.values[bank(self.core.committed(slot.cell)?.value)])
    }
    pub fn derive(&self, id: DerivesId) -> Option<&Value> {
        let state = self.state.as_ref()?;
        match state.derives.get(id.0 as usize)? {
            Derived::Fixed(value) => Some(value),
            Derived::Alias(cell, slot) => {
                Some(&state.slots[slot.0 as usize].values[bank(self.core.committed(*cell)?.value)])
            }
        }
    }
    /// Whether a published node shows text, and its test identifier. A reader
    /// that applies the published deltas reads text and order from its own copy.
    pub fn role(&self, id: SlotId) -> Option<(bool, Option<&str>)> {
        if let Some(node) = self.mounted.iter().find(|node| node.scene == id) {
            let unset =
                (self.state.iter().flat_map(|s| &s.bindings)).any(|b| b.node == id && !b.shown);
            return Some((node.text && !unset, node.test_id.map(|s| self.plan.str(s))));
        }
        let region = self.state.as_ref()?.region.as_ref()?;
        if region.parent == id {
            return Some((false, None));
        }
        (region.link.role)(&self.core, region.parent, id)
    }
    pub fn observed_views(
        &self,
    ) -> impl Iterator<Item = (&str, Option<exact_core::scene_delta::Text>)> {
        let scene = self.reader();
        self.mounted
            .iter()
            .filter_map(move |node| {
                let name = self.plan.str(node.test_id?);
                let text = node
                    .text
                    .then(|| scene.get(node.scene).expect("mounted node").text);
                Some((name, text))
            })
            .chain(
                self.state
                    .iter()
                    .filter_map(|state| state.region.as_ref())
                    .flat_map(|region| exact_core_regions::views(&self.core, region.parent)),
            )
    }

    /// Refusals journaled by committed turns and boot, oldest first.
    pub fn journal(&self) -> &[String] {
        &self.journal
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
        self.action_with(id, params, |_, _| Ok(()))
    }
    fn action_with(
        &mut self,
        id: ActionsId,
        params: &[Value],
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<(), ActionError> {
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
            check_value(self.plan, param.ty, value, name.starts_with('@')).map_err(
                |e| match e {
                    ValueError::Type => ActionError::ArgumentType {
                        action: self.plan.str(row.name).into(),
                        param: name.into(),
                    },
                    ValueError::NonFinite => ActionError::NonFiniteValue { name: name.into() },
                    ValueError::StringTooLong => ActionError::StringTooLong { name: name.into() },
                },
            )?;
        }
        let state = self.state.as_mut().ok_or(ActionError::UnknownAction(id))?;
        let mut refusal = None;
        let mut journal = Vec::new();
        let result = self.core.turn(|turn| {
            let mut writes = Vec::new();
            let mut scope = Action {
                turn,
                state,
                row,
                params,
                plan: self.plan,
                writes: &mut writes,
                journal: &mut journal,
            };
            if let Err(e) = run(&state.actions[id.0 as usize], self.plan, &mut scope) {
                refusal = Some(ActionError::Trap(e));
                return Err(CoreFault::InvalidPlan);
            }
            let mut final_writes = BTreeMap::new();
            for (id, value) in writes {
                let row = self.plan.slot(id);
                let name = self.plan.str(row.name);
                if let Err(e) = check_value(self.plan, row.ty, &value, false) {
                    refusal = Some(match e {
                        ValueError::Type => ActionError::SlotType { slot: name.into() },
                        ValueError::NonFinite => ActionError::NonFiniteValue { name: name.into() },
                        ValueError::StringTooLong => {
                            ActionError::StringTooLong { name: name.into() }
                        }
                    });
                    return Err(CoreFault::TypeMismatch);
                }
                final_writes.insert(id, value);
            }
            let mut affected = BTreeSet::<usize>::new();
            let clock = SlotsId(state.slots.len() as u32);
            let clock_changed = state.now_ms != state.settled_ms;
            if clock_changed {
                affected.extend(&state.readers[clock.0 as usize]);
            }
            let mut changes = BTreeMap::new();
            for (id, value) in final_writes {
                let slot = &state.slots[id.0 as usize];
                let old = bank(turn.read_cell(slot.cell)?);
                if !exact_core_eval::equivalent(&slot.values[old], &value) {
                    turn.write_cell(slot.cell, DemandValue::Bool(old == 0))?;
                    affected.extend(&state.readers[id.0 as usize]);
                    changes.insert(id, (1 - old, value));
                }
            }
            let mut dependencies = Vec::new();
            let mut runs = affected.len();
            for index in affected {
                let binding: &Binding = &state.bindings[index];
                let mut scope = Image::new(state, &changes, |cell| {
                    turn.read_cell(cell)
                        .map(bank)
                        .map_err(|_| Trap::Malformed { pc: 0 })
                });
                let value = match run(&binding.body, self.plan, &mut scope) {
                    Err(e) if e.refused() => Ok(None),
                    value => value.map(Some),
                };
                let value = value
                    .and_then(|v| {
                        if v.as_ref().is_none_or(Value::is_str) {
                            Ok(v)
                        } else {
                            Err(Trap::TypeMismatch {
                                pc: 0,
                                op: Opcode::Return,
                            })
                        }
                    })
                    .map_err(|e| {
                        refusal = Some(ActionError::Trap(e));
                        CoreFault::TypeMismatch
                    })?;
                let reads = scope.reads;
                journal.append(&mut scope.journal);
                turn.set_text(binding.node, value.as_ref().map_or("", Value::text))?;
                dependencies.push((index, reads, value.is_some()));
            }
            let mut region_reads = None;
            if let Some(region) = &state.region {
                if changes.keys().any(|id| region.reads.contains(id))
                    || clock_changed && region.reads.contains(&clock)
                {
                    let mut image = Image::new(state, &changes, |cell| {
                        turn.read_cell(cell)
                            .map(bank)
                            .map_err(|_| Trap::Malformed { pc: 0 })
                    });
                    let rows = (region.link.rows)(&region.program, self.plan, &mut image);
                    let rows = rows.map_err(|e| {
                        refusal = Some(ActionError::Trap(e));
                        CoreFault::InvalidPlan
                    })?;
                    journal.append(&mut image.journal);
                    runs += rows.len();
                    region_reads = Some(image.reads);
                    (region.link.reconcile)(turn, region.parent, rows)?;
                }
            }
            before_settlement(turn, state)?;
            // Everything installed after the commit is prepared here; the
            // install below only moves it into place.
            let mut readers = BTreeMap::<usize, BTreeSet<usize>>::new();
            for (index, reads, _) in &dependencies {
                let old = &state.bindings[*index].reads;
                for id in old.symmetric_difference(reads) {
                    let set = (readers.entry(id.0 as usize))
                        .or_insert_with(|| state.readers[id.0 as usize].clone());
                    if reads.contains(id) {
                        set.insert(*index);
                    } else {
                        set.remove(index);
                    }
                }
            }
            let lines = once(std::mem::take(&mut journal));
            self.journal
                .try_reserve(lines.len())
                .map_err(|_| CoreFault::AllocationRefused)?;
            Ok(Prepared {
                runs,
                changes,
                dependencies,
                region_reads,
                readers,
                lines,
            })
        });
        let prepared = result.map_err(|v| refusal.unwrap_or(ActionError::Core(v)))?;
        install(state, &mut self.journal, prepared);
        Ok(())
    }
}

/// A committed turn's session records, complete before the epoch commits.
struct Prepared {
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    runs: usize,
    changes: BTreeMap<SlotsId, (usize, Value)>,
    dependencies: Vec<(usize, BTreeSet<SlotsId>, bool)>,
    region_reads: Option<BTreeSet<SlotsId>>,
    readers: BTreeMap<usize, BTreeSet<usize>>,
    lines: Vec<String>,
}

/// Move a committed turn's prepared records into place, allocating nothing.
fn install(state: &mut State, journal: &mut Vec<String>, prepared: Prepared) {
    state.settled_ms = state.now_ms;
    #[cfg(debug_assertions)]
    {
        state.runs += prepared.runs;
    }
    journal.extend(prepared.lines);
    for (id, (next, value)) in prepared.changes {
        state.slots[id.0 as usize].values[next] = value;
        state.slots[id.0 as usize].values[1 - next] = Value::Unit;
    }
    if let (Some(region), Some(reads)) = (&mut state.region, prepared.region_reads) {
        region.reads = reads;
    }
    for (slot, set) in prepared.readers {
        state.readers[slot] = set;
    }
    for (index, reads, shown) in prepared.dependencies {
        state.bindings[index].shown = shown;
        state.bindings[index].reads = reads;
    }
}

struct Action<'a, 's> {
    turn: &'a mut Turn<'s>,
    state: &'a State,
    row: &'a exact_plan::ActionsRow,
    params: &'a [Value],
    plan: &'a Plan,
    writes: &'a mut Vec<(SlotsId, Value)>,
    journal: &'a mut Vec<String>,
}
impl Scope for Action<'_, '_> {
    fn refuse(&mut self, intent: &str, message: &str) {
        self.journal
            .push(format!("router {intent} refused: {message}"));
    }
    fn clock(&mut self) -> Option<f64> {
        Some(self.state.now_ms)
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.state.routes.as_ref()
    }
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        let slot = self
            .state
            .slots
            .get(id.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        let value = self
            .turn
            .read_cell(slot.cell)
            .map_err(|_| Trap::Malformed { pc })?;
        Ok(slot.values[bank(value)].clone())
    }
    fn derive(&mut self, i: u32, pc: usize) -> Result<Value, Trap> {
        match self
            .state
            .derives
            .get(i as usize)
            .ok_or(Trap::Malformed { pc })?
        {
            Derived::Fixed(value) => Ok(value.clone()),
            Derived::Alias(cell, slot) => {
                let value = self
                    .turn
                    .read_cell(*cell)
                    .map_err(|_| Trap::Malformed { pc })?;
                Ok(self.state.slots[slot.0 as usize].values[bank(value)].clone())
            }
        }
    }
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }
    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        if !self
            .row
            .writes
            .iter()
            .any(|id| self.plan.write(id).slot == slot)
        {
            return Err(Trap::WriteNotDeclared { pc, slot: slot.0 });
        }
        self.writes.push((slot, value));
        Ok(())
    }
}

struct Image<'a, F> {
    state: &'a State,
    changes: &'a BTreeMap<SlotsId, (usize, Value)>,
    reads: BTreeSet<SlotsId>,
    selector: F,
    journal: Vec<String>,
}
impl<'a, F> Image<'a, F> {
    fn new(state: &'a State, changes: &'a BTreeMap<SlotsId, (usize, Value)>, selector: F) -> Self {
        Self {
            state,
            changes,
            reads: BTreeSet::new(),
            selector,
            journal: Vec::new(),
        }
    }
}
impl<F: FnMut(CellId) -> Result<usize, Trap>> Scope for Image<'_, F> {
    fn refuse(&mut self, intent: &str, message: &str) {
        self.journal
            .push(format!("router {intent} refused: {message}"));
    }
    fn clock(&mut self) -> Option<f64> {
        self.reads.insert(SlotsId(self.state.slots.len() as u32));
        Some(self.state.now_ms)
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.state.routes.as_ref()
    }
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.reads.insert(id);
        if let Some((_, v)) = self.changes.get(&id) {
            return Ok(v.clone());
        }
        let slot = self
            .state
            .slots
            .get(id.0 as usize)
            .ok_or(Trap::Malformed { pc })?;
        Ok(slot.values[(self.selector)(slot.cell)?].clone())
    }
    fn derive(&mut self, i: u32, pc: usize) -> Result<Value, Trap> {
        match self
            .state
            .derives
            .get(i as usize)
            .ok_or(Trap::Malformed { pc })?
        {
            Derived::Fixed(value) => Ok(value.clone()),
            Derived::Alias(_, slot) => self.slot(*slot, pc),
        }
    }
}

/// Boot only with the evaluator and launch roots supplied by this product.
pub fn boot_selected<'p>(
    p: &'p Plan,
    id: u64,
    space: Constraints,
    location: &str,
    now_ms: f64,
    links: crate::Links,
) -> Result<Session<'p>, String> {
    if !(0. ..=MAX_CLOCK).contains(&now_ms) {
        return Err("launch clock must fit the exact nonnegative millisecond range".into());
    }
    let mut core = CoreSession::new(id);
    let admission = crate::admit_with(p, links.regions.map(|r| r.shape))?;
    let gaps = admission.missing;
    if !gaps.is_empty() {
        return Err(format!("implement missing format-6 constructs: {gaps:?}"));
    }
    if !needs_session(p, &admission.used) {
        let mut order = Vec::new();
        let bytes = translate::scene(
            p,
            space,
            support::lookup,
            &mut Default::default(),
            &BTreeMap::new(),
            &mut order,
        )?;
        core.boot_plan(&bytes)
            .map_err(|e| format!("core boot refused: {e:?}"))?;
        let mounted = roles(p, &order, &core.reader())?;
        return Ok(Session {
            core,
            plan: p,
            state: None,
            mounted,
            now_ms,
            journal: Vec::new(),
        });
    }
    let (routes, router) = if p.router.is_some() {
        let (routes, initial) = links.routes.ok_or("link the declared router")?(p, location)?;
        (Some(routes), Some(initial))
    } else {
        (None, None)
    };
    let lower = links.body;
    let mut journal: Vec<String> = (routes.iter())
        .filter_map(|r| r.launch_refusal().map(String::from))
        .collect();
    let mut state = State {
        region: None,
        settled_ms: now_ms,
        now_ms,
        routes,
        slots: Vec::new(),
        derives: Vec::new(),
        actions: Vec::new(),
        bindings: Vec::new(),
        readers: vec![BTreeSet::new(); p.slots.len() + 1],
        #[cfg(debug_assertions)]
        runs: 0,
    };
    let changes = BTreeMap::new();
    for (i, row) in p.slots.iter().enumerate() {
        let mut scope = Image::new(&state, &changes, |_| Ok(0));
        let value = if Some(SlotsId(i as u32)) == p.router {
            router.clone().ok_or("missing route table")?
        } else {
            run(&lower(p.code(row.init))?, p, &mut scope).map_err(|e| format!("slot {i}: {e:?}"))?
        };
        journal.append(&mut scope.journal);
        if !value.conforms(p, row.ty) {
            return Err(format!("slot {i} initializer violates its declared type"));
        }
        let cell = core
            .source(DemandValue::Bool(false))
            .map_err(|e| format!("{e:?}"))?;
        state.slots.push(Slot {
            cell,
            values: [value, Value::Unit],
        });
    }
    for row in &p.derives {
        let derived = if let Some(id) = alias(p.code(row.body)) {
            // A product links every body it reads, whichever path runs it.
            lower(p.code(row.body))?;
            let cell = core
                .derive(Expr::Read(state.slots[id.0 as usize].cell))
                .map_err(|e| format!("{e:?}"))?;
            Derived::Alias(cell, id)
        } else {
            let mut image = Image::new(&state, &changes, |_| Ok(0));
            let value = run(&lower(p.code(row.body))?, p, &mut image)
                .map_err(|e| format!("derive {}: {e:?}", p.str(row.name)))?;
            journal.append(&mut image.journal);
            if !value.conforms(p, row.ty) {
                return Err(format!(
                    "derive {} violates its declared type",
                    p.str(row.name)
                ));
            }
            Derived::Fixed(value)
        };
        state.derives.push(derived);
    }
    for row in &p.actions {
        state.actions.push(lower(p.code(row.body))?);
    }
    if !p.regions.is_empty() {
        let link = links.regions.ok_or("link the plan's keyed text region")?;
        let program = (link.lower)(p, lower)?;
        let mut image = Image::new(&state, &changes, |_| Ok(0));
        let rows = (link.rows)(&program, p, &mut image).map_err(|e| format!("region: {e:?}"))?;
        journal.append(&mut image.journal);
        let reads = image.reads;
        let parent = core
            .turn(|turn| {
                for cell in state.derives.iter().filter_map(Derived::cell) {
                    turn.retain(cell, RootKind::Settlement)?;
                }
                (link.mount)(turn, space, rows)
            })
            .map_err(|e| format!("region: {e:?}"))?;
        state.region = Some(MountedRegion {
            link,
            program,
            parent,
            reads,
        });
        return Ok(Session {
            core,
            plan: p,
            state: Some(state),
            mounted: Vec::new(),
            now_ms,
            journal: once(journal),
        });
    }
    let mut dynamic = BTreeMap::new();
    let mut bodies = BTreeMap::new();
    for (i, b) in p.bindings.iter().enumerate() {
        let property = support::lookup(&binding_name(&b));
        if !matches!(property, Some(support::Lower::Text)) {
            if matches!(property, Some(support::Lower::TestId)) {
                lower(p.code(b.expr))?;
            }
            continue;
        }
        if code::Scan::default().literal(p.code(b.expr)).is_ok() {
            lower(p.code(b.expr))?;
            continue;
        }
        let body = lower(p.code(b.expr))?;
        let mut image = Image::new(&state, &changes, |_| Ok(0));
        let value = match run(&body, p, &mut image) {
            Err(e) if e.refused() => None,
            value => Some(value.map_err(|e| format!("binding {i}: {e:?}"))?),
        };
        journal.append(&mut image.journal);
        let id = BindingsId(i as u32);
        let text = value.as_ref().map_or(Some(""), Value::as_str);
        dynamic.insert(id, text.ok_or("text binding requires a string")?.to_owned());
        bodies.insert(id, (body, image.reads, value.is_some()));
    }
    let mut order = Vec::new();
    let bytes = translate::scene(
        p,
        space,
        support::lookup,
        &mut Default::default(),
        &dynamic,
        &mut order,
    )?;
    let table = text_opcode_table();
    let layout = PlanLoader::load(&bytes, &table).map_err(|e| format!("{e:?}"))?;
    core.turn(|turn| {
        turn.execute(&layout, &table, VmBudget::default())?;
        for cell in state.derives.iter().filter_map(Derived::cell) {
            turn.retain(cell, RootKind::Settlement)?;
        }
        Ok(())
    })
    .map_err(|e| format!("core boot refused: {e:?}"))?;
    let mounted = roles(p, &order, &core.reader())?;
    for (id, node) in order.iter().zip(&mounted) {
        for b in p.node(*id).bindings.iter() {
            if let Some((body, reads, shown)) = bodies.get(&b) {
                let index = state.bindings.len();
                for slot in reads {
                    state.readers[slot.0 as usize].insert(index);
                }
                state.bindings.push(Binding {
                    body: body.clone(),
                    reads: reads.clone(),
                    node: node.scene,
                    shown: *shown,
                });
            }
        }
    }
    Ok(Session {
        core,
        plan: p,
        state: Some(state),
        mounted,
        now_ms,
        journal: once(journal),
    })
}

/// Each distinct refusal is journaled once per commit.
fn once(commit: Vec<String>) -> Vec<String> {
    let mut journal = Vec::new();
    for line in commit {
        if !journal.contains(&line) {
            journal.push(line);
        }
    }
    journal
}

fn roles(
    p: &Plan,
    order: &[exact_plan::NodesId],
    scene: &exact_core::scene_delta::ReaderProjection,
) -> Result<Vec<Mounted>, String> {
    let mut mounted = Vec::new();
    for (i, id) in order.iter().enumerate() {
        let mut test_id = None;
        let mut text = false;
        for id in p.node(*id).bindings.iter() {
            let binding = p.binding(id);
            match support::lookup(&binding_name(&binding)) {
                Some(support::Lower::Text) => text = true,
                Some(support::Lower::TestId) => {
                    let Ok(code::Value::Str(id)) =
                        code::Scan::default().literal(p.code(binding.expr))
                    else {
                        return Err("test-id.dynamic".into());
                    };
                    test_id = Some(id);
                }
                _ => {}
            }
        }
        let scene = scene.node_at(i as u32).ok_or("missing node")?.id;
        mounted.push(Mounted {
            text,
            test_id,
            scene,
        });
    }
    Ok(mounted)
}

#[cfg(test)]
#[path = "state_work_tests.rs"]
mod work_tests;
