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
use exact_core_eval::{check_value, ReadSite, Scope, Step, Trap};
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
        || !p.resources.is_empty()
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

pub const MAX_CLOCK: f64 = 9_007_199_254_740_991.;
#[derive(Clone, Copy)]
struct Derived {
    slot: SlotsId,
    alias: Option<CellId>,
}
enum Destination {
    Resource(usize),
    Property(SlotId, Field, exact_plan::BindingsId),
    Style(
        SlotId,
        Field,
        Box<dyn crate::BoundStyle>,
        u32,
        exact_plan::BindingsId,
    ),
    Derive(SlotsId, exact_plan::TypesId, DerivesId),
}
struct MountedRegion {
    render: crate::RegionRender,
    links: crate::RegionLinks,
    live: Instances<Value>,
    position: RegionPosition,
    program: Box<dyn std::any::Any>,
    reads: BTreeSet<usize>,
    /// The kept occurrences, when the region is the root's only content, behind the link
    /// that keeps them.
    rows: Option<(crate::KeptLinks, Box<dyn std::any::Any>)>,
    positions: bool,
}
/// A turn's change to the mounted region, installed when the turn commits.
enum RegionChange {
    Whole {
        reads: BTreeSet<usize>,
        live: Instances<Value>,
        rows: Option<(crate::KeptLinks, Box<dyn std::any::Any>)>,
    },
    Rows(Box<dyn std::any::Any>),
}
#[derive(Default)]
struct State {
    #[cfg(test)]
    evaluations: usize,
    data: Option<Box<dyn exact_core_data::Book>>,
    schedule: Option<&'static scheduled::Schedule>,
    mutation_start: usize,
    region: Option<MountedRegion>,
    routes: Option<exact_core_eval::routes::Routes>,
    /// The route link's check of a written router value, present with `routes`.
    router: Option<fn(&exact_core_eval::routes::Routes, &Value) -> bool>,
    /// The evaluator the product linked; boot refuses a stateful plan without one.
    run: Option<crate::RunLink>,
    theme: Option<crate::ThemeLink>,
    now_ms: f64,
    settled_ms: f64,
    graph: Bindings<Value, Vec<Step>, Destination>,
    derives: Vec<Option<Derived>>,
    executable: BTreeMap<u32, std::rc::Rc<[Step]>>,
    actions: Vec<Vec<Step>>,
}

pub struct Session<'p, const DATA: bool = true> {
    core: CoreSession,
    plan: &'p Plan,
    state: Option<State>,
    mounted: Sites,
    journal: Vec<String>,
    now_ms: f64,
}

pub type ActionError = exact_core::vm::action::ActionFault<ActionsId, EventError, Trap>;

mod actions;
mod data;
pub(crate) mod rows;
pub(crate) mod scheduled;
mod settlement;

impl<const DATA: bool> Session<'_, DATA> {
    /// What the session retains beyond its slots, as text two sessions of the same state
    /// agree on: each binding's reads and its readers, the mounted region's reads and its
    /// kept occurrences with their items, reads and bytes. Development builds only.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn retained(&self) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        let Some(state) = &self.state else {
            return out;
        };
        for (i, b) in state.graph.bindings.iter().enumerate() {
            writeln!(out, "binding {i} reads {:?}", b.reads).unwrap();
        }
        for (i, r) in state.graph.readers.iter().enumerate() {
            writeln!(out, "source {i} readers {:?}", r.iter().collect::<Vec<_>>()).unwrap();
        }
        if let Some(region) = &state.region {
            match &region.rows {
                Some((k, rows)) => (k.fns.describe)(rows.as_ref(), &mut out),
                None => writeln!(out, "region reads {:?}", region.reads).unwrap(),
            }
        }
        out
    }
    /// The reservation bounds for this session's turns.
    pub fn limits(&mut self) -> &mut exact_core::journal::Limits {
        self.core.limits()
    }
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
        let mut snapshot = Image::<DATA>::new(state, &changes);
        let site = self.occurrence(target).map(|(id, f)| {
            snapshot.context = f.clone();
            exact_plan::NodesId(*id)
        });
        let (action, args) = self
            .mounted
            .invocation(
                self.plan,
                target,
                site,
                kind,
                payload,
                &mut snapshot,
                state.run,
            )
            .map_err(ActionError::Event)?;
        Ok((action, args, snapshot.context))
    }

    /// The session clock, in milliseconds.
    pub fn now(&self) -> f64 {
        self.now_ms
    }
    /// Advance the session clock. Schedulers run current-time work through the data book.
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

    /// Apply a host's next router value to the already mounted document, at the live time
    /// sampled when the turn began.
    pub fn set_route(&mut self, value: Value, now: Option<f64>) -> Result<(), ActionError> {
        let slot = self.plan.router.ok_or(ActionError::MissingRouter)?;
        self.sampled(now, ActionError::MissingRouter, |s| {
            s.settle(
                &Context::default(),
                |_, _| {
                    Ok(ActionIntents {
                        writes: vec![(slot, value)],
                        ..ActionIntents::default()
                    })
                },
                |_, _| Ok(()),
            )
            .map(drop)
        })
    }
}

