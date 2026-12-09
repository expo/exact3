//! List-step and render multiplicity estimates for an admitted compiler plan.
//!
//! The VM checks the list-step meter in `step` in `runner/src/vm.rs`.
//! Callback entry reaches it from `runner/src/machine.rs`, and list calls
//! use it from `runner/src/vm/list_call.rs`. The estimate adds charges along
//! a path, takes the larger bound at a branch, and multiplies each callback's
//! entry and body charges by the subject length.
use code::{Cached, Evaluation, Frame, Scope};
use exact_plan::{
    ActionsId, ArmsId, BindingsRange, DerivesId, DerivesRow, HandlersId, MutationsId, NodesId,
    Plan, RegionKind, RegionsId, ResourcesId, SequencesId, SlotsId, SlotsRow, StrId, TimersId,
    TypeKind,
};
use std::collections::{HashMap, HashSet};
pub use values::Inputs;
use values::{prefer, Form, Graph, Literal, Op, Quantity, Remedies, Value, Visits, ONE, ZERO};

mod code;
mod coverage;
pub use coverage::Coverage;
use coverage::Kind;
mod inputs;
#[cfg(test)]
mod tests;
mod values;
mod warnings;
pub(crate) use warnings::append as append_warnings;
pub use warnings::{plan_warnings, plan_warnings_mapped};

/// The runner's per-evaluation list-step limit, held to its VM in the compiler tests.
pub const LIST_STEP_LIMIT: u64 = 65_536;

/// A plan value whose size has no established upper bound.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Input {
    /// A resource response.
    Reply(ResourcesId),
    /// A mutation response.
    Mutation(MutationsId),
    /// State without an invariant the plan establishes.
    Slot(SlotsId),
    /// Snapshot props, activity state or widget configuration provided by the host.
    Snapshot(SlotsId),
    /// State restored from the platform store.
    PersistedState(SlotsId),
    /// A root slot or a tab panel slot restored from an earlier plan.
    CarriedState(SlotsId),
    /// Root instance state that initializes after settlement or comes from a reload.
    LateState(SlotsId),
    /// A locale set by the host.
    Locale(SlotsId),
    /// An input admitted by an action parameter.
    Parameter(ActionsId, u16),
    /// The selected route or its navigation stack.
    Route,
    /// The values of a path parameter along the selected stack.
    RouteParameter(Option<StrId>),
    /// A URL query value and its key when the plan names one.
    Query(Option<StrId>),
    /// The clock or timer.
    Clock,
    /// Geometry or hit-testing results from the presented view.
    Geometry,
    /// Files the host passed to the app.
    SharedFiles,
    /// A render-row item or position.
    Row(Option<RegionsId>),
    /// The analysis exceeded its branch snapshot limit.
    AnalysisSnapshotLimit,
    /// The analysis exceeded its callback nesting limit.
    AnalysisCallbackLimit,
    /// The analysis could not interpret an admitted body.
    AnalysisIncomplete,
    /// An expression for which the plan supplies no upper bound.
    PlanValue,
}

/// A conservative upper bound, or a witness to a missing bound.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Bound {
    /// Arithmetic saturates at u64::MAX, which is above the meter.
    AtMost(u64),
    /// An input that can affect work above the limit.
    FromInput(Input),
    /// More than one named input contributes to the unknown work.
    FromInputs(Inputs),
}

/// An evaluation or rendering site in the plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Site {
    /// An action body.
    Action(ActionsId),
    /// A derive body.
    Derive(DerivesId),
    /// A state initializer.
    State(SlotsId),
    /// Authored arguments for an event handler.
    Handler(NodesId, HandlersId),
    /// A timer gate or key.
    Timer(TimersId),
    /// A sequence configuration, gate or key.
    Sequence(SequencesId),
    /// A resource subject, key and request arguments.
    Resource(ResourcesId),
    /// A region subject and its row keys.
    RenderRegion(RegionsId),
    /// A rendered node and its bindings.
    RenderNode(NodesId),
}

/// A site's work in one VM evaluation and its multiplicity in one render.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SiteBound {
    /// The plan row that owns the work.
    pub site: Site,
    /// List steps in a single evaluation at the site.
    pub steps: Bound,
    /// Occurrences in a render, or one for a single action invocation.
    pub instances: Bound,
    /// Which values and which runner limit these estimates cover.
    pub assumptions: Assumptions,
    remedies: Remedies,
    row_remedies: Remedies,
}

/// The scope of a termination estimate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Assumptions {
    /// The list-step meter for one evaluation on this plan, with all
    /// type-admitted values, including snapshot, restored and carried state.
    AdmittedValues,
}

