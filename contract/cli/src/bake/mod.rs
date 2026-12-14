//! Synchronous build-time `DataSource` baker and static `exact_core_eval` -> `StyleTree`
//! projector for `contract::bake`, `contract::check`, `previews`, and `snapshot/inline`
//! (`LLP 1230` Wave 6A).
//!
//! Runs directly over `exact-core-eval`, `exact-core-route`, `exact-data-seam`,
//! `exact-plan-analysis`, `exact-plan-kernel-helpers`, `exact-kernel-style`, and
//! `exact-layout` with zero `exact-kernel` or `exact-runner` dependency.

use exact_core_eval::{lower, run, run_at_depth, ResourcePart, Scope, Step, Trap};
use exact_core_route::Routes;
use exact_data_seam::{Answer, DataError, DataSource, Store};
use exact_kernel_style::style_tree::StyleTree;
use exact_plan::{ArmsId, Code, NodesId, Opcode, Plan, PlanError, ResourceSource, SlotsId, Value};
use exact_plan_analysis::viewport;
mod facts;
pub(crate) mod layout;
mod tree;
pub(crate) use facts::page_answer;
use facts::{host_fact_answer, resources_reading_clock};
pub(crate) use layout::Frame;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use tree::TreeBuilder;

pub(crate) type ViewId = u32;

/// A runtime/boot refusal produced during build-time baking or checking.
#[derive(Debug)]
pub enum BakeRunError {
    /// The plan's kernel schema digest disagrees with this build's kernel schema.
    KernelSchemaMismatch {
        /// Digest recorded in the plan header.
        plan: u64,
        /// Digest compiled into this build's kernel schema.
        kernel: u64,
    },
    /// The plan belongs to a different app identity than the supplied data source.
    AppMismatch {
        /// App id recorded in the plan header.
        plan: String,
        /// App id reported by the data source.
        host: String,
        /// Remedy describing how to align both app ids.
        fix: String,
    },
    /// Plan semantic validation or re-encoding failed.
    Plan(PlanError),
    /// Bytecode evaluation trapped while settling initial state or derives.
    Trap(Trap),
    /// Style-tree application or font sizing failed.
    Kernel(String),
    /// A resource data source returned an error while baking.
    Data {
        /// Name of the resource that failed.
        resource: String,
        /// Underlying data-seam error.
        error: DataError,
    },
    /// A settled value did not conform to its declared Contract shape.
    Shape {
        /// Name of the resource, slot, or derive that violated its shape.
        resource: String,
        /// First field or type mismatch discovered.
        why: String,
    },
    /// Router table construction or initial URL launch failed.
    Route(String),
    /// Miscellaneous build-time configuration or evaluation refusal.
    Eval(String),
}

/// Configuration for a synchronous build-time boot.
#[derive(Clone, Debug)]
pub(crate) struct BootOptions {
    pub viewport: viewport::Viewport,
    pub url: String,
    pub epoch_at_zero: f64,
    pub utc_offset: f64,
    pub root_font_size: f32,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self {
            viewport: viewport::Viewport::sized(
                crate::LINT_VIEWPORT.0 as f64,
                crate::LINT_VIEWPORT.1 as f64,
            ),
            url: "/".into(),
            epoch_at_zero: 0.0,
            utc_offset: 0.0,
            root_font_size: 16.0,
        }
    }
}

/// Settled build-time state and projected `StyleTree` + laid-out frames with all eight
/// `bake_with_warnings` provenance signals (`LLP 1230` D6).
pub(crate) struct BakedSession {
    plan: Plan,
    tree: StyleTree,
    frames: HashMap<ViewId, Frame>,
    roots: Vec<ViewId>,
    sites: HashMap<ViewId, NodesId>,
    journal: Vec<String>,
    resource_sources: Vec<ResourceSource>,
    resources: Vec<Option<Value>>,
    resource_args: Vec<Option<Vec<Value>>>,
    resource_is_placeholder: Vec<bool>,
    resource_pending: Vec<bool>,
    resource_reads_store: Vec<bool>,
    resource_draws_entropy: Vec<bool>,
    bake_warnings: Vec<String>,
    viewport: viewport::Viewport,
    epoch_at_zero: f64,
    utc_offset: f64,
    root_font_size: f32,
    eval: BakeEval,
}

#[derive(Clone)]
pub(super) enum BakeFrame {
    When {
        region: u32,
        slots: HashMap<u32, Value>,
    },
    Row {
        region: u32,
        item: Value,
        index: usize,
        slots: HashMap<u32, Value>,
    },
    Bound {
        region: u32,
        value: Value,
        slots: HashMap<u32, Value>,
    },
    ComponentUse {
        def_id: u32,
        carrier_region: u32,
        slot_arm: Option<ArmsId>,
        args: HashMap<u32, Code>,
        values: HashMap<u32, Value>,
        slots: HashMap<u32, Value>,
    },
}

impl BakeFrame {
    pub(super) fn slots(&self) -> &HashMap<u32, Value> {
        match self {
            Self::When { slots, .. }
            | Self::Row { slots, .. }
            | Self::Bound { slots, .. }
            | Self::ComponentUse { slots, .. } => slots,
        }
    }

    pub(super) fn slots_mut(&mut self) -> &mut HashMap<u32, Value> {
        match self {
            Self::When { slots, .. }
            | Self::Row { slots, .. }
            | Self::Bound { slots, .. }
            | Self::ComponentUse { slots, .. } => slots,
        }
    }
}

