//! The graph selects one of two typed value locations per root slot. New
//! payloads travel with the turn until its graph and scene have committed.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::{support, translate};
use exact_core::demand::bindings::{Binding, Bindings, Candidate, Source};
use exact_core::keyed::instances::{Context, Instances, LocalWrites};
use exact_core::scene_names::RegionPosition;

use alloc::collections::{BTreeMap, BTreeSet};
use exact_core::{
    demand::{CellId, Expr, RootKind},
    layout_seam::Constraints,
    vm::{text_opcode_table, PlanLoader, VmBudget},
    CoreFault, CoreSession, CoreVerdict, SlotId, Turn,
};
use exact_core_eval::{check_value, ReadSite, Scope, Step, Trap};
use exact_core_regions::mounted::{EventError, Sites};
use exact_plan::{ActionsId, DerivesId, EventKind, Opcode, Plan, SlotsId, Value};
use support::Field;

mod list;
pub use list::WindowFeedback;
pub(crate) use list::Windows;
mod mount;
mod selection;
pub use selection::{direct, needs_session};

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
    links: crate::RegionLinks,
    live: Instances<Value>,
    position: RegionPosition,
    program: Box<dyn core::any::Any>,
    reads: BTreeSet<usize>,
    /// The kept occurrences, when the region is the root's only content, behind the link
    /// that keeps them.
    rows: Option<(crate::KeptLinks, Box<dyn core::any::Any>)>,
    positions: bool,
}
/// A turn's change to the mounted region, installed when the turn commits.
enum RegionChange {
    Whole {
        reads: BTreeSet<usize>,
        live: Instances<Value>,
        rows: Option<(crate::KeptLinks, Box<dyn core::any::Any>)>,
    },
    Rows(Box<dyn core::any::Any>),
    WithWindows(Box<dyn core::any::Any>),
}
#[derive(Default)]
struct State {
    #[cfg(test)]
    evaluations: usize,
    data: Option<Box<dyn exact_core_data::Book>>,
    order_members: bool,
    schedule: bool,
    mutation_start: usize,
    region: Option<MountedRegion>,
    /// Opt-in multi-region anchor map (`parent SlotId -> SubArenaId`) for inline `<widget>`
    /// and `<remote>` regions (`LLP 1210.000` D2.1). Empty when unused (`P9`).
    anchored_sub_arenas: BTreeMap<SlotId, u32>,
    routes: Option<exact_core_eval::routes::Routes>,
    /// The route link, for its checks of a written router value; present with `routes`.
    router: Option<crate::RouteLinks>,
    /// The evaluator the product linked; boot refuses a stateful plan without one.
    run: Option<crate::RunLink>,
    theme: Option<crate::ThemeLink>,
    /// The carried columns' link, in a product whose plan sets a carried property.
    columns: Option<&'static crate::ColumnLink>,
    now_ms: f64,
    settled_ms: f64,
    change_key: Option<f64>,
    graph: Bindings<Value, Vec<Step>, Destination>,
    derives: Vec<Option<Derived>>,
    executable: BTreeMap<u32, alloc::rc::Rc<[Step]>>,
    actions: Vec<Vec<Step>>,
    route_guards: Vec<guards::RouteGuardSpec>,
    settled_guard_resources: BTreeSet<usize>,
    open_modals: Vec<String>,
    commands: Vec<(String, Vec<Value>)>,
    validate_dialog_commands: bool,
    last_turn_reset: bool,
    timers: Vec<timers::TimerSlot>,
    split_geometry: Option<exact_core_eval::routes::ViewportGeometry>,
    split_saved_styles: BTreeMap<SlotId, [Option<exact_core::style_ir::StyleOperand>; 6]>,
    live_times: Option<Box<crate::live_time::LiveTimes>>,
    collection_port: Option<alloc::rc::Rc<core::cell::RefCell<dyn hooks::CollectionPort>>>,
    #[cfg(not(exact_core_no_std))]
    action_hook: Option<alloc::rc::Rc<core::cell::RefCell<dyn hooks::ActionHook>>>,
    pending_reconcile: Option<Box<hooks::PendingReconcile>>,
    next_collection_turn: u64,
    next_reconcile_cap: u64,
    pending_direct_slots: Vec<(SlotsId, Value)>,
    /// Unrelated transport completions held losslessly while a `ReconcileBarrier` is active,
    /// drained FIFO only when BOTH the barrier is clear AND their owning frame is `MountedVisible`
    /// (`LLP 1229.002` D5.3).
    held_barrier_completions: Vec<hooks::HeldBarrierCompletion>,
    /// Product-linked PIC component frame arena (`None` on root-only plans; `0` symbols linked under P9).
    frames: Option<(crate::FrameLinks, Box<dyn core::any::Any>)>,
    #[cfg(not(exact_core_no_std))]
    geometry_frames: BTreeMap<String, [f64; 4]>,
    #[cfg(not(exact_core_no_std))]
    running_action: core::cell::Cell<Option<u32>>,
    #[cfg(not(exact_core_no_std))]
    last_write_pcs: core::cell::RefCell<Vec<(SlotsId, u64)>>,
    /// Opt-in Slate v1 async state machine (`None` when plan uses no Slate side tables or phase opcodes; `P9`).
    slate: Option<Box<slate_runtime::SlateState>>,
}
impl State {
    fn columns<const SELECT: u32>(&self) -> Option<&'static crate::ColumnLink> {
        if SELECT & crate::CARRIED != 0 {
            self.columns
        } else {
            None
        }
    }
}