impl SiteBound {
    /// Whether the list-step estimate holds for every admitted value.
    pub fn holds_for_all_admitted_values(&self) -> bool {
        match self.assumptions {
            Assumptions::AdmittedValues => {
                matches!(self.steps, Bound::AtMost(n) if n <= LIST_STEP_LIMIT)
            }
        }
    }
}

/// Estimate work directly from a validated compiler plan. The plan remains
/// untouched and the results are separate from admission.
pub fn termination_bounds(plan: &Plan) -> Vec<SiteBound> {
    Pass::new(plan).run().0
}

/// The compiler's estimates and advisory warnings from one analysis of a plan.
pub struct Check<'a> {
    plan: &'a Plan,
    bounds: Vec<SiteBound>,
    visits: Visits,
    iteration_sites: usize,
    coverage: Coverage,
}

impl<'a> Check<'a> {
    /// Analyze the admitted plan and count its distinct metered instructions.
    pub fn new(plan: &'a Plan) -> Self {
        Self::with_render_bindings(plan, true)
    }

    /// Verification's omission seed skips analysis of every render binding.
    #[doc(hidden)]
    pub fn with_render_bindings(plan: &'a Plan, render_bindings: bool) -> Self {
        let mut pass = Pass::new(plan);
        pass.iterations = Some(HashSet::new());
        pass.visited = Some(coverage::Visited::default());
        pass.render_bindings = render_bindings;
        let (bounds, visits, iteration_sites, coverage) = pass.analyze();
        Self {
            plan,
            bounds,
            visits,
            iteration_sites,
            coverage: coverage.expect("verification requests body coverage"),
        }
    }

    /// Compare body visits with the admitted plan's own tables.
    pub fn coverage(&self) -> Coverage {
        self.coverage
    }

    /// Metered iteration instruction sites in the interned plan bytecode.
    pub fn iteration_sites(&self) -> usize {
        self.iteration_sites
    }

    /// Per-evaluation list-step and render-instance bounds for the plan.
    pub fn bounds(&self) -> &[SiteBound] {
        &self.bounds
    }

    /// Whether this check has any list-step or render-instance warning.
    pub fn has_warnings(&self) -> bool {
        self.bounds.iter().any(|bound| {
            !bound.holds_for_all_admitted_values() || warnings::unbounded_rows(self.plan, bound)
        })
    }

    /// Emit the existing diagnostics at their mapped source sites.
    pub fn warnings(mut self, mapped: &crate::Sites, emit: impl FnMut(Site, crate::LowerError)) {
        warnings::format_for(
            self.plan,
            (None, Some(mapped)),
            self.bounds,
            true,
            emit,
            &mut self.visits,
            #[cfg(test)]
            tests::Seed::None,
        );
    }
}

struct Slot {
    value: Value,
    writes: Quantity,
    writer_shape: Option<Value>,
    external: Option<Input>,
}

#[derive(Clone)]
struct RenderScope {
    frames: Vec<Frame>,
    instances: Quantity,
}

struct Pass<'a> {
    plan: &'a Plan,
    view: exact_plan::PlanView,
    graph: Graph,
    text_sizes: HashMap<StrId, Quantity>,
    values: Vec<Value>,
    code_cache: HashMap<(u32, u32), Cached>,
    slots: Vec<Slot>,
    owned_slots: Vec<Vec<SlotsId>>,
    collecting_writer_shapes: bool,
    derives: Vec<Evaluation>,
    resources: Vec<Value>,
    scopes: Vec<Option<RenderScope>>,
    sites: Vec<(Site, Quantity, Quantity)>,
    iterations: Option<HashSet<u32>>,
    visited: Option<coverage::Visited>,
    render_bindings: bool,
    analysis_limit: Option<Input>,
    #[cfg(test)]
    seed: tests::Seed,
}