pub(super) struct BakeEval {
    slots: Vec<Value>,
    resources: Vec<Option<Value>>,
    pending_resources: Vec<bool>,
    current_resources: Vec<bool>,
    failed_resources: Vec<Option<(String, String, String)>>,
    routes: Option<Rc<Routes>>,
    now_ms: f64,
    derives: Vec<Option<Rc<[Step]>>>,
    cached_derives: RefCell<Vec<Option<Value>>>,
}

impl BakeEval {
    pub(super) fn eval_in(
        &self,
        plan: &Plan,
        code: Code,
        frames: &[BakeFrame],
    ) -> Result<Value, Trap> {
        let steps = lower(plan.code(code)).map_err(|_| Trap::Malformed { pc: 0 })?;
        let mut scope = BakeScope {
            plan,
            state: self,
            frames,
            depth: 0,
        };
        run(&steps, plan, &mut scope)
    }

    fn eval_derive(&self, plan: &Plan, index: usize) -> Result<Value, Trap> {
        if let Some(Some(v)) = self.cached_derives.borrow().get(index) {
            return Ok(v.clone());
        }
        let d = &plan.derives[index];
        let steps = self
            .derives
            .get(index)
            .and_then(|s| s.clone())
            .ok_or(Trap::Malformed { pc: 0 })?;
        let mut scope = BakeScope {
            plan,
            state: self,
            frames: &[],
            depth: 0,
        };
        let v = run(&steps, plan, &mut scope)?;
        if d.owner.is_none() {
            if let Some(slot) = self.cached_derives.borrow_mut().get_mut(index) {
                *slot = Some(v.clone());
            }
        }
        Ok(v)
    }
}

struct BakeScope<'a> {
    plan: &'a Plan,
    state: &'a BakeEval,
    frames: &'a [BakeFrame],
    depth: usize,
}

impl<'a> BakeScope<'a> {
    fn component_arg(&self, derive: u32) -> Option<(usize, &'a Code, Option<&'a Value>)> {
        for (i, f) in self.frames.iter().enumerate().rev() {
            if let BakeFrame::ComponentUse { args, values, .. } = f {
                if let Some(code) = args.get(&derive) {
                    return Some((i, code, values.get(&derive)));
                }
            }
        }
        None
    }

    fn owner_slot(&self, slot_id: u32) -> Option<&'a Value> {
        for f in self.frames.iter().rev() {
            if let Some(v) = f.slots().get(&slot_id) {
                return Some(v);
            }
        }
        None
    }
}