impl MountedRegion {
    /// Render every occurrence: one at a time when the region is the root's only keyed
    /// content, so that each is kept, and through the whole render otherwise.
    fn whole<const DATA: bool>(
        &self,
        p: &Plan,
        program: Option<&rows::Program<'_>>,
        theme: Option<crate::ThemeLink>,
        image: &mut Image<'_, DATA>,
        locals: &LocalWrites<Value>,
    ) -> Result<
        (
            Vec<exact_core::keyed::tree::Node<Value>>,
            Instances<Value>,
            Option<(crate::KeptLinks, Box<dyn std::any::Any>)>,
        ),
        Trap,
    > {
        let keyed = program.and_then(|k| Some((k, (k.links.rows)(self.program.as_ref())?)));
        match keyed {
            Some((program, region)) => {
                let mut live = Instances::default();
                let (nodes, rows) = (program.links.fns.whole)(
                    program, p, region, image, &self.live, locals, &mut live,
                )?;
                Ok((nodes, live, Some((program.links, rows))))
            }
            None => {
                let (mut nodes, live) =
                    (self.render)(self.program.as_ref(), p, image, &self.live, locals)?;
                if let Some(theme) = theme {
                    (theme.rows)(p, &mut nodes);
                }
                Ok((nodes, live, None))
            }
        }
    }
}

struct Prepared {
    candidate: Candidate<Value>,
    region_reads: Option<RegionChange>,
    names: exact_core::scene_names::Names,
    #[cfg_attr(not(test), allow(dead_code))]
    runs: usize,
    lines: Vec<String>,
    work: Option<Box<dyn std::any::Any>>,
}

#[derive(Default)]
struct ActionIntents {
    writes: Vec<(SlotsId, Value)>,
    journal: Vec<String>,
    refresh: BTreeSet<usize>,
    sends: Vec<exact_core_data::Send>,
    head: Option<usize>,
}
fn install<const DATA: bool>(
    state: &mut State,
    sites: &mut Sites,
    journal: &mut Vec<String>,
    prepared: Prepared,
) {
    state.settled_ms = state.now_ms;
    #[cfg(test)]
    {
        state.evaluations += prepared.runs;
    }
    sites.names = prepared.names;
    journal.extend(prepared.lines);
    prepared.candidate.install(&mut state.graph);
    if let (true, Some(work)) = (DATA, prepared.work) {
        state
            .data
            .as_mut()
            .expect("prepared resource work")
            .install(work, state.now_ms);
    }
    if let (true, Some(data)) = (DATA, &mut state.data) {
        data.settled_failures();
    }
    match (&mut state.region, prepared.region_reads) {
        (Some(r), Some(RegionChange::Whole { reads, live, rows })) => {
            r.reads = reads;
            r.live = live;
            r.rows = rows;
        }
        (Some(r), Some(RegionChange::Rows(patch))) => {
            if let Some((k, rows)) = &mut r.rows {
                (k.fns.install)(rows.as_mut(), patch, &mut r.live);
            }
        }
        _ => {}
    }
}