impl<'a> Pass<'a> {
    fn new(plan: &'a Plan) -> Self {
        let mut pass = Self {
            plan,
            view: exact_plan::PlanView::new(plan),
            graph: Graph::new(),
            text_sizes: HashMap::new(),
            values: Vec::new(),
            code_cache: HashMap::new(),
            slots: Vec::new(),
            owned_slots: vec![Vec::new(); plan.regions.len()],
            collecting_writer_shapes: false,
            derives: Vec::new(),
            resources: Vec::new(),
            scopes: vec![None; plan.nodes.len() + plan.regions.len()],
            sites: Vec::new(),
            iterations: None,
            visited: None,
            render_bindings: true,
            analysis_limit: None,
            #[cfg(test)]
            seed: tests::Seed::None,
        };
        let panels = inputs::carried_panels(plan, &mut pass.graph);
        for (i, row) in plan.slots.iter().enumerate() {
            let id = SlotsId(i as u32);
            let external = Self::external_slot(plan, id, row, &panels);
            let input = external.unwrap_or(Input::Slot(id));
            let value = pass.unknown(Form::Typed(row.ty), input);
            if let Some(owner) = row
                .owner
                .filter(|_| external.is_none() && plan.list_maximum(row.ty).is_none())
            {
                pass.owned_slots[plan.arm(owner).region.0 as usize].push(id);
            }
            pass.slots.push(Slot {
                value,
                writes: ZERO,
                writer_shape: None,
                external,
            });
        }
        for row in plan.derives.iter() {
            let value = Value::measured(
                pass.graph.input(Input::PlanValue),
                Form::Typed(row.ty),
                Input::PlanValue,
            );
            let steps = pass.graph.input(Input::PlanValue);
            pass.derives.push(Evaluation { value, steps });
        }
        for (i, row) in plan.resources.iter().enumerate() {
            let input = Input::Reply(ResourcesId(i as u32));
            let value = pass.unknown(Form::Typed(row.ty), input);
            let value = if !row.each.is_empty() {
                // The subject bounds the number of members; a reply
                // supplies each member's payload independently.
                let ty = plan.type_(row.ty).elem;
                let item = pass.unknown(ty.map_or(Form::Unknown, Form::Typed), input);
                pass.list(value.size, item, input)
            } else {
                value
            };
            pass.resources.push(value);
        }
        pass
    }

    fn run(self) -> (Vec<SiteBound>, Visits) {
        let (sites, visits, _, _) = self.analyze();
        (sites, visits)
    }

    fn analyze(mut self) -> (Vec<SiteBound>, Visits, usize, Option<Coverage>) {
        let plan = self.plan;
        self.collect_writer_shapes();
        for (i, row) in plan
            .derives
            .iter()
            .enumerate()
            .filter(|(_, row)| row.owner.is_none())
        {
            self.read_derive(i, row);
        }
        self.render();
        self.requests();
        self.clocks();
        for (i, row) in plan
            .derives
            .iter()
            .enumerate()
            .filter(|(_, row)| row.owner.is_some())
        {
            self.read_derive(i, row);
        }
        for (i, _) in plan.actions.iter().enumerate() {
            let action = ActionsId(i as u32);
            self.visit_body(Kind::Action, action.0);
            let evaluation = self.read_action(action);
            self.sites
                .push((Site::Action(action), evaluation.steps, ONE));
        }
        for (i, row) in plan.mutations.iter().enumerate() {
            let value = self.opaque(Input::Mutation(MutationsId(i as u32)));
            self.record_write(row.slot, value);
        }
        for (i, row) in plan.slots.iter().enumerate() {
            let slot = SlotsId(i as u32);
            let scope = self.owner(row.owner);
            self.visit_body(Kind::State, slot.0);
            let output = self.evaluate(
                row.init,
                Scope {
                    frames: &scope.frames,
                    ..Scope::default()
                },
            );
            let entry = &self.slots[i];
            if plan.list_maximum(row.ty).is_none() {
                let initial = match entry.external {
                    Some(input) => self.graph.input(input),
                    None => output.value.size,
                };
                let size = self.graph.pair(Op::Maximum, initial, entry.writes);
                self.graph.link(entry.value.size, size, entry.value.input);
            }
            self.sites
                .push((Site::State(slot), output.steps, scope.instances));
        }
        let sources = self.graph.solve();
        self.graph.count(self.sites.len());
        let sites = self
            .sites
            .into_iter()
            .map(|(site, steps, instances)| SiteBound {
                site,
                steps: self.graph.bound(steps, &sources),
                instances: self.graph.bound(instances, &sources),
                assumptions: Assumptions::AdmittedValues,
                remedies: self.graph.remedies(steps),
                row_remedies: self.graph.remedies(instances),
            })
            .collect();
        let iteration_sites = self.iterations.map_or(0, |sites| sites.len());
        let coverage = self.visited.map(|visits| visits.finish(plan));
        (sites, self.graph.work, iteration_sites, coverage)
    }

    fn visit_body(&mut self, kind: Kind, id: u32) {
        self.visit_expression(kind, u64::from(id));
    }

    fn visit_expression(&mut self, kind: Kind, id: u64) {
        if let Some(visited) = &mut self.visited {
            visited.record(kind, id);
            self.graph.count(1);
        }
    }