impl Scope for BakeScope<'_> {
    fn routes(&self) -> Option<&Routes> {
        self.state.routes.as_deref()
    }

    fn clock(&mut self) -> Option<f64> {
        Some(self.state.now_ms)
    }

    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        if let Some(v) = self.owner_slot(slot.0) {
            return Ok(v.clone());
        }
        self.state
            .slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn component_prop(
        &mut self,
        plan: &Plan,
        index: u32,
        pc: usize,
        depth: usize,
    ) -> Result<Option<Value>, Trap> {
        let Some((frame_idx, code, pre)) = self.component_arg(index) else {
            return Ok(None);
        };
        if let Some(v) = pre {
            return Ok(Some(v.clone()));
        }
        if depth >= 64 || self.depth >= 64 {
            return Err(Trap::CallDepth { pc });
        }
        let steps = lower(plan.code(*code)).map_err(|_| Trap::Malformed { pc })?;
        let mut inner = BakeScope {
            plan,
            state: self.state,
            frames: &self.frames[..frame_idx],
            depth: self.depth + 1,
        };
        run_at_depth(&steps, plan, &mut inner, depth + 1).map(Some)
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        if self.depth >= 64 {
            return Err(Trap::CallDepth { pc });
        }
        if let Some(val) = self.component_prop(self.plan, index, pc, self.depth)? {
            return Ok(val);
        }
        let i = index as usize;
        let row = self.plan.derives.get(i).ok_or(Trap::Malformed { pc })?;
        if row.owner.is_none() {
            if let Some(Some(v)) = self.state.cached_derives.borrow().get(i) {
                return Ok(v.clone());
            }
        }
        let steps = self
            .state
            .derives
            .get(i)
            .and_then(|s| s.clone())
            .ok_or(Trap::Malformed { pc })?;
        let mut inner = BakeScope {
            plan: self.plan,
            state: self.state,
            frames: self.frames,
            depth: self.depth + 1,
        };
        let val = run(&steps, self.plan, &mut inner)?;
        if row.owner.is_none() {
            if let Some(slot) = self.state.cached_derives.borrow_mut().get_mut(i) {
                *slot = Some(val.clone());
            }
        }
        Ok(val)
    }

    fn resource(&mut self, index: u32, part: ResourcePart, _pc: usize) -> Result<Value, Trap> {
        let i = index as usize;
        match part {
            ResourcePart::FailureMore => Ok(Value::NONE),
            ResourcePart::HasMore
            | ResourcePart::PendingMore
            | ResourcePart::FailedMore
            | ResourcePart::Capped => Ok(Value::Bool(false)),
            ResourcePart::Value => Ok(self
                .state
                .resources
                .get(i)
                .and_then(|v| v.clone())
                .unwrap_or(Value::Unit)),
            ResourcePart::Pending => Ok(Value::Bool(
                self.state
                    .pending_resources
                    .get(i)
                    .copied()
                    .unwrap_or(false),
            )),
            ResourcePart::Current => Ok(Value::Bool(
                self.state
                    .current_resources
                    .get(i)
                    .copied()
                    .unwrap_or(false),
            )),
            ResourcePart::Failed => Ok(Value::Bool(
                self.state
                    .failed_resources
                    .get(i)
                    .is_some_and(Option::is_some),
            )),
        }
    }

    fn resource_failure(&mut self, index: usize, _pc: usize) -> Result<Value, Trap> {
        Ok(
            match self
                .state
                .failed_resources
                .get(index)
                .and_then(Option::as_ref)
            {
                Some((code, msg, reason)) => Value::some(Value::record(vec![
                    Value::str(code),
                    Value::str(msg),
                    Value::str(reason),
                ])),
                None => Value::NONE,
            },
        )
    }

    fn mutation(&mut self, _index: usize, _failed: bool, _pc: usize) -> Result<Value, Trap> {
        Ok(Value::Bool(false))
    }

    fn mutation_failure(&mut self, _index: usize, _pc: usize) -> Result<Value, Trap> {
        Ok(Value::NONE)
    }

    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        self.state.derives.get(id as usize).and_then(|s| s.clone())
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        let mut depth = 0u16;
        for f in self.frames.iter().rev() {
            let f_reg = match f {
                BakeFrame::When { region, .. }
                | BakeFrame::Row { region, .. }
                | BakeFrame::Bound { region, .. }
                | BakeFrame::ComponentUse {
                    carrier_region: region,
                    ..
                } => Some(*region),
            };
            if region.is_some() && region == f_reg {
                return Some(depth);
            }
            depth = depth.checked_add(1)?;
        }
        region.is_none().then_some(depth)
    }

    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frames
            .iter()
            .rev()
            .nth(depth as usize)
            .and_then(|f| match f {
                BakeFrame::Row { item, .. } => Some(item.clone()),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frames
            .iter()
            .rev()
            .nth(depth as usize)
            .and_then(|f| match f {
                BakeFrame::Row { index, .. } => Some(Value::Number(*index as f64)),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frames
            .iter()
            .rev()
            .nth(depth as usize)
            .and_then(|f| match f {
                BakeFrame::Bound { value, .. } => Some(value.clone()),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }
}

impl BakedSession {
    /// Boot `plan` synchronously against `data` and project its first frame into a `Kernel`.
    pub(crate) fn boot<D: DataSource>(
        plan: Plan,
        mut data: D,
        options: BootOptions,
    ) -> Result<Self, BakeRunError> {
        if plan.kernel_schema_digest != exact_kernel_style::SCHEMA_DIGEST {
            return Err(BakeRunError::KernelSchemaMismatch {
                plan: plan.kernel_schema_digest,
                kernel: exact_kernel_style::SCHEMA_DIGEST,
            });
        }
        if !plan.app_id.is_empty() && !data.app_id().is_empty() && plan.app_id != data.app_id() {
            return Err(BakeRunError::AppMismatch {
                plan: plan.app_id.clone(),
                host: data.app_id().into(),
                fix: "match the app id in app.json and the data module".into(),
            });
        }
        plan.validate_semantics().map_err(BakeRunError::Plan)?;
        options
            .viewport
            .validate()
            .map_err(|_| BakeRunError::Eval("invalid viewport".into()))?;

        let routes = if plan.router.is_some() {
            Some(Rc::new(Routes::new(&plan).map_err(BakeRunError::Route)?))
        } else {
            None
        };

        let derives: Vec<Option<Rc<[Step]>>> = plan
            .derives
            .iter()
            .map(|row| lower(plan.code(row.body)).ok().map(Rc::from))
            .collect();

        let n_res = plan.resources.len();
        let resource_sources = plan.resource_sources();
        let mut eval = BakeEval {
            slots: vec![Value::Unit; plan.slots.len()],
            resources: vec![None; n_res],
            pending_resources: vec![false; n_res],
            current_resources: vec![false; n_res],
            failed_resources: vec![None; n_res],
            routes,
            now_ms: 0.0,
            derives,
            cached_derives: RefCell::new(vec![None; plan.derives.len()]),
        };

        // 1. Initialize router slot.
        if let (Some(router_slot), Some(r)) = (plan.router, eval.routes.as_deref()) {
            let initial = r
                .launch(&options.url)
                .or_else(|_| r.launch("/"))
                .map_err(BakeRunError::Route)?;
            eval.slots[router_slot.0 as usize] = initial;
        }

        // 2. Initialize locale slot when declared.
        if let Some(locale_slot) = plan.locale {
            let default_locale = plan
                .locales
                .first()
                .map(|row| plan.str(row.name))
                .unwrap_or("en-US");
            eval.slots[locale_slot.0 as usize] = Value::str(default_locale);
        }

        // 3. Evaluate root slot initializers in declaration order.
        for (i, s) in plan.slots.iter().enumerate() {
            if s.owner.is_some()
                || Some(SlotsId(i as u32)) == plan.router
                || Some(SlotsId(i as u32)) == plan.locale
            {
                continue;
            }
            if s.init.len > 0 {
                let val = eval
                    .eval_in(&plan, s.init, &[])
                    .map_err(BakeRunError::Trap)?;
                if !val.conforms(&plan, s.ty) {
                    return Err(BakeRunError::Shape {
                        resource: plan.str(s.name).to_string(),
                        why: exact_plan::mismatch(&plan, &val, s.ty),
                    });
                }
                eval.slots[i] = val;
            }
        }

        // 4. Settle all non-each resources synchronously to a fixed point.
        let mut store = Store::new(data.grants(), []);
        let mut resource_args: Vec<Option<Vec<Value>>> = vec![None; n_res];
        let mut resource_is_placeholder = vec![false; n_res];
        let mut resource_reads_store: Vec<bool> = plan
            .resources
            .iter()
            .map(|r| r.reader || exact_plan::runner_owned_source(plan.str(r.source)))
            .collect();
        let mut resource_draws_entropy = vec![false; n_res];
        let mut bake_warnings: Vec<String> = Vec::new();
        let mut settled = vec![false; n_res];

        // Per-member and cursor requests start at runtime.
        for (i, row) in plan.resources.iter().enumerate() {
            if row.each.len != 0 || plan.pagination(exact_plan::ResourcesId(i as u32)).is_some() {
                eval.resources[i] = Some(Value::list(Vec::new()));
                settled[i] = true;
            }
        }

        let resolved_locale = resolved_locale(&plan, &eval.slots);

        for _round in 0..=n_res + 4 {
            let mut progress = false;
            eval.cached_derives.borrow_mut().fill(None);
            for i in 0..n_res {
                if settled[i] {
                    continue;
                }
                let row = &plan.resources[i];
                if !resource_deps_ready(&plan, row, &settled) {
                    continue;
                }
                let res_name = plan.str(row.name).to_string();
                let source = plan.str(row.source).to_string();

                // Evaluate gate(s) if present (both condition and mount entry).
                let mut gate_open = true;
                for gate_id in row.gate.iter() {
                    let gate_val = eval
                        .eval_in(&plan, plan.arg(gate_id).expr, &[])
                        .map_err(BakeRunError::Trap)?;
                    if gate_val != Value::Bool(true) {
                        gate_open = false;
                        break;
                    }
                }
                if !gate_open {
                    let placeholder = exact_plan_analysis::resource_placeholder(
                        &plan,
                        row,
                        &eval.resources,
                        false,
                    );
                    eval.resources[i] = placeholder;
                    resource_is_placeholder[i] = true;
                    eval.pending_resources[i] = false;
                    eval.current_resources[i] = false;
                    settled[i] = true;
                    progress = true;
                    continue;
                }

                // Evaluate arguments.
                let mut args = Vec::with_capacity(row.args.len as usize);
                for arg_id in row.args.iter() {
                    let val = eval
                        .eval_in(&plan, plan.arg(arg_id).expr, &[])
                        .map_err(BakeRunError::Trap)?;
                    args.push(val);
                }
                check_finite_args(&res_name, &args)?;

                // Use compiled initial value when present and args match.
                if row.initial.len != 0 {
                    let matches_args = if row.initial_args.len == 0 {
                        args.is_empty()
                    } else {
                        Value::from_bytes(plan.bytes(row.initial_args))
                            .ok()
                            .and_then(|v| match v {
                                Value::List(xs) => Some(xs.as_ref() == args.as_slice()),
                                _ => None,
                            })
                            .unwrap_or(false)
                    };
                    if matches_args {
                        let val = Value::from_bytes(plan.bytes(row.initial)).map_err(|_| {
                            BakeRunError::Eval(format!("corrupt initial bytes for `{res_name}`"))
                        })?;
                        if !val.conforms(&plan, row.ty) {
                            return Err(BakeRunError::Shape {
                                resource: res_name,
                                why: exact_plan::mismatch(&plan, &val, row.ty),
                            });
                        }
                        eval.resources[i] = Some(val);
                        resource_args[i] = Some(args);
                        resource_is_placeholder[i] = false;
                        eval.pending_resources[i] = false;
                        eval.current_resources[i] = true;
                        settled[i] = true;
                        progress = true;
                        continue;
                    }
                }

                // Host-owned synchronous fact sources.
                if let Some(host_val) = host_fact_answer(
                    &plan,
                    i,
                    &source,
                    &args,
                    options.viewport,
                    options.epoch_at_zero,
                    options.utc_offset,
                    options.root_font_size,
                    &resolved_locale,
                    data.grants(),
                )? {
                    if !host_val.conforms(&plan, row.ty) {
                        return Err(BakeRunError::Shape {
                            resource: res_name,
                            why: exact_plan::mismatch(&plan, &host_val, row.ty),
                        });
                    }
                    eval.resources[i] = Some(host_val);
                    resource_args[i] = Some(args);
                    resource_is_placeholder[i] = false;
                    eval.pending_resources[i] = false;
                    eval.current_resources[i] = true;
                    settled[i] = true;
                    progress = true;
                    continue;
                }

                // Declared HTTP fetches or native modules defer at bake.
                // Account-scoped app sources are asked synchronously during bake so shapes
                // and lint are validated, then stripped from the plan by `clear_account_initials`.
                if plan.fetch_named(&source).is_some() || plan.module_named(&source).is_some() {
                    if let Some(ph) = exact_plan_analysis::resource_placeholder(
                        &plan,
                        row,
                        &eval.resources,
                        false,
                    ) {
                        eval.resources[i] = Some(ph);
                        resource_is_placeholder[i] = true;
                        eval.pending_resources[i] = true;
                        eval.current_resources[i] = false;
                        settled[i] = true;
                        progress = true;
                        continue;
                    }
                    return Err(BakeRunError::Data {
                        resource: res_name,
                        error: DataError::Unavailable(format!(
                            "`{source}` cannot answer synchronously at bake without a placeholder"
                        )),
                    });
                }

                // If data source is not ready yet, fall back to placeholder (used by `check()`).
                if !data.ready() {
                    if let Some(ph) = exact_plan_analysis::resource_placeholder(
                        &plan,
                        row,
                        &eval.resources,
                        false,
                    ) {
                        eval.resources[i] = Some(ph);
                        resource_is_placeholder[i] = true;
                        eval.pending_resources[i] = true;
                        eval.current_resources[i] = false;
                        settled[i] = true;
                        progress = true;
                        continue;
                    }
                    return Err(BakeRunError::Data {
                        resource: res_name,
                        error: DataError::Unavailable(format!(
                            "{source} answers in the page, not at build"
                        )),
                    });
                }

                // Ask app DataSource synchronously and track store/entropy reads.
                let reads_before = store.reads();
                let draws_before = store.entropy_draws();
                store.set_clock_ms(0.0);
                let answer = data.answer(&mut store, &source, &args);
                let reads = store.reads() - reads_before;
                let draws = store.entropy_draws() - draws_before;
                if reads > 0 {
                    resource_reads_store[i] = true;
                }
                if draws > 0 {
                    resource_draws_entropy[i] = true;
                }

                match answer {
                    Ok(Answer::Now(val)) => {
                        if !val.conforms(&plan, row.ty) {
                            return Err(BakeRunError::Shape {
                                resource: res_name,
                                why: exact_plan::mismatch(&plan, &val, row.ty),
                            });
                        }
                        eval.resources[i] = Some(val);
                        resource_args[i] = Some(args);
                        resource_is_placeholder[i] = false;
                        eval.pending_resources[i] = false;
                        eval.current_resources[i] = true;
                    }
                    Ok(Answer::Later(_)) => {
                        let Some(ph) = exact_plan_analysis::resource_placeholder(
                            &plan,
                            row,
                            &eval.resources,
                            false,
                        ) else {
                            return Err(BakeRunError::Data {
                                resource: res_name,
                                error: DataError::Unavailable(format!(
                                    "`{source}` returned an async request at bake without a placeholder"
                                )),
                            });
                        };
                        eval.resources[i] = Some(ph);
                        resource_is_placeholder[i] = true;
                        eval.pending_resources[i] = true;
                        eval.current_resources[i] = false;
                    }
                    Err(DataError::DeferredAtBake { message, warning }) => {
                        if warning {
                            let w = format!(
                                "warning [deferred-at-bake] resource `{res_name}`: {message}; \
                                 keeping its placeholder until launch, where this option is refused"
                            );
                            if !bake_warnings.contains(&w) {
                                bake_warnings.push(w);
                            }
                        }
                        let Some(ph) = exact_plan_analysis::resource_placeholder(
                            &plan,
                            row,
                            &eval.resources,
                            false,
                        ) else {
                            return Err(BakeRunError::Data {
                                resource: res_name,
                                error: DataError::DeferredAtBake { message, warning },
                            });
                        };
                        eval.resources[i] = Some(ph);
                        resource_is_placeholder[i] = true;
                        eval.pending_resources[i] = true;
                        eval.current_resources[i] = false;
                    }
                    Err(DataError::Failed(code, why, reason)) => {
                        let Some(ph) = exact_plan_analysis::resource_placeholder(
                            &plan,
                            row,
                            &eval.resources,
                            false,
                        ) else {
                            return Err(BakeRunError::Data {
                                resource: res_name,
                                error: DataError::Failed(code, why, reason),
                            });
                        };
                        eval.resources[i] = Some(ph);
                        resource_is_placeholder[i] = true;
                        eval.pending_resources[i] = false;
                        eval.current_resources[i] = false;
                        eval.failed_resources[i] = Some((code.name().to_owned(), why, reason));
                    }
                    Err(error) => {
                        return Err(BakeRunError::Data {
                            resource: res_name,
                            error,
                        });
                    }
                }
                settled[i] = true;
                progress = true;
            }
            if !progress {
                break;
            }
        }

        // 5. Propagate store-reader provenance transitively through derives/resource args.
        loop {
            let mut changed = false;
            for i in 0..plan.resources.len() {
                if !resource_reads_store[i]
                    && resource_reads_store_dep(&plan, i, &resource_reads_store)
                {
                    resource_reads_store[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // 6. Evaluate root derives to catch traps/shape errors early.
        eval.cached_derives.borrow_mut().fill(None);
        for (i, d) in plan.derives.iter().enumerate() {
            if d.owner.is_none() {
                let val = eval.eval_derive(&plan, i).map_err(BakeRunError::Trap)?;
                if !val.conforms(&plan, d.ty) {
                    return Err(BakeRunError::Shape {
                        resource: plan.str(d.name).to_string(),
                        why: exact_plan::mismatch(&plan, &val, d.ty),
                    });
                }
            }
        }

        let resources = eval.resources.clone();
        let resource_pending = eval.pending_resources.clone();
        let mut session = Self {
            plan,
            tree: StyleTree::new(),
            frames: HashMap::new(),
            roots: Vec::new(),
            sites: HashMap::new(),
            journal: Vec::new(),
            resource_sources,
            resources,
            resource_args,
            resource_is_placeholder,
            resource_pending,
            resource_reads_store,
            resource_draws_entropy,
            bake_warnings,
            viewport: options.viewport,
            epoch_at_zero: options.epoch_at_zero,
            utc_offset: options.utc_offset,
            root_font_size: options.root_font_size,
            eval,
        };
        session.project()?;
        Ok(session)
    }

    fn project(&mut self) -> Result<(), BakeRunError> {
        let mut builder = TreeBuilder::new(&self.plan, &self.eval);
        builder.build_roots();
        let mut tree = StyleTree::new();
        if (self.root_font_size - 16.0).abs() > f32::EPSILON {
            tree.set_root_font_size(self.root_font_size)
                .map_err(BakeRunError::Kernel)?;
        }
        if !builder.ops.is_empty() {
            tree.apply(&builder.ops).map_err(BakeRunError::Kernel)?;
        }
        self.tree = tree;
        self.frames.clear();
        self.roots = builder.roots;
        self.sites = builder.sites;
        self.journal = builder.journal;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_viewport(&mut self, width: f64, height: f64) -> Result<(), BakeRunError> {
        self.viewport.width = width;
        self.viewport.height = height;
        self.refresh_host_facts()?;
        self.project()
    }

    pub(crate) fn set_time(
        &mut self,
        epoch_at_zero: f64,
        utc_offset: f64,
    ) -> Result<(), BakeRunError> {
        if !epoch_at_zero.is_finite() || !utc_offset.is_finite() {
            return Err(BakeRunError::Eval("non-finite time".into()));
        }
        self.epoch_at_zero = epoch_at_zero;
        self.utc_offset = utc_offset;
        self.refresh_host_facts()?;
        self.project()
    }

    pub(crate) fn set_root_font_size(&mut self, px: f64) -> Result<(), BakeRunError> {
        let size = px as f32;
        if !size.is_finite() || size <= 0.0 {
            return Err(BakeRunError::Eval("invalid root font size".into()));
        }
        self.root_font_size = size;
        self.refresh_host_facts()?;
        self.project()
    }

    fn refresh_host_facts(&mut self) -> Result<(), BakeRunError> {
        let locale = resolved_locale(&self.plan, &self.eval.slots);
        for i in 0..self.plan.resources.len() {
            let source = self.plan.str(self.plan.resources[i].source).to_string();
            let args = self.resource_args[i].as_deref().unwrap_or(&[]);
            if let Some(val) = host_fact_answer(
                &self.plan,
                i,
                &source,
                args,
                self.viewport,
                self.epoch_at_zero,
                self.utc_offset,
                self.root_font_size,
                &locale,
                "",
            )? {
                self.eval.resources[i] = Some(val.clone());
                self.resources[i] = Some(val);
            }
        }
        self.eval.cached_derives.borrow_mut().fill(None);
        Ok(())
    }

    pub(crate) fn plan(&self) -> &Plan {
        &self.plan
    }

    pub(crate) fn tree(&self) -> &StyleTree {
        &self.tree
    }

    pub(crate) fn compute_layout(
        &mut self,
        root: ViewId,
        width: f32,
        height: f32,
    ) -> Result<(), String> {
        layout::compute_layout(&self.tree, root, width, height, &mut self.frames)
    }

    pub(crate) fn frame(&self, id: ViewId) -> Frame {
        self.frames.get(&id).copied().unwrap_or_default()
    }

    pub(crate) fn preorder_ids(&self) -> Vec<ViewId> {
        let mut out = Vec::new();
        let mut stack: Vec<ViewId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Some(node) = self.tree.node(id) else {
                continue;
            };
            out.push(id);
            stack.extend(node.children().into_iter().rev());
        }
        out
    }

    pub(crate) fn roots(&self) -> Vec<ViewId> {
        self.roots.clone()
    }

    pub(crate) fn site_of(&self, view: ViewId) -> Option<NodesId> {
        self.sites.get(&view).copied()
    }

    pub(crate) fn journal(&self) -> impl Iterator<Item = &str> {
        self.journal.iter().map(String::as_str)
    }

    pub(crate) fn resource_sources(&self) -> &[ResourceSource] {
        &self.resource_sources
    }

    pub(crate) fn pending(&self) -> Vec<String> {
        self.plan
            .resources
            .iter()
            .enumerate()
            .filter(|(i, _)| self.resource_pending[*i])
            .map(|(_, r)| self.plan.str(r.name).to_string())
            .collect()
    }

    pub(crate) fn resource(&self, name: &str) -> Option<&Value> {
        let idx = self
            .plan
            .resources
            .iter()
            .position(|r| self.plan.str(r.name) == name)?;
        self.resources.get(idx).and_then(Option::as_ref)
    }

    pub(crate) fn resource_args(&self, name: &str) -> Option<&[Value]> {
        let idx = self
            .plan
            .resources
            .iter()
            .position(|r| self.plan.str(r.name) == name)?;
        self.resource_args.get(idx).and_then(Option::as_deref)
    }

    pub(crate) fn resource_is_placeholder(&self, name: &str) -> bool {
        self.plan
            .resources
            .iter()
            .position(|r| self.plan.str(r.name) == name)
            .is_some_and(|i| self.resource_is_placeholder[i])
    }

    pub(crate) fn resource_reads_store(&self, name: &str) -> bool {
        self.plan
            .resources
            .iter()
            .position(|r| self.plan.str(r.name) == name)
            .is_some_and(|i| self.resource_reads_store[i])
    }

    pub(crate) fn resource_draws_entropy(&self, name: &str) -> bool {
        self.plan
            .resources
            .iter()
            .position(|r| self.plan.str(r.name) == name)
            .is_some_and(|i| self.resource_draws_entropy[i])
    }

    pub(crate) fn bake_warnings(&self) -> &[String] {
        &self.bake_warnings
    }

    /// Static bytecode dataflow pass matching `runner/src/runner/dated.rs` (`LLP 1027.000.000` D2):
    /// identifies resources whose arguments transitively read `exactTime()`.
    pub(crate) fn resources_reading_clock(&self) -> Vec<bool> {
        resources_reading_clock(&self.plan, &self.resource_is_placeholder)
    }
}

fn resolved_locale(plan: &Plan, slots: &[Value]) -> String {
    plan.locale
        .and_then(|slot| slots.get(slot.0 as usize))
        .and_then(Value::as_str)
        .filter(|name| plan.locales.iter().any(|row| plan.str(row.name) == *name))
        .or_else(|| plan.locales.first().map(|row| plan.str(row.name)))
        .unwrap_or("")
        .to_owned()
}

fn check_finite_args(name: &str, args: &[Value]) -> Result<(), BakeRunError> {
    fn finite(v: &Value) -> bool {
        match v {
            Value::Number(n) => n.is_finite(),
            Value::Option(Some(inner)) => finite(inner),
            Value::List(xs) | Value::Record(xs) => xs.iter().all(finite),
            _ => true,
        }
    }
    if let Some(i) = args.iter().position(|a| !finite(a)) {
        return Err(BakeRunError::Data {
            resource: name.to_string(),
            error: DataError::BadArguments(format!(
                "argument {} contains a non-finite number",
                i + 1
            )),
        });
    }
    Ok(())
}

fn resource_reads_store_dep(plan: &Plan, index: usize, reads_store: &[bool]) -> bool {
    let mut visited_derives = BTreeSet::new();
    let row = &plan.resources[index];
    let mut stack: Vec<Code> = match plan.pagination(exact_plan::ResourcesId(index as u32)) {
        Some(page) => vec![page.query_key_expr],
        None => row
            .gate
            .iter()
            .chain(row.args.iter())
            .map(|id| plan.arg(id).expr)
            .collect(),
    };
    while let Some(code) = stack.pop() {
        for inst in exact_plan::bytecode::instructions(plan.code(code)).flatten() {
            match inst.op {
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::FailureResource => {
                    let r = inst.args[0] as usize;
                    if reads_store.get(r).copied().unwrap_or(false) {
                        return true;
                    }
                }
                Opcode::LoadDerive => {
                    let d = inst.args[0] as usize;
                    if d < plan.derives.len() && visited_derives.insert(d) {
                        stack.push(plan.derives[d].body);
                    }
                }
                _ => {}
            }
        }
    }
    false
}

fn resource_deps_ready(plan: &Plan, row: &exact_plan::ResourcesRow, settled: &[bool]) -> bool {
    let mut visited_derives = BTreeSet::new();
    let mut stack: Vec<Code> = Vec::new();
    for gate_id in row.gate.iter() {
        stack.push(plan.arg(gate_id).expr);
    }
    for arg_id in row.args.iter() {
        stack.push(plan.arg(arg_id).expr);
    }
    while let Some(code) = stack.pop() {
        for inst in exact_plan::bytecode::instructions(plan.code(code)).flatten() {
            match inst.op {
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::FailureResource => {
                    let r = inst.args[0] as usize;
                    if r < settled.len() && !settled[r] {
                        return false;
                    }
                }
                Opcode::LoadDerive => {
                    let d = inst.args[0] as usize;
                    if d < plan.derives.len() && visited_derives.insert(d) {
                        stack.push(plan.derives[d].body);
                    }
                }
                _ => {}
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_kernel_style::PropId;

    #[test]
    fn bake_dependencies_follow_the_complete_page_key() {
        for (next, gate) in [
            ("some(page)", "time.seed > 0"),
            ("some(time.seed.toString())", "true"),
        ] {
            let source = format!(
                r#"type Time = {{ epochAtZero: number, seed: number, utcOffset: number }}
component App:
  resource time = exactTime() as shape Time
  resource feed = read(cursor)
    pages cursor: string
    next page => {next}
    limit 3
    when {gate}
    as shape string
  resource label = describe(hasMore(feed)) as shape string
  view:
    text label
"#
            );
            let plan = crate::compile(&source).unwrap();
            let mut readers = [true, false, false];
            for index in 1..3 {
                readers[index] = resource_reads_store_dep(&plan, index, &readers);
            }
            assert_eq!(readers, [true, true, true]);
            assert_eq!(resources_reading_clock(&plan, &[]), [false, true, true]);
        }
    }

    #[test]
    fn page_demand_ends_the_clock_dependent_statement() {
        let source = r#"type Time = { epochAtZero: number, seed: number, utcOffset: number }
component App:
  state count = 0
  resource time = exactTime() as shape Time
  resource feed = read(time.seed, cursor)
    pages cursor: string
    next page => some(page)
    limit 3
    as shape string
  resource label = formatCount(count) as shape string
  action advance:
    if hasMore(feed):
      more feed
    count = 1
  view:
    text label
"#;
        for command in ["more feed", "retry feed"] {
            let plan = crate::compile(&source.replace("more feed", command)).unwrap();
            assert_eq!(resources_reading_clock(&plan, &[]), [false, true, false]);
        }
    }

    struct NoData;
    impl DataSource for NoData {
        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::UnknownSource(source.into()))
        }
    }

    #[test]
    fn bake_keeps_the_authored_percentage_until_the_basis_is_known() {
        let plan = crate::compile(
            r#"component App:
  view:
    view height=10000:
      view height="70%" testId="whole"
      view height="45.67%" testId="hundredths"
      view height="0.78125%" testId="finer"
"#,
        )
        .unwrap();
        let mut session = BakedSession::boot(plan, NoData, BootOptions::default()).unwrap();
        session
            .compute_layout(session.roots()[0], 200., 100.)
            .unwrap();
        for (name, height) in [("whole", 7000.), ("hundredths", 4567.), ("finer", 78.125)] {
            let id = session.tree().find_by_test_id(name)[0];
            assert_eq!(session.frame(id).height, height, "{name}");
        }
    }

    #[test]
    fn bake_projects_framed_components_slots_and_arm_local_state_without_traps() {
        let text_of = |session: &BakedSession, tid: &str| -> String {
            let t = session.tree();
            let id = *t
                .find_by_test_id(tid)
                .first()
                .unwrap_or_else(|| panic!("missing testId {tid}"));
            t.node(id)
                .unwrap()
                .props
                .str(PropId::Text)
                .unwrap()
                .to_string()
        };

        // 1. Default compile(): compiled-once pure component inside `for` + `if` (with props &
        //    def-local derive) alongside an inlined stateful component inside the same region arm.
        let default_src = r#"
component App
  state show = true
  view
    column
      for item in ["a", "b"] key=item
        if show
          PureCard(title=item, tag="p")
          PureCard(title=`alt-${item}`, tag="q")
          PureCard(title=`third-${item}`, tag="r")
          PureCard(title=`fourth-${item}`, tag="s")
          InlineCounter(label=item)

component PureCard
  props
    title: string
    tag: string
  derive heading = `${title}:${tag}`
  view
    column
      text heading testId=`heading-${title}`

component InlineCounter
  props
    label: string
  state taps = 0
  action inc
    taps = taps + 1
  view
    column
      text `${label}:${taps}` testId=`inline-${label}`
      button press=inc appearance="none"
        text "Inc"
"#;
        let plan = crate::compile(default_src).unwrap();
        assert!(
            !plan.component_defs.is_empty(),
            "PureCard must compile as a component_def"
        );
        let session = BakedSession::boot(plan, NoData, BootOptions::default()).unwrap();
        let traps: Vec<_> = session
            .journal()
            .filter(|l| l.contains(" trapped Trap("))
            .collect();
        assert!(traps.is_empty(), "unexpected default bake traps: {traps:?}");
        assert_eq!(text_of(&session, "heading-a"), "a:p");
        assert_eq!(text_of(&session, "heading-b"), "b:p");
        assert_eq!(text_of(&session, "heading-alt-a"), "alt-a:q");
        assert_eq!(text_of(&session, "inline-a"), "a:0");
        assert_eq!(text_of(&session, "inline-b"), "b:0");

        // 2. ComponentTier::Frames: framed stateful component + caller-scoped `slot` wrapper.
        let framed_src = r#"
component App
  state picked = "none"
  action choose(id: string)
    picked = id
  view
    column
      for item in ["a", "b"] key=item
        SlotWrap()
          text `slot-${item}` testId=`slot-${item}`
        SlotWrap()
          text `slot2-${item}` testId=`slot2-${item}`
      ItemCard(id="alpha", title="Alpha", onPick=choose)
      ItemCard(id="beta", title="Beta", onPick=choose)

component SlotWrap
  slot
  view
    column
      children

component ItemCard
  props
    id: string
    title: string
    onPick: action(string)
  state open = false
  action toggle
    open = !open
  derive header = open ? `${title}:open` : `${title}:closed`
  view
    column
      text header testId=`card-${id}`
      button press=toggle appearance="none"
        text "Toggle"
      button press=onPick(id) appearance="none"
        text "Pick"
"#;
        let framed_plan = crate::compile_at_tier(framed_src, crate::ComponentTier::Frames).unwrap();
        assert!(
            !framed_plan.component_def_frames.is_empty() && !framed_plan.component_slots.is_empty(),
            "framed plan must emit component_def_frames and component_slots"
        );
        let framed_session =
            BakedSession::boot(framed_plan, NoData, BootOptions::default()).unwrap();
        let traps: Vec<_> = framed_session
            .journal()
            .filter(|l| l.contains(" trapped Trap("))
            .collect();
        assert!(traps.is_empty(), "unexpected framed bake traps: {traps:?}");
        assert_eq!(text_of(&framed_session, "slot-a"), "slot-a");
        assert_eq!(text_of(&framed_session, "slot-b"), "slot-b");
        assert_eq!(text_of(&framed_session, "slot2-a"), "slot2-a");
        assert_eq!(text_of(&framed_session, "slot2-b"), "slot2-b");
        assert_eq!(text_of(&framed_session, "card-alpha"), "Alpha:closed");
        assert_eq!(text_of(&framed_session, "card-beta"), "Beta:closed");
    }
}