struct Image<'a, const DATA: bool> {
    journal: Vec<String>,
    context: Context<Value>,
    state: &'a State,
    changes: &'a BTreeMap<usize, Value>,
    reads: BTreeSet<usize>,
    params: &'a [Value],
    allowed: Option<(&'a Plan, exact_plan::WritesRange)>,
    writes: Vec<(SlotsId, Value)>,
    refresh: BTreeSet<usize>,
    sends: Vec<exact_core_data::Send>,
}
impl<'a, const DATA: bool> Image<'a, DATA> {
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
            refresh: BTreeSet::new(),
            sends: Vec::new(),
        }
    }
}
impl<const DATA: bool> Scope for Image<'_, DATA> {
    fn reads(&mut self) -> Option<&mut BTreeSet<usize>> {
        Some(&mut self.reads)
    }
    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        if !DATA {
            return Ok(Value::Bool(false));
        }
        let cell = data::mutation_cell(self.state.mutation_start, index, failed);
        self.state
            .graph
            .read(cell, self.changes, &mut self.reads)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn send(
        &mut self,
        index: usize,
        source: exact_plan::StrId,
        args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap> {
        if !DATA
            || self.state.data.is_none()
            || !self.allowed.is_some_and(|(plan, writes)| {
                let slot = plan.mutations[index].slot;
                writes.iter().any(|id| plan.write(id).slot == slot)
            })
        {
            return Err(Trap::Malformed { pc });
        }
        self.sends.push(exact_core_data::Send {
            pc,
            index,
            source,
            args,
        });
        Ok(())
    }
    fn refresh(&mut self, index: usize, pc: usize) -> Result<(), Trap> {
        if !DATA || self.allowed.is_none() {
            return Err(Trap::Malformed { pc });
        }
        self.refresh.insert(index);
        Ok(())
    }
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
    fn resource(
        &mut self,
        i: u32,
        part: exact_core_eval::ResourcePart,
        pc: usize,
    ) -> Result<Value, Trap> {
        if !DATA {
            return Err(Trap::Malformed { pc });
        }
        let plan = self.state.data.as_ref().ok_or(Trap::Malformed { pc })?;
        let cell =
            u32::try_from(plan.cell(i as usize, part)).map_err(|_| Trap::Malformed { pc })?;
        self.slot(SlotsId(cell), pc)
    }
}

/// Evaluate through the product's linked evaluator, which boot required.
fn eval(
    run: Option<crate::RunLink>,
    steps: &[Step],
    plan: &Plan,
    scope: &mut dyn Scope,
) -> Result<Value, Trap> {
    run.ok_or(Trap::Malformed { pc: 0 })?(steps, plan, scope)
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
    boot_product::<true>(p, id, space, location, now_ms, links)
}