    fn external_slot(plan: &Plan, id: SlotsId, row: &SlotsRow, panels: &[bool]) -> Option<Input> {
        if plan.router == Some(id) {
            Some(Input::Route)
        } else if plan.locale == Some(id) || plan.format == Some(id) {
            Some(Input::Locale(id))
        } else if !plan.snapshot_entry.is_empty()
            && matches!(
                plan.str(row.name),
                "snapshot_props" | "snapshot_state" | "snapshot_configuration"
            )
        {
            Some(Input::Snapshot(id))
        } else if row.persist {
            Some(Input::PersistedState(id))
        } else if row.late {
            Some(Input::LateState(id))
        } else if row.owner.is_none_or(|owner| panels[owner.0 as usize]) {
            Some(Input::CarriedState(id))
        } else {
            None
        }
    }

    fn read_action(&mut self, action: ActionsId) -> Evaluation {
        self.evaluate(
            self.plan.action(action).body,
            Scope {
                action: Some(action),
                ..Scope::default()
            },
        )
    }

    fn collect_writer_shapes(&mut self) {
        let plan = self.plan;
        // Read scoped writers before exposing any slot shape. Their own
        // reads see typed unknowns, so a writer cannot use its result as
        // evidence for what its next invocation receives.
        self.collecting_writer_shapes = true;
        for (i, row) in plan.actions.iter().enumerate() {
            self.graph.count(1);
            if row.writes.iter().any(|id| {
                self.graph.count(1);
                self.slots[plan.write(id).slot.0 as usize]
                    .external
                    .is_none()
            }) {
                self.read_action(ActionsId(i as u32));
            }
        }
        for row in plan.mutations.iter() {
            self.graph.count(1);
            if self.slots[row.slot.0 as usize].external.is_none() {
                let value = self.opaque(Input::Slot(row.slot));
                self.record_write(row.slot, value);
            }
        }
        self.collecting_writer_shapes = false;
        self.graph.count(self.code_cache.len());
        self.code_cache.clear();
    }

    fn prepare_owned_slots(&mut self, region: RegionsId, frames: &[Frame]) {
        let owned = std::mem::take(&mut self.owned_slots[region.0 as usize]);
        for id in owned {
            self.graph.count(1);
            let i = id.0 as usize;
            let init = self
                .evaluate(
                    self.plan.slot(id).init,
                    Scope {
                        frames,
                        ..Scope::default()
                    },
                )
                .value;
            let shape = match self.slots[i].writer_shape {
                Some(written) => self.join(init, written),
                None => init,
            };
            self.slots[i].value = Value {
                size: self.slots[i].value.size,
                input: prefer(shape.input, self.slots[i].value.input),
                ..shape
            };
        }
    }

    fn read_derive(&mut self, i: usize, row: &DerivesRow) {
        let id = DerivesId(i as u32);
        self.visit_body(Kind::Derive, id.0);
        let scope = self.owner(row.owner);
        let evaluation = if let Some((def, prop)) = self.plan.component_prop(id.0) {
            let mut joined: Option<Evaluation> = None;
            for (ui, u) in self
                .plan
                .component_uses
                .iter()
                .enumerate()
                .filter(|(_, u)| u.def == def)
            {
                let uid = exact_plan::ComponentUsesId(ui as u32);
                let arg = exact_plan::ArgsId(u.args.start + prop);
                self.visit_body(Kind::Argument, arg.0);
                let u_parent = self.view.component_use_parent(uid);
                let u_arm = self.view.component_use_arm(uid);
                let s = u_parent
                    .map(|n| self.scopes[n.0 as usize].as_ref().unwrap().clone())
                    .unwrap_or_else(|| self.owner(u_arm));
                let eval = self.evaluate(
                    self.plan.arg(arg).expr,
                    Scope {
                        frames: &s.frames,
                        ..Scope::default()
                    },
                );
                joined = Some(match joined {
                    None => eval,
                    Some(p) => Evaluation {
                        value: self.join(p.value, eval.value),
                        steps: self.graph.pair(Op::Maximum, p.steps, eval.steps),
                    },
                });
            }
            joined.unwrap_or_else(|| self.evaluate(row.body, Scope::default()))
        } else {
            self.evaluate(
                row.body,
                Scope {
                    frames: &scope.frames,
                    ..Scope::default()
                },
            )
        };
        let placeholder = &mut self.derives[i];
        if row.owner.is_none() {
            placeholder.value = Value {
                size: placeholder.value.size,
                ..evaluation.value
            };
        }
        self.graph.link(
            placeholder.value.size,
            evaluation.value.size,
            evaluation.value.input,
        );
        self.graph
            .link(placeholder.steps, evaluation.steps, Input::PlanValue);
        self.sites
            .push((Site::Derive(id), evaluation.steps, scope.instances));
    }