/// Only the stateful mount installs a state and its destructor. A static session
/// carries no concrete state through its own destruction or through a reader.
#[derive(Default)]
struct MountedState<const SELECT: u32>(Option<Box<dyn core::any::Any>>);

impl<const SELECT: u32> MountedState<SELECT> {
    fn as_ref(&self) -> Option<&State> {
        if SELECT & crate::STATEFUL == 0 {
            return None;
        }
        self.0.as_deref()?.downcast_ref()
    }
    fn as_mut(&mut self) -> Option<&mut State> {
        if SELECT & crate::STATEFUL == 0 {
            return None;
        }
        self.0.as_deref_mut()?.downcast_mut()
    }
}

pub struct Session<const DATA: bool = true, const SELECT: u32 = { u32::MAX }> {
    core: CoreSession,
    styles: Option<Box<dyn crate::baked::Operands>>,
    /// Shared with whoever else holds it: the session borrows nothing from its caller.
    plan: crate::PlanRef,
    state: MountedState<SELECT>,
    mounted: Sites,
    journal: Vec<String>,
    now_ms: f64,
}

pub type ActionError = exact_core::vm::action::ActionFault<ActionsId, EventError, Trap>;

mod actions;
mod columns;
mod data;
mod guards;
pub mod hooks;
mod image;
pub use guards::TabGuardVerdict;
use image::Image;
pub(crate) mod rows;
pub(crate) mod scheduled;
mod session;
mod settlement;
mod slate_runtime;
mod splits;
mod timers;
mod turns;

impl MountedRegion {
    fn windows(&self) -> Option<&Windows> {
        Some(
            &self
                .program
                .downcast_ref::<list::forest::Payload>()?
                .windows,
        )
    }

    fn program<const SELECT: u32>(&self) -> &dyn core::any::Any {
        if const { SELECT & crate::WINDOWS != 0 } {
            if let Some(payload) = self.program.downcast_ref::<list::forest::Payload>() {
                return payload.program.as_ref();
            }
        }
        self.program.as_ref()
    }