/// Boot a product with data selected from the presence of its emitted source link.
pub fn boot_product<'p, const DATA: bool>(
    p: &'p Plan,
    id: impl Into<exact_core::layout_seam::SessionInputs>,
    space: Constraints,
    location: &str,
    now_ms: f64,
    links: crate::Links,
) -> Result<Session<'p, DATA>, String> {
    if !(0. ..=MAX_CLOCK).contains(&now_ms) {
        return Err("launch clock must fit the exact nonnegative millisecond range".into());
    }
    if !DATA && (!p.resources.is_empty() || !p.fetches.is_empty()) {
        return Err("select sources in the product's generated links".into());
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
    core.set_layout_factory(links.layout);
    let admission =
        crate::inspect_selected::<DATA>(p, support::lookup, &mut Default::default(), links)?;
    admission.require_supported()?;
    let (order, marker) = translate::schedule(p, links.regions);
    let stateful = needs_session(p, &admission.used);
    let layout = translate::scene(
        p,
        space,
        support::lookup,
        &mut Default::default(),
        links,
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
        let link = links.routes.ok_or("link the declared router")?;
        let (routes, initial) = (link.launch)(p, location)?;
        (Some((routes, link.router)), Some(initial))
    } else {
        (None, None)
    };
    let (routes, check) = routes.unzip();
    let mut journal: Vec<String> = routes
        .iter()
        .filter_map(|r| r.launch_refusal().map(String::from))
        .collect();
    let lower = links.body;
    let evaluator = links.run.ok_or("link the evaluator for a stateful plan")?;
    let resource_slots = if DATA { p.resources.len() * 3 } else { 0 };
    let mutations = if DATA { p.mutations.len() } else { 0 };
    let mut state = State {
        settled_ms: now_ms,
        now_ms,
        routes,
        router: check,
        run: Some(evaluator),
        theme: links.theme,
        derives: vec![None; p.derives.len()],
        mutation_start: p.slots.len() + resource_slots,
        graph: Bindings::new(p.slots.len() + p.derives.len() + resource_slots + mutations * 2),
        schedule: if DATA {
            links.data.and_then(|d| d.schedule)
        } else {
            None
        },
        data: if !DATA || !crate::uses_data(p, &admission.used) {
            None
        } else {
            Some((links.data.ok_or("link the declared sources")?.lower)(
                p,
                lower,
                links.fetches,
            )?)
        },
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
        let mut scope = Image::<DATA>::new(&state, &changes);
        let value = if Some(SlotsId(i as u32)) == p.router {
            router.clone().ok_or("missing route table")?
        } else {
            evaluator(&lower(p.code(row.init))?, p, &mut scope)
                .map_err(|e| format!("slot {i}: {e:?}"))?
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
    if DATA {
        data::sources(&mut state, core, mutations)?;
    }
    let mut questions = BTreeMap::new();
    for index in crate::code::derive_order::<DATA>(p)? {
        if DATA && index >= p.derives.len() {
            data::boot_question(
                p,
                &mut state,
                &changes,
                &mut questions,
                index - p.derives.len(),
            )?;
            continue;
        }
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
            let mut image = Image::<DATA>::new(&state, &changes);
            let value =
                evaluator(&body, p, &mut image).map_err(|e| format!("derive {name}: {e:?}"))?;
            if !value.conforms(p, row.ty) {
                if value.typed(p, row.ty) {
                    return Err(format!("derive `{name}` holds a number that is not finite"));
                }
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
                target: Destination::Derive(slot, row.ty, DerivesId(index as u32)),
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
        let mut image = Image::<DATA>::new(&state, &changes);
        // The index scan runs only for a region that is kept.
        let keyed = link
            .kept
            .and_then(|k| Some((k, (k.rows)(program.as_ref())?)));
        let positions = keyed.is_some_and(|(k, _)| (k.fns.reads_index)(p));
        let (rows, live, kept) = match keyed {
            Some((kept_links, index)) => {
                let mut live = Instances::default();
                let program = rows::Program {
                    links: kept_links,
                    program: program.as_ref(),
                    theme: links.theme,
                    positions,
                };
                let (rows, kept) = (kept_links.fns.whole)(
                    &program,
                    p,
                    index,
                    &mut image,
                    &Instances::default(),
                    &LocalWrites::new(),
                    &mut live,
                )
                .map_err(|e| e.message(p))?;
                (rows, live, Some((kept_links, kept)))
            }
            None => {
                let (mut rows, live) = (link.render)(
                    program.as_ref(),
                    p,
                    &mut image,
                    &Instances::default(),
                    &LocalWrites::new(),
                )
                .map_err(|e| e.message(p))?;
                if let Some(theme) = links.theme {
                    (theme.rows)(p, &mut rows);
                }
                (rows, live, None)
            }
        };
        journal.append(&mut image.journal);
        Some((
            parent,
            cut,
            rows,
            program,
            image.reads,
            live,
            kept,
            positions,
        ))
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
            let mut image = Image::<DATA>::new(&state, &changes);
            let value = match evaluator(&body, p, &mut image) {
                Err(e) if e.refused() && field.unsets_on_refusal() => None,
                v => Some(v.map_err(|e| format!("binding {}: {e:?}", index.0))?),
            };
            journal.append(&mut image.journal);
            let forms = if matches!(field, Field::Style(..))
                && crate::code::Scan::default()
                    .literal(p.code(b.expr))
                    .is_err()
            {
                Some(
                    links
                        .styles
                        .ok_or("link the computed style")?
                        .prepare(p, &b)
                        .ok_or("unrepresented style alternative")?,
                )
            } else {
                None
            };
            bindings.push((field, value, body, image.reads, forms, index));
        }
        fields.push(bindings);
    }
    let work = core
        .turn(|turn| {
            for cell in state.derives.iter().flatten().filter_map(|d| d.alias) {
                turn.retain(cell, RootKind::Settlement)?;
            }
            turn.execute_mounted(&layout, &table, VmBudget::default(), |turn, index, site| {
                let id = order[index];
                let bindings = &mut fields[index];
                let control = crate::sites::literal_prop(p, &p.node(id), "type");
                mounted.mount(p, site, id, control)?;
                for (field, value, body, reads, forms, binding) in bindings.drain(..) {
                    let target = if let Some(forms) = forms {
                        let view = index as u32 + 1;
                        forms.publish(
                            turn,
                            site,
                            field,
                            value.as_ref().ok_or(CoreFault::TypeMismatch)?,
                            &mut journal,
                            view,
                        )?;
                        Destination::Style(site, field, forms, view, binding)
                    } else {
                        let value = match links.theme {
                            Some(t) => value.map(|v| (t.themed)(p, field, v)),
                            None => value,
                        };
                        crate::field::publish(
                            field,
                            turn,
                            &mut mounted.names,
                            site,
                            value.as_ref(),
                        )?;
                        Destination::Property(site, field, binding)
                    };
                    if !reads.is_empty() {
                        state.graph.subscribe(Binding {
                            target,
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
                        exact_core::keyed::tree::attach(
                            turn,
                            owner.ok_or(CoreFault::InvalidPlan)?,
                        )?;
                    }
                }
                Ok(())
            })?;
            if let Some((_, cut, rows, program, reads, mut live, kept, positions)) = region.take() {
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
                let kept = kept.map(|(links, mut k)| {
                    (links.fns.placed)(k.as_mut(), turn, parent);
                    (links, k)
                });
                state.region = Some(MountedRegion {
                    render: links.regions.unwrap().render,
                    links: links.regions.unwrap(),
                    live,
                    program,
                    position: RegionPosition { parent, cut },
                    reads,
                    rows: kept,
                    positions,
                });
            }
            if DATA {
                state
                    .data
                    .as_mut()
                    .map(|data| data.prepare(p, turn, questions, None))
                    .transpose()
            } else {
                Ok(None)
            }
        })
        .map_err(|e| format!("core boot refused: {e:?}"))?;
    if let (true, Some(work)) = (DATA, work) {
        state
            .data
            .as_mut()
            .expect("prepared resource work")
            .install(work, state.now_ms);
    }
    session.state = Some(state);
    session.mounted = mounted;
    session.journal = once(journal);
    Ok(session)
}

/// Each distinct refusal is journaled once per commit.
/// The field bodies a render evaluated, over every node it produced.
#[cfg(debug_assertions)]
fn rendered_fields(rows: &[exact_core::keyed::tree::Node<Value>]) -> u64 {
    rows.iter()
        .map(|n| n.fields.len() as u64 + 2 + rendered_fields(&n.children))
        .sum()
}
#[cfg(not(debug_assertions))]
fn rendered_fields(_: &[exact_core::keyed::tree::Node<Value>]) -> u64 {
    0
}
fn once(mut lines: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    lines.retain(|line| seen.insert(line.clone()));
    lines
}

#[cfg(test)]
#[path = "state_work_tests.rs"]
mod work_tests;

#[cfg(all(test, debug_assertions))]
#[path = "state/data_work_tests.rs"]
mod data_work_tests;

#[cfg(test)]
#[path = "state/door_tests.rs"]
mod door_tests;