    fn empty_scope() -> RenderScope {
        RenderScope {
            frames: Vec::new(),
            instances: ONE,
        }
    }

    fn owner(&mut self, arm: Option<ArmsId>) -> RenderScope {
        let Some(arm) = arm else {
            return Self::empty_scope();
        };
        let i = self.plan.nodes.len() + self.plan.arm(arm).region.0 as usize;
        let scope = self.scopes[i]
            .as_ref()
            .expect("render scopes are prepared before their owner");
        self.graph.count(scope.frames.len());
        scope.clone()
    }

    /// A compiled body's root scope: no frames, and the sum of its uses' instances.
    fn uses_scope(&mut self, region: RegionsId) -> RenderScope {
        let mut scope = Self::empty_scope();
        scope.instances = ZERO;
        let def =
            (self.plan.component_defs.iter()).position(|d| self.plan.arm(d.arm).region == region);
        for (ui, u) in self.plan.component_uses.iter().enumerate() {
            if Some(u.def.0 as usize) != def {
                continue;
            }
            let uid = exact_plan::ComponentUsesId(ui as u32);
            let site = match (
                self.view.component_use_parent(uid),
                self.view.component_use_arm(uid),
            ) {
                (Some(node), _) => Some(node.0 as usize),
                (None, Some(arm)) => {
                    Some(self.plan.nodes.len() + self.plan.arm(arm).region.0 as usize)
                }
                (None, None) => None,
            };
            self.graph.count(1);
            let at = site
                .and_then(|s| self.scopes[s].as_ref())
                .map_or(ONE, |s| s.instances);
            scope.instances = self.graph.pair(Op::Sum, scope.instances, at);
        }
        scope
    }