    /// Render every occurrence: one at a time when the region is the root's only keyed
    /// content, so that each is kept, and through the whole render otherwise.
    fn whole<const DATA: bool, const SELECT: u32>(
        &self,
        p: &Plan,
        program: Option<&rows::Program<'_>>,
        theme: Option<crate::ThemeLink>,
        image: &mut Image<'_, DATA>,
        locals: &LocalWrites<Value>,
        hook: &mut exact_core_regions::template::Hook<'_>,
    ) -> Result<
        (
            Vec<exact_core::keyed::tree::Node<Value>>,
            Instances<Value>,
            Option<(crate::KeptLinks, Box<dyn core::any::Any>)>,
        ),
        Trap,
    > {
        let keyed = program
            .filter(|_| self.rows.is_some())
            .and_then(|k| Some((k, (k.links.rows)(k.program)?)));
        match keyed {
            Some((program, region)) => {
                let mut live = Instances::default();
                let (nodes, rows) = (program.links.fns.whole)(
                    program, p, region, image, &self.live, locals, &mut live,
                )?;
                Ok((nodes, live, Some((program.links, rows))))
            }
            None => {
                let (mut nodes, live) = (self.links.render)(
                    self.program::<SELECT>(),
                    p,
                    image,
                    &self.live,
                    locals,
                    hook,
                )?;
                if let Some(theme) = theme {
                    (theme.rows)(p, &mut nodes);
                }
                Ok((nodes, live, None))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_whole<const DATA: bool, const SELECT: u32>(
        &self,
        plan: &Plan,
        program: Option<&rows::Program<'_>>,
        theme: Option<crate::ThemeLink>,
        image: &mut Image<'_, DATA>,
        writes: &LocalWrites<Value>,
        turn: &mut Turn<'_>,
        sites: Option<&core::cell::RefCell<list::forest::Sites<'_>>>,
        publish: &crate::Repeated<'_>,
    ) -> Result<(RegionChange, usize), rows::Failure> {
        use exact_core_regions::template::Sole;
        let sites = if const { SELECT & crate::WINDOWS != 0 } {
            sites
        } else {
            None
        };
        let (nodes, mut live, kept) = {
            let mut sites = sites
                .filter(|_| self.rows.is_none())
                .map(|sites| sites.borrow_mut());
            let mut hook = sites.as_deref_mut().map(|sites| sites as &mut dyn Sole);
            self.whole::<DATA, SELECT>(plan, program, theme, image, writes, &mut hook)?
        };
        turn.table_work().count(|count| {
            count.rows_rendered += nodes.len() as u64;
            count.bindings_run += rendered_fields(&nodes);
        });
        #[cfg(test)]
        let rendered = work_tests::subtree_size(&nodes);
        #[cfg(not(test))]
        let rendered = 0;
        if let Some(sites) = sites {
            sites
                .borrow_mut()
                .place(turn, self.position.parent, nodes, &self.live, &mut live)?;
        } else {
            (self.links.reconcile)(
                turn,
                self.position.parent,
                nodes,
                &self.live,
                &mut live,
                publish,
            )?;
        }
        let rows = kept.map(|(links, mut rows)| {
            (links.fns.placed)(rows.as_mut(), turn, self.position.parent);
            (links, rows)
        });
        Ok((
            RegionChange::Whole {
                reads: core::mem::take(&mut image.reads),
                live,
                rows,
            },
            rendered,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_windows<const DATA: bool, const SELECT: u32>(
        &self,
        plan: &Plan,
        base: rows::Program<'_>,
        image: &mut Image<'_, DATA>,
        writes: &LocalWrites<Value>,
        turn: &mut Turn<'_>,
        sites: core::cell::RefCell<list::forest::Sites<'_>>,
        change: &mut Option<RegionChange>,
        mut whole: bool,
    ) -> Result<(list::forest::Changes, usize), rows::Failure> {
        let mut asked = writes.clone();
        let mut rendered = 0;
        loop {
            let mut ready = sites
                .borrow_mut()
                .ready(whole, plan, turn, image, change.as_ref())?;
            ready.openings.retain(|site, _| !asked.contains_key(site));
            if ready.openings.is_empty() {
                return Ok((sites.into_inner().stage_ready(ready, turn)?, rendered));
            }
            asked.append(&mut ready.openings);
            sites.borrow_mut().preserve(ready);
            let program = rows::Program {
                hook: Some(&sites),
                ..base
            };
            let (outer, count) = self.render_whole::<DATA, SELECT>(
                plan,
                Some(&program),
                program.theme,
                image,
                &asked,
                turn,
                Some(&sites),
                program.publish,
            )?;
            *change = Some(outer);
            rendered += count;
            whole = true;
        }
    }

    fn install_region(&mut self, change: RegionChange) {
        match change {
            RegionChange::Whole { reads, live, rows } => {
                self.reads = reads;
                self.live = live;
                self.rows = rows;
            }
            RegionChange::Rows(patch) => {
                let (kept, rows) = self.rows.as_mut().expect("kept region");
                (kept.fns.install)(rows.as_mut(), patch, &mut self.live);
            }
            RegionChange::WithWindows(_) => unreachable!("outer region change"),
        }
    }
}

struct PreparedEffects {
    commands: Vec<(String, Vec<Value>)>,
    timer_updates: Vec<timers::TimerUpdate>,
    live_times: Option<Box<crate::live_time::LiveTimes>>,
    slate: Option<slate_runtime::SlateCandidate>,
}
struct Prepared {
    candidate: Candidate<Value>,
    region_reads: Option<RegionChange>,
    names: exact_core::scene_names::Names,
    #[cfg_attr(not(test), allow(dead_code))]
    runs: usize,
    lines: Vec<String>,
    work: Option<Box<dyn core::any::Any>>,
    effects: Option<Box<PreparedEffects>>,
}

#[derive(Default, Clone)]
struct ActionIntents {
    writes: Vec<(SlotsId, Value)>,
    journal: Vec<String>,
    refresh: BTreeSet<usize>,
    sends: Vec<exact_core_data::Send>,
    commands: Vec<(String, Vec<Value>)>,
    head: Option<usize>,
    did_reset: bool,
    non_interactive: bool,
    slate_send_faulted: Option<(usize, bool)>,
    slate_load_faulted: Option<(usize, bool)>,
    slate_bump_send: Option<usize>,
}
fn install<const DATA: bool, const SELECT: u32>(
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
    let (commands, timer_updates, live_times, slate_cand) = match prepared.effects {
        Some(effects) => (
            effects.commands,
            effects.timer_updates,
            effects.live_times,
            effects.slate,
        ),
        None => (Vec::new(), Vec::new(), None, None),
    };
    for (name, args) in commands {
        if name == "showModal" {
            if let Some(id) = args.first().and_then(Value::as_str) {
                state.open_modals.retain(|existing| existing != id);
                state.open_modals.push(id.to_owned());
            }
        } else if name == "close" {
            if let Some(id) = args.first().and_then(Value::as_str) {
                state.open_modals.retain(|existing| existing != id);
            }
        }
        state.commands.push((name, args));
    }
    prepared.candidate.install(&mut state.graph);
    if const { SELECT & crate::TIMERS != 0 } && !timer_updates.is_empty() {
        timers::apply(&mut state.timers, timer_updates);
    }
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
    let mut region_reads = prepared.region_reads;
    if const { SELECT & crate::WINDOWS != 0 } {
        if let Some(RegionChange::WithWindows(change)) = region_reads {
            let (outer, change) = *change
                .downcast::<(Option<RegionChange>, list::forest::Changes)>()
                .expect("window changes");
            let payload = state
                .region
                .as_mut()
                .unwrap()
                .program
                .downcast_mut::<list::forest::Payload>()
                .expect("mounted windows");
            change.install(&mut payload.windows);
            region_reads = outer;
        }
    }
    if let Some(change) = region_reads {
        state
            .region
            .as_mut()
            .expect("mounted region")
            .install_region(change);
    }
    if let Some(live_times) = live_times {
        state.live_times = Some(live_times);
    }
    if let (Some(cand), Some(slate)) = (slate_cand, state.slate.as_deref_mut()) {
        cand.install(slate);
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
pub fn boot_selected(
    p: impl crate::IntoPlan,
    id: impl Into<exact_core::layout_seam::SessionInputs>,
    space: Constraints,
    location: &str,
    now_ms: f64,
    links: crate::Links,
) -> Result<Session, String> {
    boot_product::<true>(p, id, space, location, now_ms, links)
}

/// Boot a product with data selected from the presence of its emitted source link.
pub fn boot_product<const DATA: bool>(
    p: impl crate::IntoPlan,
    id: impl Into<exact_core::layout_seam::SessionInputs>,
    space: Constraints,
    location: &str,
    now_ms: f64,
    links: crate::Links,
) -> Result<Session<DATA>, String> {
    boot_linked::<DATA, { u32::MAX }>(p, id, space, location, now_ms, links)
}

pub fn boot_linked<const DATA: bool, const SELECT: u32>(
    p: impl crate::IntoPlan,
    id: impl Into<exact_core::layout_seam::SessionInputs>,
    space: Constraints,
    location: &str,
    now_ms: f64,
    links: crate::Links,
) -> Result<Session<DATA, SELECT>, String> {
    launchable(now_ms, links)?;
    Admitted::<DATA, SELECT>::new(p, links)?.boot(id, space, location, now_ms)
}

fn launchable(now_ms: f64, links: crate::Links) -> Result<(), String> {
    if !(0. ..=MAX_CLOCK).contains(&now_ms) {
        return Err("launch clock must fit the exact nonnegative millisecond range".into());
    }
    if links.style_column.is_none() {
        return Err("supply the host metric column before boot".into());
    }
    Ok(())
}

/// A plan these links admitted under this selection, with the constructs admission
/// counted. It boots that plan alone, under those links: admission is a function of the
/// plan, the links and the selection, so a product that admitted its plan when it was
/// built boots without inspecting it again, and no count is paired with another plan.
/// The plan is shared by reference count with each session it boots.
pub struct Admitted<const DATA: bool, const SELECT: u32> {
    plan: crate::PlanRef,
    links: crate::Links,
    used: crate::Counts,
}

impl<const DATA: bool, const SELECT: u32> Admitted<DATA, SELECT> {
    /// Admit `p` under `links`, refusing a construct the links do not support.
    pub fn new(p: impl crate::IntoPlan, links: crate::Links) -> Result<Self, String> {
        let plan = p.into_plan();
        let admission = crate::inspect_selected::<DATA, SELECT>(
            &plan,
            links.lookup::<SELECT>(),
            &mut Default::default(),
            links,
        )?;
        crate::require_supported::<SELECT>(&admission)?;
        Ok(Self {
            plan,
            links,
            used: admission.used,
        })
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
    /// The constructs admission counted.
    pub fn used(&self) -> &crate::Counts {
        &self.used
    }

    /// Boot the admitted plan.
    pub fn boot(
        &self,
        id: impl Into<exact_core::layout_seam::SessionInputs>,
        space: Constraints,
        location: &str,
        now_ms: f64,
    ) -> Result<Session<DATA, SELECT>, String> {
        self.boot_with_facts(id, space, location, now_ms, None)
    }

    /// Boot the admitted plan with initial host-owned facts (`exactTime`, `exactDelivery`,
    /// `exactActivities`, `exactSurface`, and `<time datetime=...>` wall-clock context).
    pub fn boot_with_facts(
        &self,
        id: impl Into<exact_core::layout_seam::SessionInputs>,
        space: Constraints,
        location: &str,
        now_ms: f64,
        host_facts: Option<exact_core_data::host_facts::HostFacts>,
    ) -> Result<Session<DATA, SELECT>, String> {
        let width_px = u32::try_from((space.width / 64).max(0)).unwrap_or(0);
        self.boot_with_options(
            id,
            space,
            location,
            now_ms,
            None,
            exact_core_eval::routes::ViewportGeometry::new(width_px, false),
            host_facts,
        )
    }

    /// Boot the admitted plan with optional rooted secondary-window launcher, initial
    /// adaptive split/foldable geometry (`LLP 1212.003` D1), and host-owned facts.
    pub fn boot_with_options(
        &self,
        id: impl Into<exact_core::layout_seam::SessionInputs>,
        space: Constraints,
        location: &str,
        now_ms: f64,
        launch_rooted: Option<crate::LaunchRoute>,
        split_geom: exact_core_eval::routes::ViewportGeometry,
        host_facts: Option<exact_core_data::host_facts::HostFacts>,
    ) -> Result<Session<DATA, SELECT>, String> {
        let (p, links, used) = (&*self.plan, self.links, &self.used);
        launchable(now_ms, links)?;
        #[allow(unused_mut)]
        let mut inputs = id.into();
        #[cfg(exact_tier2_text)]
        let override_driver = inputs.driver_instance.take();
        let points = inputs
            .viewport_points
            .unwrap_or([space.width as f32 / 64., space.height as f32 / 64.]);
        let insets = inputs.insets;
        let mut session = Session {
            plan: self.plan.clone(),
            now_ms,
            journal: Vec::new(),
            core: inputs.with_links(
                if SELECT & crate::BORDERS != 0 {
                    links.styles.and_then(|s| s.borders)
                } else {
                    None
                },
                links.styles.and_then(|s| s.named),
            ),
            styles: None,
            state: MountedState::default(),
            mounted: Sites::default(),
        };
        let core = &mut session.core;
        if let Some(enable) = links.styles.and_then(|unit| unit.insets) {
            enable(core, insets);
        }
        #[cfg(not(exact_tier2_text))]
        let override_driver: Option<Box<dyn exact_core::layout_seam::LayoutDriver>> = None;
        let driver = if let Some(driver) = override_driver {
            Some(driver)
        } else if let Some(factory) = links.layout {
            let driver = match links.styles.and_then(|unit| unit.grid) {
                Some(grid) => (grid.configure)(p, factory)?,
                None => factory(),
            };
            let typography = links.styles.and_then(|unit| unit.typography);
            Some(
                match typography
                    .filter(|_| links.product.is_some() || crate::measures_typography(p))
                {
                    Some(attach) => attach(driver)?,
                    None => driver,
                },
            )
        } else {
            None
        };
        core.set_layout_driver(driver);
        let (order, marker) = translate::schedule(p, links.regions);
        let stateful = needs_session(p, used, links.opcodes);
        if SELECT & crate::MOUNTED_STYLE != 0 {
            session.styles = crate::baked::mount_operands(&session.plan, links, stateful);
        }
        let layout = translate::scene::<SELECT>(
            p,
            space,
            links.lookup::<SELECT>(),
            &mut Default::default(),
            links,
            stateful,
            &order,
        )?;
        if SELECT & crate::STATEFUL == 0 || !stateful {
            session.mounted.names = core
                .boot_named(&layout, |i| {
                    p.node(order[i])
                        .bindings
                        .iter()
                        .any(|b| p.binding(b).kind == exact_plan::BindingKind::Prop)
                })
                .map_err(crate::boot_refused)?;
            return Ok(session);
        }
        mount::stateful(
            session,
            used,
            &order,
            marker,
            &layout,
            location,
            points,
            links,
            launch_rooted,
            split_geom,
            host_facts,
        )
    }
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
pub(crate) mod work_tests;

#[cfg(all(test, debug_assertions))]
#[path = "state/data_work_tests.rs"]
mod data_work_tests;

#[cfg(test)]
#[path = "state/door_tests.rs"]
mod door_tests;

/// Whether the route link admits the router among a turn's folded writes, when there is
/// one: the router the turn commits, its last assignment. It is one call outside the
/// staging loop, so a product without a router pays for no check in that loop.
#[inline(never)]
fn admits(state: &State, plan: &Plan, writes: &BTreeMap<SlotsId, Value>) -> bool {
    let Some(value) = plan.router.and_then(|router| writes.get(&router)) else {
        return true;
    };
    (state.routes.as_ref().zip(state.router))
        .is_some_and(|(routes, link)| link.admits(plan, routes, value))
}

pub(crate) mod delivered;
pub use delivered::{
    delivered_interval, delivered_regions, delivered_rows, delivered_tabs, delivering, delivers,
    DeliveredRegion, DELIVERED,
};
#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod landed_tests;
#[cfg(test)]
mod remount_tests;
