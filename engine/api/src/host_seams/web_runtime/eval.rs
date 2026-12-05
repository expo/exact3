//! Layout-free plan evaluator and reactive DOM builder for web hosts (LLP 1210.004 D4).

use super::dom::WebDom;
use super::events::{WebCommand, WebError};
use crate::host_seams::bridge::{self, KeyframesTable, RuntimeFonts};
use crate::host_seams::component;
use crate::host_seams::conform;
use crate::host_seams::delivery::Delivery;
use crate::host_seams::failure::Failure;
use crate::host_seams::fetches::request_of;
use crate::host_seams::format::formatting;
use crate::host_seams::held::Held;
use crate::host_seams::plan_helpers::{resource_placeholder, window_with, InstanceStep};
use crate::host_seams::request::{Answer, RequestClass, RequestOut};
use crate::host_seams::router::{routing, Routing};
use crate::host_seams::site_index::{Site, SiteIndex};
use crate::host_seams::source::{DataSource, Target};
use crate::host_seams::store::{Store, StoreWrite};
use crate::host_seams::time::{Place, WallTime};
use crate::host_seams::viewport::Viewport;
use crate::host_seams::vm::{self, Frame, RowSlots};
use exact_plan::{
    ActionsId, BindingKind, Code, ComponentUsesId, NodesId, Plan, RegionKind, RegionsId, Value,
};
use exact_route::Router;
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::NodeType;
use exact_style_api::css::{theme, StyleProps};
use exact_style_api::StyleId;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;

/// Snapshot of a realized list/collection node.
#[derive(Debug, Clone)]
pub struct WebCollection {
    /// Total row count.
    pub count: usize,
    /// Realized rows in mount order.
    pub rows: Vec<WebCollectionRow>,
}

/// One realized row in a [`WebCollection`].
#[derive(Debug, Clone, Copy)]
pub struct WebCollectionRow {
    /// Zero-based row index.
    pub index: usize,
    /// Root view id of the row.
    pub root: ViewId,
}

/// Carried state across a reload or probe boot (`WebRunner::carry` / `boot_carrying`).
#[derive(Debug, Clone, Default)]
pub struct Carried {
    /// Committed router state, if any.
    pub router: Option<Router>,
    /// Root slot values by slot name.
    pub slots: Vec<(String, Value)>,
    /// Window mode tuple.
    pub window_tuple: u32,
}

/// A page checkpoint serialized for SSR hydration (LLP 1048.000 D6).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Checkpoint {
    /// Canonical route location.
    pub location: String,
    /// Runner clock at render time in ms.
    pub now_ms: f64,
    /// Optional logic bundle digest.
    pub logic: Option<String>,
    /// Settled resource answers: `(name, source, args, value)`.
    pub answers: Vec<(String, String, Vec<Value>, Value)>,
    /// Names of pending resources.
    pub pending: Vec<String>,
    /// Indices of open answers.
    pub open: Vec<usize>,
    /// Indices of reader answers.
    pub readers: Vec<usize>,
}