    fn render(&mut self) {
        let plan = self.plan;
        let first_region = plan.nodes.len();
        let mut looks = vec![Vec::new(); first_region];
        for look in plan.looks.iter() {
            self.graph.count(1);
            looks[look.node.0 as usize].push(look.bindings);
        }
        let parent_of = |view: &exact_plan::PlanView, site: usize| {
            let (node, arm) = if site < first_region {
                let nid = NodesId(site as u32);
                (view.node_parent(nid), view.node_arm(nid))
            } else {
                let rid = RegionsId((site - first_region) as u32);
                (view.region_parent(rid), view.region_arm(rid))
            };
            node.map(|id| id.0 as usize)
                .or_else(|| arm.map(|id| first_region + plan.arm(id).region.0 as usize))
        };
        // A compiled component's body renders once per use: its synthetic region's
        // scope counts every use's instances, so it waits until they are known.
        let body = |site: usize| {
            (site.checked_sub(first_region))
                .is_some_and(|r| plan.is_component_region(RegionsId(r as u32)))
        };
        let (mut pending, sites) = (Vec::new(), self.scopes.len());
        for (deferred, start) in [false, true]
            .into_iter()
            .flat_map(|d| (0..sites).map(move |s| (d, s)))
        {
            self.graph.count(1);
            let mut at = Some(start);
            while let Some(id) = at.filter(|&id| self.scopes[id].is_none()) {
                self.graph.count(1);
                pending.push(id);
                at = parent_of(&self.view, id);
            }
            if !deferred && at.is_none() && pending.last().is_some_and(|&top| body(top)) {
                pending.clear();
                continue;
            }
            while let Some(id) = pending.pop() {
                self.graph.count(1);
                let mut scope = match parent_of(&self.view, id) {
                    Some(parent) => {
                        let parent = self.scopes[parent]
                            .as_ref()
                            .expect("validated render ancestry");
                        self.graph.count(parent.frames.len());
                        parent.clone()
                    }
                    None if body(id) => self.uses_scope(RegionsId((id - first_region) as u32)),
                    None => Self::empty_scope(),
                };
                if id < first_region {
                    let node = NodesId(id as u32);
                    let row = plan.node(node);
                    let frames = &scope.frames;
                    let mut steps = self.bindings(row.bindings, frames);
                    for &range in &looks[id] {
                        let cost = self.bindings(range, frames);
                        steps = self.graph.pair(Op::Maximum, steps, cost);
                    }
                    if let Some(surface) = row.surface {
                        for arg in plan.surface(surface).args.iter() {
                            self.visit_body(Kind::SurfaceArgument, arg.0);
                            let cost = self.evaluate(
                                plan.surface_arg(arg).expr,
                                Scope {
                                    frames,
                                    ..Scope::default()
                                },
                            );
                            steps = self.graph.pair(Op::Maximum, steps, cost.steps);
                        }
                    }
                    let instances = scope.instances;
                    for id in row.handlers.iter() {
                        self.visit_body(Kind::Handler, id.0);
                        let handler = plan.handler(id);
                        let scope = Scope {
                            frames,
                            ..Scope::default()
                        };
                        let steps = self.argument_steps(handler.args.iter(), scope);
                        self.sites.push((Site::Handler(node, id), steps, instances));
                    }
                    self.sites
                        .push((Site::RenderNode(node), steps, scope.instances));
                } else {
                    let region = RegionsId((id - first_region) as u32);
                    let row = plan.region(region);
                    self.visit_body(Kind::Region, region.0);
                    let subject = self.evaluate(
                        row.subject,
                        Scope {
                            frames: &scope.frames,
                            ..Scope::default()
                        },
                    );
                    let source = prefer(subject.value.input, Input::Row(Some(region)));
                    let fallback = self.opaque(source);
                    let mut steps = subject.steps;
                    let mut frame = Frame {
                        region,
                        item: fallback,
                        index: fallback,
                        bound: fallback,
                    };
                    match row.kind {
                        RegionKind::Each | RegionKind::CollectionEach => {
                            let mut len = subject.value.size;
                            self.graph.count(7);
                            if let Some(limit) = code::guarded_length(
                                plan,
                                &self.view,
                                self.view.region_arm(region),
                                row.subject,
                            ) {
                                let cap = self.graph.number(limit);
                                len = self.graph.pair(Op::Minimum, len, cap);
                            }
                            frame.item = self.element(subject.value);
                            frame.index = Value::measured(len, Form::Nonnegative, source);
                            let rows = self.graph.rows(len);
                            scope.instances = self.graph.pair(Op::Product, scope.instances, rows);
                        }
                        RegionKind::Match => frame.bound = self.element(subject.value),
                        RegionKind::When | RegionKind::WithContext => {}
                    }
                    scope.frames.push(frame);
                    self.prepare_owned_slots(region, &scope.frames);
                    if row.kind == RegionKind::Each {
                        self.visit_body(Kind::Key, region.0);
                        let key = self.evaluate(
                            row.key,
                            Scope {
                                frames: &scope.frames,
                                ..Scope::default()
                            },
                        );
                        steps = self.graph.pair(Op::Maximum, steps, key.steps);
                    }
                    self.sites
                        .push((Site::RenderRegion(region), steps, scope.instances));
                }
                self.scopes[id] = Some(scope);
            }
        }
    }

    fn clocks(&mut self) {
        let plan = self.plan;
        for (i, row) in plan.timers.iter().enumerate() {
            let steps = self.clock_steps(Kind::Timer, i, [row.gate, row.key]);
            self.sites
                .push((Site::Timer(TimersId(i as u32)), steps, ONE));
        }
        for (i, row) in plan.sequences.iter().enumerate() {
            let codes = [
                row.gate,
                row.key,
                row.tracks,
                row.bpm,
                row.from,
                row.count_in,
                row.clock,
                row.clock_out,
            ];
            let steps = self.clock_steps(Kind::Sequence, i, codes);
            self.sites
                .push((Site::Sequence(SequencesId(i as u32)), steps, ONE));
        }
        for (i, row) in plan.route_guards.iter().enumerate() {
            let _ = self.clock_steps(Kind::RouteGuard, i, [row.predicate]);
        }
        for (i, row) in plan.component_event_bindings.iter().enumerate() {
            let _ = self.clock_steps(Kind::EventGuard, i, [row.guard_expr]);
        }
        for (i, row) in plan.mutation_policies.iter().enumerate() {
            let _ = self.clock_steps(Kind::MutationPolicyKey, i, [row.key]);
        }
    }

    fn clock_steps<const N: usize>(
        &mut self,
        kind: Kind,
        row: usize,
        codes: [exact_plan::Code; N],
    ) -> Quantity {
        let mut steps = ZERO;
        for (i, code) in codes.into_iter().enumerate() {
            self.visit_expression(kind, (row as u64) * 16 + (i as u64));
            self.graph.count(1);
            let evaluation = self.evaluate(code, Scope::default());
            steps = self.graph.pair(Op::Maximum, steps, evaluation.steps);
        }
        steps
    }

