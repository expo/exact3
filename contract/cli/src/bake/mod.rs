//! Synchronous build-time `DataSource` baker and static `exact_core_eval` -> `exact_kernel::Kernel`
//! projector for `contract::bake`, `contract::check`, `previews`, and `snapshot/inline`
//! (`LLP 1230` Wave 6A).
//!
//! Runs directly over `exact-core-eval`, `exact-core-route`, `exact-data-seam`,
//! `exact-plan-analysis`, `exact-plan-kernel-helpers`, and `exact-kernel` with zero
//! `exact-runner` dependency and zero Cargo cycle with `exact-core-engine`.

use exact_core_eval::{lower, run, ResourcePart, Scope, Step, Trap};
use exact_core_route::Routes;
use exact_data_seam::{Answer, DataError, DataSource, Store};
use exact_kernel::{Kernel, KernelError, ViewId};
use exact_plan::{Code, NodesId, Opcode, Plan, PlanError, ResourceSource, SlotsId, Value};
use exact_plan_analysis::viewport;
mod facts;
mod tree;
use facts::{host_fact_answer, resources_reading_clock};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use tree::TreeBuilder;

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
    /// Kernel tree application or font sizing failed.
    Kernel(KernelError),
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

/// Settled build-time state and projected `Kernel` tree with all eight `bake_with_warnings`
/// provenance signals (`LLP 1230` D6).
pub(crate) struct BakedSession {
    plan: Plan,
    kernel: Kernel,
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
    },
    Row {
        region: u32,
        item: Value,
        index: usize,
    },
    Bound {
        region: u32,
        value: Value,
    },
    ComponentUse {
        #[allow(dead_code)]
        carrier_region: u32,
        args: HashMap<u32, Code>,
        values: HashMap<u32, Value>,
        slots: HashMap<u32, Value>,
    },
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
    fn component_arg(&self, derive: u32) -> Option<(&'a Code, Option<&'a Value>)> {
        for f in self.frames.iter().rev() {
            if let BakeFrame::ComponentUse { args, values, .. } = f {
                if let Some(code) = args.get(&derive) {
                    return Some((code, values.get(&derive)));
                }
            }
        }
        None
    }

    fn component_slot(&self, slot_id: u32) -> Option<&'a Value> {
        for f in self.frames.iter().rev() {
            if let BakeFrame::ComponentUse { slots, .. } = f {
                if let Some(v) = slots.get(&slot_id) {
                    return Some(v);
                }
            }
        }
        None
    }

    fn caller_frames_for(&self, derive: u32) -> &'a [BakeFrame] {
        for i in (0..self.frames.len()).rev() {
            if let BakeFrame::ComponentUse { args, .. } = &self.frames[i] {
                if args.contains_key(&derive) {
                    return &self.frames[..i];
                }
            }
        }
        self.frames
    }

    fn row_or_bound_frames(&self) -> impl Iterator<Item = &'a BakeFrame> {
        self.frames
            .iter()
            .rev()
            .filter(|f| !matches!(f, BakeFrame::ComponentUse { .. }))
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
        if let Some(v) = self.component_slot(slot.0) {
            return Ok(v.clone());
        }
        self.state
            .slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        if self.depth >= 64 {
            return Err(Trap::CallDepth { pc });
        }
        if let Some((code, pre)) = self.component_arg(index) {
            if let Some(v) = pre {
                return Ok(v.clone());
            }
            let steps = lower(self.plan.code(*code)).map_err(|_| Trap::Malformed { pc })?;
            let mut inner = BakeScope {
                plan: self.plan,
                state: self.state,
                frames: self.caller_frames_for(index),
                depth: self.depth + 1,
            };
            return run(&steps, self.plan, &mut inner);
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
        if let Some((code, _)) = self.component_arg(id) {
            return lower(self.plan.code(*code)).ok().map(Rc::from);
        }
        self.state.derives.get(id as usize).and_then(|s| s.clone())
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        let mut depth = 0u16;
        for f in self.row_or_bound_frames() {
            let f_reg = match f {
                BakeFrame::When { region }
                | BakeFrame::Row { region, .. }
                | BakeFrame::Bound { region, .. } => Some(*region),
                BakeFrame::ComponentUse { .. } => None,
            };
            if region.is_some() && region == f_reg {
                return Some(depth);
            }
            depth = depth.checked_add(1)?;
        }
        region.is_none().then_some(depth)
    }

    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.row_or_bound_frames()
            .nth(depth as usize)
            .and_then(|f| match f {
                BakeFrame::Row { item, .. } => Some(item.clone()),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.row_or_bound_frames()
            .nth(depth as usize)
            .and_then(|f| match f {
                BakeFrame::Row { index, .. } => Some(Value::Number(*index as f64)),
                _ => None,
            })
            .ok_or(Trap::BadScope { pc, depth })
    }

    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.row_or_bound_frames()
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
        if plan.kernel_schema_digest != exact_kernel::SCHEMA_DIGEST {
            return Err(BakeRunError::KernelSchemaMismatch {
                plan: plan.kernel_schema_digest,
                kernel: exact_kernel::SCHEMA_DIGEST,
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

        // Pre-populate each-over-list resources as empty lists (never baked).
        for (i, row) in plan.resources.iter().enumerate() {
            if row.each.len != 0 {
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
                // Account-scoped resources still query `data` during boot (so build-time shape and
                // layout checks exercise the real data source, while `bake_with_warnings` clears
                // all account-scoped initials before finishing the baked plan).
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
            for (i, row) in plan.resources.iter().enumerate() {
                if !resource_reads_store[i]
                    && resource_reads_store_dep(&plan, row, &resource_reads_store)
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
            kernel: Kernel::with_monospace(),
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
        let mut kernel = Kernel::with_monospace();
        if (self.root_font_size - 16.0).abs() > f32::EPSILON {
            kernel
                .set_root_font_size(self.root_font_size)
                .map_err(BakeRunError::Kernel)?;
        }
        if !builder.ops.is_empty() {
            let root = builder.roots.first().copied().unwrap_or(1);
            kernel
                .apply(root, 1, &builder.ops)
                .map_err(BakeRunError::Kernel)?;
        }
        self.kernel = kernel;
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

    pub(crate) fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    pub(crate) fn kernel_mut(&mut self) -> &mut Kernel {
        &mut self.kernel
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

fn resource_reads_store_dep(
    plan: &Plan,
    row: &exact_plan::ResourcesRow,
    reads_store: &[bool],
) -> bool {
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