#[derive(Debug, Clone)]
pub(crate) enum PendingReq {
    Resource {
        index: usize,
        source: String,
        args: Vec<Value>,
    },
    Mutation {
        mutation: usize,
        source: String,
        args: Vec<Value>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct TimerState {
    pub(crate) next_ms: f64,
    pub(crate) active: bool,
    pub(crate) last_key: Option<Value>,
    pub(crate) fired_once: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ThemedRowInfo {
    pub(crate) names: Vec<String>,
    pub(crate) text: Value,
    pub(crate) tuple: u32,
    pub(crate) implied: bool,
}

#[derive(Debug, Clone, Default)]
struct Around {
    tuple: u32,
    inherited: [Option<Value>; 8],
}

const INHERITED_COLORS: [StyleId; 8] = [
    StyleId::TextColor,
    StyleId::CaretColor,
    StyleId::Fill,
    StyleId::Stroke,
    StyleId::AccentColor,
    StyleId::TextShadow,
    StyleId::TextStrokeColor,
    StyleId::SymbolPalette,
];

#[derive(Debug, Clone)]
pub(crate) struct ViewMeta {
    pub(crate) site: NodesId,
    pub(crate) path: Vec<InstanceStep>,
    pub(crate) frames: Vec<Frame>,
    pub(crate) tuple: u32,
}

/// Layout-free plan runner over [`WebDom`] (no `exact-kernel`, no `exact-runner`, no Taffy).
pub struct WebRunner<D: DataSource> {
    pub(crate) plan: Plan,
    pub(crate) data: D,
    pub(crate) dom: WebDom,
    pub(crate) viewport: Viewport,
    pub(crate) router: Option<Box<dyn Routing>>,
    pub(crate) site_index: SiteIndex,
    pub(crate) strings: vm::Strings,
    pub(crate) keyframes: KeyframesTable,
    pub(crate) runtime_fonts: RuntimeFonts,
    pub(crate) slots: Vec<Value>,
    pub(crate) derives: Vec<Option<Value>>,
    pub(crate) resources: Vec<Option<Held>>,
    pub(crate) resource_args: Vec<Option<Vec<Value>>>,
    pub(crate) resource_is_placeholder: Vec<bool>,
    pub(crate) pending_resources: Vec<bool>,
    pub(crate) current_resources: Vec<bool>,
    pub(crate) failed_resources: Vec<Option<Vec<Value>>>,
    pub(crate) failed_why: Vec<Option<Failure>>,
    pub(crate) pending_mut: Vec<bool>,
    pub(crate) failed_mut: Vec<Option<Failure>>,
    pub(crate) window_tuple: u32,
    pub(crate) now_ms: f64,
    pub(crate) wall_time: WallTime,
    pub(crate) delivery: Delivery,
    pub(crate) requests: Vec<RequestOut>,
    pub(crate) in_flight: BTreeMap<u64, PendingReq>,
    pub(crate) next_ticket: u64,
    pub(crate) commands: Vec<WebCommand>,
    pub(crate) store: Store,
    pub(crate) place: Place,
    pub(crate) store_writes: Vec<StoreWrite>,
    pub(crate) timers: Vec<TimerState>,
    pub(crate) pending_then: VecDeque<super::timed::PendingThen>,
    pub(crate) queued_mutations: Vec<VecDeque<(String, Vec<Value>)>>,
    pub(crate) pending_queue_steps: VecDeque<super::timed::PendingQueueStep>,
    pub(crate) held: VecDeque<super::timed::HeldInput>,
    pub(crate) trace: Option<Vec<String>>,
    pub(crate) mutation_requests: u64,
    pub(crate) module_target: String,
    pub(crate) persist_oversized: HashMap<usize, String>,
    next_view: ViewId,
    pub(crate) views: HashMap<ViewId, ViewMeta>,
    pub(crate) view_order: Vec<ViewId>,
    row_slots_store: HashMap<String, RowSlots>,
    pub(crate) themed_rows: HashMap<(ViewId, u16), ThemedRowInfo>,
    pub(crate) journal: Vec<String>,
}

impl<D: DataSource> WebRunner<D> {
    /// Boot `plan` against `data`, `dom`, `viewport`, and `launch` location.
    pub fn boot(
        plan: Plan,
        data: D,
        dom: WebDom,
        viewport: Viewport,
        launch: &str,
    ) -> Result<Self, WebError> {
        Self::boot_with_options(
            plan,
            data,
            dom,
            Vec::new(),
            viewport,
            launch,
            None,
            Delivery::default(),
        )
    }

    /// Boot `plan` with an initial device store snapshot (LLP 1116 D5).
    pub fn boot_stored(
        plan: Plan,
        data: D,
        dom: WebDom,
        store_snapshot: Vec<(String, Vec<u8>)>,
        viewport: Viewport,
        launch: &str,
    ) -> Result<Self, WebError> {
        Self::boot_with_options(
            plan,
            data,
            dom,
            store_snapshot,
            viewport,
            launch,
            None,
            Delivery::default(),
        )
    }

    /// Boot `plan` carrying prior state (`Carried`).
    pub fn boot_carrying(
        plan: Plan,
        data: D,
        dom: WebDom,
        viewport: Viewport,
        launch: &str,
        carried: Carried,
    ) -> Result<Self, WebError> {
        Self::boot_with_options(
            plan,
            data,
            dom,
            Vec::new(),
            viewport,
            launch,
            Some(carried),
            Delivery::default(),
        )
    }

    /// Boot `plan` with explicit delivery state.
    pub fn boot_with_delivery(
        plan: Plan,
        data: D,
        dom: WebDom,
        viewport: Viewport,
        launch: &str,
        delivery: Delivery,
    ) -> Result<Self, WebError> {
        Self::boot_with_options(
            plan,
            data,
            dom,
            Vec::new(),
            viewport,
            launch,
            None,
            delivery,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn boot_with_options(
        plan: Plan,
        data: D,
        dom: WebDom,
        store_snapshot: Vec<(String, Vec<u8>)>,
        viewport: Viewport,
        launch: &str,
        carried: Option<Carried>,
        delivery: Delivery,
    ) -> Result<Self, WebError> {
        viewport.validate().map_err(|_| WebError::InvalidViewport)?;
        let router = routing(&plan).map_err(WebError::Router)?;
        let site_index = SiteIndex::new(&plan);
        let strings = vm::intern(&plan);
        let keyframes = bridge::keyframes(&plan);
        let num_slots = plan.slots.len();
        let num_derives = plan.derives.len();
        let num_resources = plan.resources.len();
        let num_mutations = plan.mutations.len();
        let timers = plan
            .timers
            .iter()
            .map(|_| TimerState {
                next_ms: 0.0,
                active: false,
                last_key: None,
                fired_once: false,
            })
            .collect();
        let window_tuple = carried.as_ref().map_or(0, |c| c.window_tuple);
        let store = Store::new(data.grants(), store_snapshot);
        let mut runner = Self {
            plan,
            data,
            dom,
            viewport,
            router,
            site_index,
            strings,
            keyframes,
            runtime_fonts: RuntimeFonts::default(),
            slots: vec![Value::Unit; num_slots],
            derives: vec![None; num_derives],
            resources: vec![None; num_resources],
            resource_args: vec![None; num_resources],
            resource_is_placeholder: vec![false; num_resources],
            pending_resources: vec![false; num_resources],
            current_resources: vec![false; num_resources],
            failed_resources: vec![None; num_resources],
            failed_why: vec![None; num_resources],
            pending_mut: vec![false; num_mutations],
            failed_mut: vec![None; num_mutations],
            window_tuple,
            now_ms: crate::host_seams::time::launch_clock(),
            wall_time: crate::host_seams::time::launch_time(),
            delivery,
            requests: Vec::new(),
            in_flight: BTreeMap::new(),
            next_ticket: 1,
            commands: Vec::new(),
            store,
            place: crate::host_seams::time::launch_place().unwrap_or_default(),
            store_writes: Vec::new(),
            timers,
            pending_then: VecDeque::new(),
            queued_mutations: vec![VecDeque::new(); num_mutations],
            pending_queue_steps: VecDeque::new(),
            held: VecDeque::new(),
            trace: None,
            mutation_requests: 0,
            module_target: String::new(),
            persist_oversized: HashMap::new(),
            next_view: 0,
            views: HashMap::new(),
            view_order: Vec::new(),
            row_slots_store: HashMap::new(),
            themed_rows: HashMap::new(),
            journal: Vec::new(),
        };
        let deferred = runner.init_slots(carried.as_ref(), launch)?;
        if deferred.is_empty() {
            runner.settle_and_build()?;
        } else {
            runner.settle()?;
            for i in deferred {
                let row = runner.plan.slots[i].clone();
                match runner.eval_expr(row.init, &[], &[]) {
                    Ok(v) => runner.slots[i] = runner.restore_persisted(i, v),
                    Err(WebError::Trap(vm::Trap::Pending { .. })) => {
                        if let Some(z) = crate::host_seams::zero(&runner.plan, row.ty) {
                            runner.slots[i] = runner.restore_persisted(i, z);
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            runner.settle_and_build()?;
        }
        runner.persist_slots();
        runner.sync_timers();
        Ok(runner)
    }

    fn init_slots(
        &mut self,
        carried: Option<&Carried>,
        launch: &str,
    ) -> Result<Vec<usize>, WebError> {
        let mut deferred = Vec::new();
        let router_slot = self.router.as_ref().map(|r| r.slot().0 as usize);
        if let Some(router) = self.router.as_mut() {
            let carried_router = carried.and_then(|c| c.router.as_ref());
            let initial = router
                .initial(carried_router, launch)
                .map_err(WebError::Router)?;
            let slot = router.slot().0 as usize;
            self.slots[slot] = initial.clone();
            let change = router.change(&initial).map_err(WebError::Router)?;
            router.commit(initial, change);
        }
        for i in 0..self.plan.slots.len() {
            if Some(i) == router_slot {
                continue;
            }
            let row = self.plan.slots[i].clone();
            if row.owner.is_some() {
                continue;
            }
            let name = self.plan.str(row.name);
            if let Some(carried_val) = carried
                .and_then(|c| c.slots.iter().find(|(n, _)| n == name))
                .map(|(_, v)| v.clone())
            {
                self.slots[i] = carried_val;
                continue;
            }
            match self.eval_expr(row.init, &[], &[]) {
                Ok(v) => {
                    let v = self.restore_persisted(i, v);
                    super::events::check_finite(self.plan.str(row.name), &v)?;
                    if !v.conforms(&self.plan, row.ty) {
                        return Err(WebError::SlotType {
                            slot: self.plan.str(row.name).to_owned(),
                        });
                    }
                    self.slots[i] = v;
                }
                Err(WebError::Trap(vm::Trap::Pending { .. })) => {
                    if let Some(z) = crate::host_seams::zero(&self.plan, row.ty) {
                        self.slots[i] = self.restore_persisted(i, z);
                    }
                    deferred.push(i);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(deferred)
    }

    pub(crate) fn commit_router(&mut self) -> Result<(), WebError> {
        if let Some(router) = self.router.as_mut() {
            let slot = router.slot().0 as usize;
            let value = self.slots[slot].clone();
            let change = router.change(&value).map_err(WebError::Router)?;
            router.commit(value, change);
        }
        Ok(())
    }

    pub(crate) fn alloc_ticket(&mut self) -> u64 {
        let t = self.next_ticket;
        self.next_ticket += 1;
        t
    }

    pub(crate) fn env<'a>(&'a self, params: &'a [Value], frames: &'a [Frame]) -> vm::Env<'a> {
        vm::Env {
            demand: None,
            plan: &self.plan,
            strings: &self.strings,
            router: self
                .router
                .as_ref()
                .map(|r| r as &dyn crate::host_seams::RouterEval),
            format: Some(formatting),
            geometry: None,
            slots: &self.slots,
            derives: &self.derives,
            resources: (&self.resources[..]).into(),
            params,
            frames,
            now_ms: self.now_ms,
            pending_resources: (&self.pending_resources[..]).into(),
            current_resources: (&self.current_resources[..]).into(),
            failed_resources: (&self.failed_resources[..]).into(),
            failed_why: (&self.failed_why[..]).into(),
            pending_mutations: &self.pending_mut,
            failed_mutations: &self.failed_mut,
            store_dependent_derives: &[],
            store_dependent_resources: (&[][..]).into(),
        }
    }

    pub(crate) fn eval_expr(
        &self,
        code: Code,
        params: &[Value],
        frames: &[Frame],
    ) -> Result<Value, WebError> {
        let env = self.env(params, frames);
        let components = (!self.plan.component_defs.is_empty()).then_some(&component::COMPONENTS);
        Ok(vm::eval_with(self.plan.code(code), &env, &[], components, false)?.value)
    }

    pub(crate) fn eval_action(
        &self,
        code: Code,
        params: &[Value],
        frames: &[Frame],
        allowed: &[u32],
    ) -> Result<vm::Outcome, WebError> {
        let env = self.env(params, frames);
        let components = (!self.plan.component_defs.is_empty()).then_some(&component::COMPONENTS);
        Ok(vm::eval_with(
            self.plan.code(code),
            &env,
            allowed,
            components,
            false,
        )?)
    }

    /// Settle all derives and resources, then rebuild the layout-free [`WebDom`] tree.
    pub(crate) fn settle_and_build(&mut self) -> Result<(), WebError> {
        self.settle()?;
        self.rebuild_dom()?;
        Ok(())
    }

    fn settle(&mut self) -> Result<(), WebError> {
        let n_derives = self.plan.derives.len();
        let n_resources = self.plan.resources.len();
        self.derives = vec![None; n_derives];
        let mut settled_res = vec![false; n_resources];

        // Multi-pass settlement until every root derive and resource settles.
        let max_passes = (n_derives + n_resources + 2) * 2;
        for _ in 0..max_passes {
            let mut progress = false;
            for i in 0..n_derives {
                if self.derives[i].is_some() {
                    continue;
                }
                let row = self.plan.derives[i].clone();
                if row.owner.is_some()
                    || row.unsettled
                    || self.plan.unsettled_body(i as u32).is_some()
                {
                    continue;
                }
                let name = self.plan.str(row.name).to_owned();
                match self.eval_expr(row.body, &[], &[]) {
                    Ok(v) => {
                        super::events::check_finite(&name, &v)?;
                        if !v.conforms(&self.plan, row.ty) {
                            return Err(WebError::DeriveType { derive: name });
                        }
                        self.derives[i] = Some(v);
                        progress = true;
                    }
                    Err(WebError::Trap(vm::Trap::Pending { .. })) => {}
                    Err(e) => {
                        return Err(WebError::Evaluation {
                            error: Box::new(e),
                            evaluation: format!("derive {name:?}"),
                        });
                    }
                }
            }
            for i in 0..n_resources {
                if settled_res[i] {
                    continue;
                }
                let row = self.plan.resources[i].clone();
                if row.owner.is_some() {
                    settled_res[i] = true;
                    continue;
                }
                if row.each.len != 0 {
                    if self.resources[i].is_none() {
                        self.resources[i] = Some(Held::new(Value::list(Vec::new())));
                    }
                    settled_res[i] = true;
                    progress = true;
                    continue;
                }
                let mut args = Vec::new();
                let mut waiting = false;
                for arg_id in row.args.iter() {
                    let arg = self.plan.arg(arg_id);
                    match self.eval_expr(arg.expr, &[], &[]) {
                        Ok(v) => args.push(v),
                        Err(WebError::Trap(vm::Trap::Pending { .. })) => {
                            waiting = true;
                            break;
                        }
                        Err(e) => return Err(e),
                    }
                }
                if waiting {
                    continue;
                }
                if self.resource_args[i].as_ref() == Some(&args) && self.resources[i].is_some() {
                    settled_res[i] = true;
                    continue;
                }
                let source_name = self.plan.str(row.source).to_owned();
                if row.initial.len > 0 && !exact_plan::runner_owned_source(&source_name) {
                    let args_match = if row.initial_args.len == 0 {
                        args.is_empty()
                    } else if let Ok(Value::List(baked)) =
                        Value::from_bytes(self.plan.bytes(row.initial_args))
                    {
                        baked[..] == args[..]
                    } else {
                        false
                    };
                    if args_match {
                        let v = Value::from_bytes(self.plan.bytes(row.initial))
                            .map_err(|e| WebError::Plan(e.to_string()))?;
                        if !v.conforms(&self.plan, row.ty) {
                            let why = conform::mismatch(&self.plan, &v, row.ty);
                            return Err(WebError::Shape {
                                resource: self.plan.str(row.name).to_owned(),
                                why,
                            });
                        }
                        self.resources[i] = Some(Held::compiled(v, row.initial));
                        self.resource_args[i] = Some(args);
                        self.resource_is_placeholder[i] = false;
                        self.pending_resources[i] = false;
                        self.current_resources[i] = true;
                        self.failed_resources[i] = None;
                        self.failed_why[i] = None;
                        settled_res[i] = true;
                        progress = true;
                        continue;
                    }
                }
                let answer = if source_name == "exactViewport" {
                    self.viewport_record(row.ty).map(Answer::Now)
                } else if source_name == "exactDelivery" {
                    self.delivery_record(row.ty).map(Answer::Now)
                } else if source_name == "exactTime" {
                    self.time_record(row.ty).map(Answer::Now)
                } else if let Some(fetch) = self.plan.fetch_named(&source_name) {
                    match request_of(&self.plan, fetch, &source_name, &args, |_| None) {
                        Ok(req) => Ok(Answer::Later(req)),
                        Err(e) => Err(e),
                    }
                } else {
                    self.data
                        .answer_for(Target::Resource(i), &mut self.store, &source_name, &args)
                };
                match answer {
                    Ok(Answer::Now(v)) => {
                        if !v.conforms(&self.plan, row.ty) {
                            let why = conform::mismatch(&self.plan, &v, row.ty);
                            return Err(WebError::Shape {
                                resource: self.plan.str(row.name).to_owned(),
                                why,
                            });
                        }
                        self.resources[i] = Some(Held::new(v));
                        self.resource_args[i] = Some(args);
                        self.resource_is_placeholder[i] = false;
                        self.pending_resources[i] = false;
                        self.current_resources[i] = true;
                        self.failed_resources[i] = None;
                        self.failed_why[i] = None;
                    }
                    Ok(Answer::Later(req)) => {
                        if self.resources[i].is_none() {
                            let placeholder =
                                resource_placeholder(&self.plan, &row, &self.resources, false);
                            if let Some(ph) = placeholder {
                                self.resources[i] = Some(Held::new(ph));
                            }
                            self.resource_is_placeholder[i] = true;
                        }
                        self.resource_args[i] = Some(args.clone());
                        self.pending_resources[i] = true;
                        self.current_resources[i] = false;
                        let ticket = self.alloc_ticket();
                        self.in_flight.insert(
                            ticket,
                            PendingReq::Resource {
                                index: i,
                                source: source_name,
                                args,
                            },
                        );
                        self.requests.push(RequestOut {
                            ticket,
                            target: self.plan.str(row.name).to_owned(),
                            request: req,
                            class: RequestClass::Read,
                            forced: false,
                        });
                    }
                    Err(e) => {
                        let placeholder =
                            resource_placeholder(&self.plan, &row, &self.resources, false);
                        if let Some(ph) = placeholder {
                            self.resources[i] = Some(Held::new(ph));
                        }
                        self.resource_args[i] = Some(args.clone());
                        self.resource_is_placeholder[i] = true;
                        self.pending_resources[i] = false;
                        self.current_resources[i] = false;
                        self.failed_resources[i] = Some(args);
                        self.failed_why[i] = Some(Failure::of_data_error(&e));
                    }
                }
                settled_res[i] = true;
                progress = true;
            }
            if !progress {
                break;
            }
        }
        Ok(())
    }

    fn rebuild_dom(&mut self) -> Result<(), WebError> {
        let mut prev_by_key: HashMap<String, ViewId> = HashMap::with_capacity(self.views.len());
        for (&id, meta) in &self.views {
            prev_by_key.insert(format!("{:?}:{:?}", meta.site, meta.path), id);
        }
        let prev_roots = self.dom.roots().to_vec();
        self.views.clear();
        self.view_order.clear();
        self.themed_rows.clear();

        let around = Around {
            tuple: self.window_tuple,
            inherited: Default::default(),
        };
        let root_sites: Vec<(u32, Site)> = self.site_index.children(None, None).to_vec();
        let mut root_ids = Vec::new();
        let mut ops = Vec::new();
        for (_, site) in root_sites {
            self.realize_site(
                site,
                &[],
                &[],
                &around,
                &mut prev_by_key,
                &mut ops,
                &mut root_ids,
            )?;
        }
        for old_r in &prev_roots {
            if !root_ids.contains(old_r) {
                ops.push(super::scene_dom::DomOp::DetachRoot { id: *old_r });
            }
        }
        let mut stale: Vec<ViewId> = prev_by_key.into_values().collect();
        stale.sort_unstable();
        for id in stale {
            ops.push(super::scene_dom::DomOp::DestroyView { id });
        }
        for &r in &root_ids {
            if !prev_roots.contains(&r) {
                ops.push(super::scene_dom::DomOp::AttachRoot { id: r });
            }
        }
        if !ops.is_empty() || self.dom.epoch() == 0 {
            let _ = self.dom.commit(&ops);
        }
        Ok(())
    }

    fn alloc_view(&mut self) -> ViewId {
        self.next_view += 1;
        self.next_view
    }

    #[allow(clippy::too_many_arguments)]
    fn realize_site(
        &mut self,
        site: Site,
        frames: &[Frame],
        path: &[InstanceStep],
        around: &Around,
        prev_by_key: &mut HashMap<String, ViewId>,
        ops: &mut Vec<super::scene_dom::DomOp>,
        out: &mut Vec<ViewId>,
    ) -> Result<(), WebError> {
        match site {
            Site::Node(node_id) => {
                let id = self.realize_node(node_id, frames, path, around, prev_by_key, ops)?;
                out.push(id);
            }
            Site::Region(region_id) => {
                self.realize_region(region_id, frames, path, around, prev_by_key, ops, out)?;
            }
            Site::Component(use_id) => {
                self.realize_component(use_id, frames, path, around, prev_by_key, ops, out)?;
            }
        }
        Ok(())
    }

    fn realize_node(
        &mut self,
        site: NodesId,
        frames: &[Frame],
        path: &[InstanceStep],
        around: &Around,
        prev_by_key: &mut HashMap<String, ViewId>,
        ops: &mut Vec<super::scene_dom::DomOp>,
    ) -> Result<ViewId, WebError> {
        let row = self.plan.node(site);
        let node_type = NodeType::from_wire(row.node_type).unwrap_or(NodeType::View);
        let instance_key = format!("{site:?}:{path:?}");
        let (id, is_new) = match prev_by_key.remove(&instance_key) {
            Some(existing)
                if self
                    .dom
                    .node(existing)
                    .is_some_and(|n| n.node_type == node_type) =>
            {
                (existing, false)
            }
            Some(existing) => {
                ops.push(super::scene_dom::DomOp::DestroyView { id: existing });
                let fresh = self.alloc_view();
                ops.push(super::scene_dom::DomOp::CreateView {
                    id: fresh,
                    node_type,
                });
                (fresh, true)
            }
            None => {
                let fresh = self.alloc_view();
                ops.push(super::scene_dom::DomOp::CreateView {
                    id: fresh,
                    node_type,
                });
                (fresh, true)
            }
        };

        // Compute node mode tuple from any Mode style binding.
        let mut next_around = around.clone();
        let mut pin_tuple: Option<u32> = None;
        for b_id in row.bindings.iter() {
            let b = self.plan.binding(b_id);
            if b.kind == BindingKind::Style && b.id == StyleId::Mode as u16 {
                let val = self.eval_expr(b.expr, &[], frames)?;
                if let Some(text) = val.as_str() {
                    let pins: Vec<(&str, &str)> = text
                        .split_whitespace()
                        .filter_map(|p| p.split_once('='))
                        .collect();
                    if let Some(t) = window_with(&self.plan, around.tuple, &pins) {
                        pin_tuple = Some(t);
                        next_around.tuple = t;
                    }
                }
            }
        }
        let tuple = next_around.tuple;
        let mode_boundary = pin_tuple.is_some() && pin_tuple != Some(around.tuple);

        // Apply bindings with theme table and tuple bound to `tuple`.
        let prev_tuple = bridge::set_tuple(tuple);
        let table = bridge::theme_table_at(&self.plan, tuple);
        let _theme_guard = theme::bind(&table);
        let mut props = exact_scene_schema::dom::PropList::new();
        let mut style = StyleProps::default();
        let mut written_styles = Vec::new();
        for b_id in row.bindings.iter() {
            let b = self.plan.binding(b_id);
            let val = match self.eval_expr(b.expr, &[], frames) {
                Ok(v) => v,
                Err(e) => {
                    self.journal.push(format!("{e:?}"));
                    continue;
                }
            };
            match b.kind {
                BindingKind::Prop => {
                    if let Ok((prop, pv)) = bridge::prop_value(b.id, &val) {
                        props.set(prop, pv);
                    }
                }
                BindingKind::Style => {
                    if b.id == StyleId::Mode as u16 {
                        if let Some(t) = pin_tuple {
                            style.mode = t + 1;
                            style.mask.set(StyleId::Mode);
                            style.written.set(StyleId::Mode);
                        }
                        continue;
                    }
                    if matches!(val, Value::Option(None)) || bridge::unsets(b.id, &val) {
                        continue;
                    }
                    let (res, read) = theme::recorded(|| {
                        bridge::set_binding_style(&mut style, &b, &val, &self.plan)
                    });
                    if res.is_ok() {
                        if let Some(sid) = StyleId::from_bit(b.id as u32) {
                            if b.written {
                                written_styles.push(sid);
                            }
                            if !read.is_empty() {
                                let names = self.token_names(read);
                                self.themed_rows.insert(
                                    (id, b.id),
                                    ThemedRowInfo {
                                        names,
                                        text: val.clone(),
                                        tuple,
                                        implied: !b.written,
                                    },
                                );
                                if let Some(pos) = INHERITED_COLORS.iter().position(|&c| c == sid) {
                                    next_around.inherited[pos] = Some(val);
                                }
                            } else if let Some(pos) =
                                INHERITED_COLORS.iter().position(|&c| c == sid)
                            {
                                next_around.inherited[pos] = None;
                            }
                        }
                    }
                }
            }
        }
        // Re-apply inherited themed colours across a mode boundary (LLP 1121 D7).
        if mode_boundary {
            for (pos, &sid) in INHERITED_COLORS.iter().enumerate() {
                if written_styles.contains(&sid) {
                    continue;
                }
                if let Some(ref val) = around.inherited[pos] {
                    let (res, read) = theme::recorded(|| {
                        bridge::set_plan_style(&mut style, sid as u16, val, &self.plan)
                    });
                    if res.is_ok() && !read.is_empty() {
                        let names = self.token_names(read);
                        self.themed_rows.insert(
                            (id, sid as u16),
                            ThemedRowInfo {
                                names,
                                text: val.clone(),
                                tuple,
                                implied: true,
                            },
                        );
                    }
                }
            }
        }
        // Resolve keyframes on animations if present.
        if style.mask.has(StyleId::Animation) {
            self.keyframes.resolve(&mut style.animation);
        }
        if is_new {
            for (prop, value) in props.iter() {
                ops.push(super::scene_dom::DomOp::SetProp {
                    id,
                    prop,
                    value: value.clone(),
                });
            }
            if !style.mask.is_empty() || !style.written.is_empty() {
                ops.push(super::scene_dom::DomOp::SetStyle {
                    id,
                    patch: Box::new(style),
                });
            }
        } else if let Some(existing) = self.dom.node(id) {
            let old_props = existing.props;
            for (prop, _) in old_props.iter() {
                if !props.contains(prop) {
                    ops.push(super::scene_dom::DomOp::ClearProp { id, prop });
                }
            }
            for (prop, value) in props.iter() {
                if old_props.get(prop) != Some(value) {
                    ops.push(super::scene_dom::DomOp::SetProp {
                        id,
                        prop,
                        value: value.clone(),
                    });
                }
            }
            let old_style = existing.style;
            if *old_style != style {
                let removed = old_style.mask.minus(style.mask);
                if !removed.is_empty() {
                    ops.push(super::scene_dom::DomOp::ClearStyle {
                        id,
                        mask: removed,
                        written: false,
                    });
                }
                if !style.mask.is_empty() || !style.written.is_empty() {
                    ops.push(super::scene_dom::DomOp::SetStyle {
                        id,
                        patch: Box::new(style),
                    });
                }
            }
        }
        drop(_theme_guard);
        bridge::set_tuple(prev_tuple);

        self.views.insert(
            id,
            ViewMeta {
                site,
                path: path.to_vec(),
                frames: frames.to_vec(),
                tuple,
            },
        );
        self.view_order.push(id);

        let node_arm = row.arm;
        let child_sites: Vec<(u32, Site)> = self.site_index.children(Some(site), node_arm).to_vec();
        let mut child_ids = Vec::new();
        for (_, child) in child_sites {
            self.realize_site(
                child,
                frames,
                path,
                &next_around,
                prev_by_key,
                ops,
                &mut child_ids,
            )?;
        }
        let children_changed = if is_new {
            !child_ids.is_empty()
        } else {
            self.dom
                .node(id)
                .is_none_or(|n| n.child_ids() != child_ids.as_slice())
        };
        if children_changed {
            ops.push(super::scene_dom::DomOp::SetChildren {
                id,
                children: child_ids,
            });
        }
        Ok(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn realize_region(
        &mut self,
        region_id: RegionsId,
        frames: &[Frame],
        path: &[InstanceStep],
        around: &Around,
        prev_by_key: &mut HashMap<String, ViewId>,
        ops: &mut Vec<super::scene_dom::DomOp>,
        out: &mut Vec<ViewId>,
    ) -> Result<(), WebError> {
        let region_kind = self.plan.region(region_id).kind;
        let region_subject = self.plan.region(region_id).subject;
        let region_key = self.plan.region(region_id).key;
        let region_arms = self.plan.region(region_id).arms;
        let subject = match self.eval_expr(region_subject, &[], frames) {
            Ok(v) => v,
            Err(WebError::Trap(vm::Trap::Pending { .. })) => return Ok(()),
            Err(e) => return Err(e),
        };
        match region_kind {
            RegionKind::When => {
                let arm_idx = match subject {
                    Value::Bool(true) => Some(0usize),
                    Value::Bool(false) => Some(1usize),
                    _ => None,
                };
                if let Some(idx) = arm_idx {
                    if let Some(arm) = region_arms.iter().nth(idx) {
                        let mut next_path = path.to_vec();
                        next_path.push(InstanceStep::Arm {
                            region: region_id,
                            arm: Some(idx),
                        });
                        let mut next_frames = frames.to_vec();
                        let row_slots = self.row_slots_for(&next_path, region_id);
                        next_frames.push(Frame {
                            region: Some(region_id.0),
                            row: Some(row_slots),
                            ..Frame::default()
                        });
                        let sites: Vec<(u32, Site)> =
                            self.site_index.children(None, Some(arm)).to_vec();
                        for (_, child) in sites {
                            self.realize_site(
                                child,
                                &next_frames,
                                &next_path,
                                around,
                                prev_by_key,
                                ops,
                                out,
                            )?;
                        }
                    }
                }
            }
            RegionKind::Match => {
                let (arm_idx, bound) = match subject {
                    Value::Option(Some(v)) => (Some(0usize), Some((*v).clone())),
                    Value::Option(None) => (Some(1usize), None),
                    _ => (None, None),
                };
                if let Some(idx) = arm_idx {
                    if let Some(arm) = region_arms.iter().nth(idx) {
                        let mut next_path = path.to_vec();
                        next_path.push(InstanceStep::Arm {
                            region: region_id,
                            arm: Some(idx),
                        });
                        let mut next_frames = frames.to_vec();
                        let row_slots = self.row_slots_for(&next_path, region_id);
                        next_frames.push(Frame {
                            bound,
                            region: Some(region_id.0),
                            row: Some(row_slots),
                            ..Frame::default()
                        });
                        let sites: Vec<(u32, Site)> =
                            self.site_index.children(None, Some(arm)).to_vec();
                        for (_, child) in sites {
                            self.realize_site(
                                child,
                                &next_frames,
                                &next_path,
                                around,
                                prev_by_key,
                                ops,
                                out,
                            )?;
                        }
                    }
                }
            }
            RegionKind::Each => {
                let Some(arm) = region_arms.iter().next() else {
                    return Ok(());
                };
                let Value::List(items) = subject else {
                    return Ok(());
                };
                let sites: Vec<(u32, Site)> = self.site_index.children(None, Some(arm)).to_vec();
                for (index, item) in items.iter().enumerate() {
                    let mut probe_frames = frames.to_vec();
                    probe_frames.push(Frame {
                        item: Some(item.clone()),
                        index: Some(index),
                        region: Some(region_id.0),
                        ..Frame::default()
                    });
                    let key = self.eval_expr(region_key, &[], &probe_frames)?;
                    let mut next_path = path.to_vec();
                    next_path.push(InstanceStep::Row {
                        region: region_id,
                        key: key.clone(),
                    });
                    let row_slots = self.row_slots_for(&next_path, region_id);
                    probe_frames.last_mut().unwrap().key = Some(Box::new(key));
                    probe_frames.last_mut().unwrap().row = Some(row_slots);
                    for (_, child) in &sites {
                        self.realize_site(
                            *child,
                            &probe_frames,
                            &next_path,
                            around,
                            prev_by_key,
                            ops,
                            out,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn realize_component(
        &mut self,
        use_id: ComponentUsesId,
        frames: &[Frame],
        path: &[InstanceStep],
        around: &Around,
        prev_by_key: &mut HashMap<String, ViewId>,
        ops: &mut Vec<super::scene_dom::DomOp>,
        out: &mut Vec<ViewId>,
    ) -> Result<(), WebError> {
        let arm = component::arm(&self.plan, use_id);
        let region = self.plan.arm(arm).region;
        let key = Value::str(&format!("{:x}:0", use_id.0));
        let mut next_path = path.to_vec();
        next_path.push(InstanceStep::Row {
            region,
            key: key.clone(),
        });
        let row_slots = self.row_slots_for(&next_path, region);
        let mut next_frames = frames.to_vec();
        next_frames.push(Frame {
            key: Some(Box::new(key)),
            region: Some(region.0),
            row: Some(row_slots),
            ..Frame::default()
        });
        let sites: Vec<(u32, Site)> = self.site_index.children(None, Some(arm)).to_vec();
        for (_, child) in sites {
            self.realize_site(
                child,
                &next_frames,
                &next_path,
                around,
                prev_by_key,
                ops,
                out,
            )?;
        }
        Ok(())
    }

    fn row_slots_for(&mut self, path: &[InstanceStep], region: RegionsId) -> RowSlots {
        let key = format!("{region:?}:{path:?}");
        if let Some(existing) = self.row_slots_store.get(&key) {
            return existing.clone();
        }
        let mut map = BTreeMap::new();
        for (i, slot) in self.plan.slots.iter().enumerate() {
            if slot
                .owner
                .is_some_and(|arm| self.plan.arm(arm).region == region)
            {
                if let Ok(v) = self.eval_expr(slot.init, &[], &[]) {
                    map.insert(i as u32, v);
                }
            }
        }
        let rc = Rc::new(RefCell::new(map));
        self.row_slots_store.insert(key, rc.clone());
        rc
    }

    pub(crate) fn view_site_and_frames(&self, view: ViewId) -> Option<(NodesId, Vec<Frame>)> {
        let meta = self.views.get(&view)?;
        Some((meta.site, meta.frames.clone()))
    }
}