    fn argument_steps(
        &mut self,
        args: impl Iterator<Item = exact_plan::ArgsId>,
        scope: Scope<'_>,
    ) -> Quantity {
        let mut steps = ZERO;
        for id in args {
            self.visit_body(Kind::Argument, id.0);
            self.graph.count(1);
            let evaluation = self.evaluate(self.plan.arg(id).expr, scope);
            steps = self.graph.pair(Op::Maximum, steps, evaluation.steps);
        }
        steps
    }

    fn requests(&mut self) {
        let plan = self.plan;
        for (i, row) in plan.resources.iter().enumerate() {
            let id = ResourcesId(i as u32);
            self.visit_body(Kind::Resource, id.0);
            let mut scope = Scope::default();
            let mut steps = ZERO;
            let mut instances = ONE;
            if let Some((subject, key)) = plan.resource_each(row) {
                for arg in row.each.iter().take(2) {
                    self.visit_body(Kind::Argument, arg.0);
                }
                let subject = self.evaluate(subject, scope);
                instances = subject.value.size;
                scope.member = Some((id, self.element(subject.value)));
                let key = self.evaluate(key, scope);
                steps = self.graph.pair(Op::Maximum, subject.steps, key.steps);
                // The runner gathers one value per member position, including
                // repeated keys. A reply changes the item, not that count.
                self.graph
                    .link(self.resources[i].size, instances, Input::Reply(id));
            }
            let args = self.argument_steps(row.args.iter().chain(row.gate.iter()), scope);
            steps = self.graph.pair(Op::Maximum, steps, args);
            self.sites.push((Site::Resource(id), steps, instances));
        }
    }

    fn bindings(&mut self, range: BindingsRange, frames: &[Frame]) -> Quantity {
        if !self.render_bindings {
            return ZERO;
        }
        let mut steps = ZERO;
        for binding in range.iter() {
            self.visit_body(Kind::Binding, binding.0);
            self.graph.count(1);
            let evaluation = self.evaluate(
                self.plan.binding(binding).expr,
                Scope {
                    frames,
                    ..Scope::default()
                },
            );
            steps = self.graph.pair(Op::Maximum, steps, evaluation.steps);
        }
        steps
    }

    fn callback_steps(&mut self, length: Quantity, per_item: Quantity) -> Quantity {
        let op = Op::Product;
        #[cfg(test)]
        let op = if matches!(self.seed, tests::Seed::AddCallback) {
            Op::Sum
        } else {
            op
        };
        self.graph.pair(op, length, per_item)
    }

    fn record_write(&mut self, slot: SlotsId, value: Value) {
        let i = slot.0 as usize;
        if self.plan.list_maximum(self.plan.slot(slot).ty).is_some() {
            return;
        }
        if self.collecting_writer_shapes {
            if self.slots[i].external.is_none() {
                self.slots[i].writer_shape = Some(match self.slots[i].writer_shape {
                    Some(written) => self.join(written, value),
                    None => value,
                });
            }
            return;
        }
        let row = &mut self.slots[i];
        // A map or filter over the same slot has its incoming length as
        // its upper bound. That writer cannot raise the invariant.
        if value.size != row.value.size {
            row.writes = self.graph.pair(Op::Maximum, row.writes, value.size);
        }
    }

    fn slot(&self, slot: SlotsId) -> Value {
        self.slots[slot.0 as usize].value
    }

    fn resource(&mut self, resource: ResourcesId) -> Value {
        let value = self.resources[resource.0 as usize];
        #[cfg(test)]
        if matches!(self.seed, tests::Seed::BoundReply) {
            return Value { size: ONE, ..value };
        }
        value
    }

    fn parameter(&mut self, action: Option<ActionsId>, index: u16) -> Value {
        let Some(action) = action else {
            return self.opaque(Input::PlanValue);
        };
        let ty = self
            .plan
            .action(action)
            .params
            .iter()
            .nth(usize::from(index))
            .map(|param| self.plan.param(param).ty);
        self.unknown(
            ty.map_or(Form::Unknown, Form::Typed),
            Input::Parameter(action, index),
        )
    }

    fn unknown(&mut self, form: Form, input: Input) -> Value {
        let size = match form {
            Form::Typed(ty) => self.plan.list_maximum(ty),
            _ => None,
        };
        let size = match size {
            Some(maximum) => self.graph.number(u64::from(maximum.get())),
            None => self.graph.input(input),
        };
        Value::measured(size, form, input)
    }

    fn opaque(&mut self, input: Input) -> Value {
        self.unknown(Form::Unknown, input)
    }

    fn other(&self) -> Value {
        Value::measured(ZERO, Form::Other, Input::PlanValue)
    }

    fn number(&mut self, value: f64) -> Value {
        let size = self.graph.number(value.ceil().max(0.0) as u64);
        Value {
            literal: Literal::Number(value),
            ..Value::measured(size, Form::Number, Input::PlanValue)
        }
    }

    fn text(&mut self, id: StrId) -> Value {
        let size = *self.text_sizes.entry(id).or_insert_with(|| {
            let text = self.plan.str(id);
            self.graph.count(text.len());
            self.graph.number(text.encode_utf16().count() as u64)
        });
        Value {
            literal: Literal::Text(id),
            ..Value::measured(size, Form::Text, Input::PlanValue)
        }
    }

    fn save(&mut self, value: Value) -> usize {
        self.graph.count(1);
        let i = self.values.len();
        self.values.push(value);
        i
    }

    fn list(&mut self, size: Quantity, value: Value, input: Input) -> Value {
        Value::measured(size, Form::List(self.save(value)), input)
    }

    fn option(&mut self, value: Value) -> Value {
        Value::measured(value.size, Form::Option(self.save(value)), value.input)
    }

    fn record(&mut self, fields: Vec<Value>) -> Value {
        let offset = self.values.len();
        let len = fields.len();
        self.graph.count(len);
        let input = fields
            .iter()
            .fold(Input::PlanValue, |a, v| prefer(a, v.input));
        self.values.extend(fields);
        self.unknown(Form::Record(offset, len), input)
    }

    fn project(&mut self, value: Value, form: Form) -> Value {
        if let Form::Typed(ty) = form {
            if let Some(maximum) = self.plan.list_maximum(ty) {
                return Value::measured(
                    self.graph.number(u64::from(maximum.get())),
                    form,
                    value.input,
                );
            }
        }
        Value::measured(
            self.graph.project(value.size, value.input),
            form,
            value.input,
        )
    }

    fn field(&mut self, value: Value, index: usize) -> Value {
        match value.form {
            Form::Record(offset, len) if index < len => self.values[offset + index],
            Form::Typed(ty) => {
                let fields = self.plan.type_(ty).fields;
                let ty = fields.iter().nth(index).map(|id| self.plan.field(id).ty);
                self.project(value, ty.map_or(Form::Unknown, Form::Typed))
            }
            _ => self.project(value, Form::Unknown),
        }
    }

    fn element(&mut self, value: Value) -> Value {
        match value.form {
            Form::List(i) | Form::Option(i) => self.values[i],
            Form::Typed(ty) => {
                let ty = self.plan.type_(ty).elem;
                self.project(value, ty.map_or(Form::Unknown, Form::Typed))
            }
            _ => self.project(value, Form::Unknown),
        }
    }

    fn join(&mut self, a: Value, b: Value) -> Value {
        self.join_shape(a, b, &mut 64)
    }

    fn join_shape(&mut self, a: Value, b: Value, remaining: &mut usize) -> Value {
        self.graph.count(1);
        if a.form == Form::EmptyItem {
            return b;
        }
        if b.form == Form::EmptyItem {
            return a;
        }
        let form = if a.nonnegative() && b.nonnegative() {
            Form::Nonnegative
        } else if a.form == b.form {
            a.form
        } else {
            match (a.form, b.form) {
                (Form::List(x), Form::List(y)) if *remaining > 0 => {
                    *remaining -= 1;
                    let item = self.join_shape(self.values[x], self.values[y], remaining);
                    Form::List(self.save(item))
                }
                (Form::Record(x, n), Form::Record(y, m)) if n == m && n <= *remaining => {
                    *remaining -= n;
                    let fields = (0..n)
                        .map(|i| self.join_shape(self.values[x + i], self.values[y + i], remaining))
                        .collect();
                    self.record(fields).form
                }
                _ if self.kind(a) == self.kind(b) => match self.kind(a) {
                    Some(TypeKind::String) => Form::Text,
                    Some(TypeKind::Number) => Form::Number,
                    _ => Form::Unknown,
                },
                _ => Form::Unknown,
            }
        };
        let size = self.graph.pair(Op::Maximum, a.size, b.size);
        let input = prefer(a.input, b.input);
        let literal = if a.literal == b.literal {
            a.literal
        } else {
            Literal::Other
        };
        Value {
            size,
            form,
            input,
            literal,
        }
    }

    fn kind(&self, value: Value) -> Option<TypeKind> {
        match value.form {
            Form::Typed(ty) => Some(self.plan.type_(ty).kind),
            Form::Number | Form::Nonnegative => Some(TypeKind::Number),
            Form::Text => Some(TypeKind::String),
            _ => None,
        }
    }
}
