//! Compiled-once `component_defs`/`component_uses` & `resources[].owner` execution
//! in `engine/core` (LLP 1210.002 D1 & D2).
//!
//! Each `ComponentDef` lowers its bytecode once at boot (prop expressions per use,
//! frame-local state initializers, unsettled derives, actions, owned resource args/gates,
//! and view bindings). Each mounted instance carries a deterministic `InstanceKey`,
//! optional route `VisitId`, `OwnerLife`, per-use P19 provenance chain (`call_site_span`
//! + `def_span`), and static `slot_fill_refs` (zero runtime closures/thunks).
//! Transitioning an instance or route visit to `OwnerLife::Retired` atomically drops
//! local state and cancels all in-flight owned resource requests (`OwnerGone`).

use crate::prelude::*;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use exact_core_eval::{check_value, run, ResourcePart, Scope, Step, Trap};
use exact_plan::{
    ActionsId, ArmsId, BindingKind, ComponentDefsId, ComponentUsesId, EventKind, NodesId, Plan,
    RegionKind, ResourcesId, SlotsId, Value,
};
use exact_scene_schema::PropId;

/// Deterministic identity of one mounted component instance (LLP 1210.002 D1/D2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceKey {
    /// Parent component instance's owner id (`0` for root).
    pub parent_instance: u64,
    /// `component_uses` index or static `slot_site_id` that mounted this instance.
    pub use_or_slot_site: u32,
    /// Enclosing keyed `Each` row path (empty outside keyed lists).
    pub keyed_row_path: Vec<String>,
    /// Monotonically increasing mount incarnation; never reused after retirement.
    pub mount_incarnation: u64,
}

impl InstanceKey {
    /// Construct an instance key.
    pub fn new(
        parent_instance: u64,
        use_or_slot_site: u32,
        keyed_row_path: Vec<String>,
        mount_incarnation: u64,
    ) -> Self {
        Self {
            parent_instance,
            use_or_slot_site,
            keyed_row_path,
            mount_incarnation,
        }
    }

    /// Stable 64-bit owner hash derived from all four key components.
    pub fn owner_id(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mix = |h: &mut u64, bytes: &[u8]| {
            for &b in bytes {
                *h ^= u64::from(b);
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        };
        mix(&mut h, &self.parent_instance.to_le_bytes());
        mix(&mut h, &self.use_or_slot_site.to_le_bytes());
        for seg in &self.keyed_row_path {
            mix(&mut h, seg.as_bytes());
            mix(&mut h, &[0xff]);
        }
        mix(&mut h, &self.mount_incarnation.to_le_bytes());
        h.max(1)
    }
}

/// Lifecycle state of a component or route screen owner (aligned with `actor_v2.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OwnerLife {
    Active,
    HiddenKept,
    HiddenPaused,
    Inactive,
    Retired,
}

/// 1-based source coordinate `(line, col)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    pub line: u32,
    pub col: u32,
}

impl SourceSpan {
    pub fn from_packed(packed: u32) -> Self {
        let (line, col) = Plan::unpack_span(packed);
        Self { line, col }
    }
}

/// Per-use P19 provenance chain: call-site span chained with definition span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceChain {
    pub component_name: String,
    pub def_span: SourceSpan,
    pub call_site_span: SourceSpan,
    pub use_id: ComponentUsesId,
    pub instance_key: InstanceKey,
}

/// Result of delivering a reply for an owned component resource ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryVerdict {
    Accepted,
    OwnerGone,
    UnknownTicket,
}

/// An in-flight network/data request issued by a component-owned resource (`resources[].owner`).
#[derive(Debug, Clone, PartialEq)]
pub struct OwnedRequest {
    pub ticket: u64,
    pub instance: InstanceKey,
    pub visit_id: Option<u64>,
    pub resource: ResourcesId,
    pub source: String,
    pub args: Vec<Value>,
}

/// Per-instance state for one component-owned resource row.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnedResourceState {
    pub resource: ResourcesId,
    pub value: Value,
    pub pending: bool,
    pub failed: bool,
    pub active_ticket: Option<u64>,
    pub args: Vec<Value>,
}

/// One rendered view node observation inside a mounted component instance.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedNode {
    pub node: NodesId,
    pub test_id: Option<String>,
    pub text: Option<String>,
    pub handlers: Vec<(EventKind, ActionsId)>,
}

struct CompiledDefBody {
    arm: ArmsId,
    region: u32,
    slot_inits: Vec<(SlotsId, Vec<Step>)>,
    derives: BTreeMap<u32, Rc<[Step]>>,
    actions: BTreeMap<u32, Vec<Step>>,
    resources: Vec<CompiledOwnedResource>,
    nodes: Vec<CompiledNode>,
    regions: Vec<CompiledWhen>,
}

struct CompiledOwnedResource {
    id: ResourcesId,
    source: String,
    placeholder: Value,
    args: Vec<Vec<Step>>,
    gate: Option<Vec<Step>>,
}

struct CompiledNode {
    id: NodesId,
    arm: Option<ArmsId>,
    text: Option<Vec<Step>>,
    test_id: Option<Vec<Step>>,
    handlers: Vec<(EventKind, ActionsId, Vec<Vec<Step>>)>,
}

struct CompiledWhen {
    subject: Vec<Step>,
    then_arm: ArmsId,
    else_arm: ArmsId,
}

/// One live mounted component instance and its isolated frame state.
#[derive(Debug, Clone)]
pub struct ComponentInstance {
    pub key: InstanceKey,
    pub visit_id: Option<u64>,
    pub entity_fingerprint: Option<String>,
    pub life: OwnerLife,
    pub def: ComponentDefsId,
    pub use_id: ComponentUsesId,
    pub local_slots: BTreeMap<u32, Value>,
    pub owned_resources: BTreeMap<u32, OwnedResourceState>,
    pub rendered: Vec<RenderedNode>,
    pub provenance: ProvenanceChain,
    pub slot_fills: Vec<(u32, NodesId)>,
}

/// Frame-scoped component runtime for `engine/core`.
/// Compiles each `ComponentDef` once and instantiates each `ComponentUse` into an
/// isolated `ComponentInstance` with zero runtime closures/thunks.
pub struct ComponentRuntime {
    defs: Vec<CompiledDefBody>,
    use_args: Vec<Vec<Vec<Step>>>,
    /// Lowered subjects of outer regions enclosing gated `component_uses` (e.g., route screens).
    outer_region_subjects: BTreeMap<u32, Vec<Step>>,
    instances: BTreeMap<InstanceKey, ComponentInstance>,
    by_use: BTreeMap<u32, InstanceKey>,
    next_incarnation: u64,
    next_ticket: u64,
    pending_requests: Vec<OwnedRequest>,
    /// Live tickets mapped to `(instance_key, resource_id)`.
    live_tickets: BTreeMap<u64, (InstanceKey, u32)>,
    /// Tickets cancelled when their owning instance/visit transitioned to `OwnerLife::Retired`.
    retired_tickets: BTreeSet<u64>,
    /// Counter of per-instance evaluations performed (for scaling/P1 checks).
    evaluations: usize,
}

impl ComponentRuntime {
    /// Compile every `component_defs` body and `component_uses` argument list once.
    pub fn new(plan: &Plan, lower: crate::BodyLink) -> Result<Self, String> {
        let mut defs = Vec::with_capacity(plan.component_defs.len());
        for def in &plan.component_defs {
            let region = plan.arm(def.arm).region.0;
            let mut slot_inits = Vec::new();
            for sid in def.local_state_slots.iter() {
                slot_inits.push((sid, lower(plan.code(plan.slot(sid).init))?));
            }
            let mut derives = BTreeMap::new();
            for did in def.derive_indices.iter() {
                derives.insert(did.0, lower(plan.code(plan.derive(did).body))?.into());
            }
            let mut actions = BTreeMap::new();
            for aid in def.action_indices.iter() {
                actions.insert(aid.0, lower(plan.code(plan.action(aid).body))?);
            }
            let mut resources = Vec::new();
            for rid in def.resource_indices.iter() {
                let row = plan.resource(rid);
                let placeholder = if row.placeholder_value.len != 0 {
                    Value::from_bytes(plan.bytes(row.placeholder_value)).unwrap_or(Value::Unit)
                } else {
                    exact_core_data::zero(plan, row.ty).unwrap_or(Value::Unit)
                };
                let mut args = Vec::with_capacity(row.args.len as usize);
                for aid in row.args.iter() {
                    args.push(lower(plan.code(plan.arg(aid).expr))?);
                }
                let gate = row
                    .gate
                    .iter()
                    .next()
                    .map(|gid| lower(plan.code(plan.arg(gid).expr)))
                    .transpose()?;
                resources.push(CompiledOwnedResource {
                    id: rid,
                    source: plan.str(row.source).to_owned(),
                    placeholder,
                    args,
                    gate,
                });
            }
            // Collect arms owned by this def (the def's root arm + nested `When` arms inside it).
            let mut def_arms = BTreeSet::new();
            def_arms.insert(def.arm);
            let mut regions = Vec::new();
            let mut changed = true;
            while changed {
                changed = false;
                for (ri, r) in plan.regions.iter().enumerate() {
                    if plan.is_component_region(exact_plan::RegionsId(ri as u32)) {
                        continue;
                    }
                    let owned_by_def = r.arm.is_some_and(|a| def_arms.contains(&a))
                        || r.parent.is_some_and(|n| {
                            plan.node(n).arm.is_some_and(|a| def_arms.contains(&a))
                        });
                    if owned_by_def && r.kind == RegionKind::When && r.arms.len >= 2 {
                        let then_arm = ArmsId(r.arms.start);
                        let else_arm = ArmsId(r.arms.start + 1);
                        if def_arms.insert(then_arm) | def_arms.insert(else_arm) {
                            changed = true;
                            regions.push(CompiledWhen {
                                subject: lower(plan.code(r.subject))?,
                                then_arm,
                                else_arm,
                            });
                        }
                    }
                }
            }
            // Collect nodes belonging to this component def (walked once per def, O(nodes_in_def)).
            let mut nodes = Vec::new();
            for (ni, n) in plan.nodes.iter().enumerate() {
                if !n.arm.is_some_and(|a| def_arms.contains(&a)) {
                    continue;
                }
                let mut text = None;
                let mut test_id = None;
                for bid in n.bindings.iter() {
                    let b = plan.binding(bid);
                    if b.kind == BindingKind::Prop {
                        if b.id == PropId::Text as u16 {
                            text = Some(lower(plan.code(b.expr))?);
                        } else if b.id == PropId::TestId as u16 {
                            test_id = Some(lower(plan.code(b.expr))?);
                        }
                    }
                }
                let mut handlers = Vec::new();
                for hid in n.handlers.iter() {
                    let h = plan.handler(hid);
                    let mut hargs = Vec::with_capacity(h.args.len as usize);
                    for aid in h.args.iter() {
                        hargs.push(lower(plan.code(plan.arg(aid).expr))?);
                    }
                    handlers.push((h.event, h.action, hargs));
                }
                nodes.push(CompiledNode {
                    id: NodesId(ni as u32),
                    arm: n.arm,
                    text,
                    test_id,
                    handlers,
                });
            }
            defs.push(CompiledDefBody {
                arm: def.arm,
                region,
                slot_inits,
                derives,
                actions,
                resources,
                nodes,
                regions,
            });
        }
        let mut use_args = Vec::with_capacity(plan.component_uses.len());
        let mut outer_region_subjects = BTreeMap::new();
        for u in &plan.component_uses {
            let mut args = Vec::with_capacity(u.args.len as usize);
            for aid in u.args.iter() {
                args.push(lower(plan.code(plan.arg(aid).expr))?);
            }
            use_args.push(args);
            let mut arm = u.arm;
            while let Some(a) = arm {
                let rid = plan.arm(a).region;
                if plan.is_component_carrier_region(rid) {
                    break;
                }
                if let alloc::collections::btree_map::Entry::Vacant(e) =
                    outer_region_subjects.entry(rid.0)
                {
                    e.insert(lower(plan.code(plan.region(rid).subject))?);
                }
                arm = plan.region(rid).arm;
            }
        }
        Ok(Self {
            defs,
            use_args,
            outer_region_subjects,
            instances: BTreeMap::new(),
            by_use: BTreeMap::new(),
            next_incarnation: 1,
            next_ticket: 1,
            pending_requests: Vec::new(),
            live_tickets: BTreeMap::new(),
            retired_tickets: BTreeSet::new(),
            evaluations: 0,
        })
    }

    /// Number of compiled component definitions (paid once, regardless of use count).
    pub fn compiled_def_count(&self) -> usize {
        self.defs.len()
    }

    /// Number of currently mounted (non-retired) component instances.
    pub fn mounted_instance_count(&self) -> usize {
        self.instances
            .values()
            .filter(|i| i.life != OwnerLife::Retired)
            .count()
    }

    /// Cumulative per-instance evaluation count (for scaling & P1 proportionality tests).
    pub fn evaluation_count(&self) -> usize {
        self.evaluations
    }

    /// Mount all top-level (non-region-gated) component uses in `plan`.
    pub fn mount_root_uses(&mut self, plan: &Plan, outer: &mut dyn Scope) -> Result<(), Trap> {
        for (i, u) in plan.component_uses.iter().enumerate() {
            if u.arm.is_some() {
                continue;
            }
            self.mount_use(plan, ComponentUsesId(i as u32), 0, Vec::new(), None, outer)?;
        }
        Ok(())
    }

    /// Mount one `component_uses` site with explicit parent, keyed row path, and optional
    /// route `VisitId`.
    pub fn mount_use(
        &mut self,
        plan: &Plan,
        use_id: ComponentUsesId,
        parent_instance: u64,
        keyed_row_path: Vec<String>,
        visit_id: Option<u64>,
        outer: &mut dyn Scope,
    ) -> Result<InstanceKey, Trap> {
        let u = plan.component_use(use_id);
        let def_row = plan.component_def(u.def);
        let def = &self.defs[u.def.0 as usize];
        let inc = self.next_incarnation;
        self.next_incarnation += 1;
        let key = InstanceKey::new(parent_instance, use_id.0, keyed_row_path, inc);
        let provenance = ProvenanceChain {
            component_name: plan.str(def_row.name).to_owned(),
            def_span: SourceSpan::from_packed(def_row.def_span),
            call_site_span: SourceSpan::from_packed(u.call_site_span),
            use_id,
            instance_key: key.clone(),
        };
        let slot_fills: Vec<(u32, NodesId)> = u
            .slot_fill_refs
            .iter()
            .map(|fid| {
                let row = plan.component_slot_fill(fid);
                (row.slot_site_id, row.node)
            })
            .collect();

        // 1. Initialize local state slots in order.
        let mut local_slots = BTreeMap::new();
        for (sid, init_steps) in &def.slot_inits {
            let mut scope = ComponentScope {
                plan,
                def_id: u.def,
                def,
                prop_args: &self.use_args[use_id.0 as usize],
                local_slots: &local_slots,
                owned_resources: &BTreeMap::new(),
                params: &[],
                writes: Vec::new(),
                allowed: None,
                outer,
            };
            let val = run(init_steps, plan, &mut scope)?;
            local_slots.insert(sid.0, val);
        }

        // 2. Evaluate component-owned resources (`resources[].owner == Some(def.arm)`).
        let mut owned_resources = BTreeMap::new();
        for res in &def.resources {
            let mut scope = ComponentScope {
                plan,
                def_id: u.def,
                def,
                prop_args: &self.use_args[use_id.0 as usize],
                local_slots: &local_slots,
                owned_resources: &owned_resources,
                params: &[],
                writes: Vec::new(),
                allowed: None,
                outer,
            };
            let gate_open = match &res.gate {
                Some(g) => run(g, plan, &mut scope)?.as_bool().unwrap_or(false),
                None => true,
            };
            let mut args = Vec::with_capacity(res.args.len());
            if gate_open {
                for arg_steps in &res.args {
                    args.push(run(arg_steps, plan, &mut scope)?);
                }
            }
            let active_ticket = if gate_open {
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                self.live_tickets.insert(ticket, (key.clone(), res.id.0));
                self.pending_requests.push(OwnedRequest {
                    ticket,
                    instance: key.clone(),
                    visit_id,
                    resource: res.id,
                    source: res.source.clone(),
                    args: args.clone(),
                });
                Some(ticket)
            } else {
                None
            };
            owned_resources.insert(
                res.id.0,
                OwnedResourceState {
                    resource: res.id,
                    value: res.placeholder.clone(),
                    pending: gate_open,
                    failed: false,
                    active_ticket,
                    args,
                },
            );
        }

        // 3. Render the instance's view.
        let rendered =
            self.render_instance(plan, u.def, use_id, &local_slots, &owned_resources, outer)?;
        self.evaluations += 1;
        let inst = ComponentInstance {
            key: key.clone(),
            visit_id,
            entity_fingerprint: None,
            life: OwnerLife::Active,
            def: u.def,
            use_id,
            local_slots,
            owned_resources,
            rendered,
            provenance,
            slot_fills,
        };
        self.by_use.insert(use_id.0, key.clone());
        self.instances.insert(key.clone(), inst);
        Ok(key)
    }

    fn render_instance(
        &self,
        plan: &Plan,
        def_id: ComponentDefsId,
        use_id: ComponentUsesId,
        local_slots: &BTreeMap<u32, Value>,
        owned_resources: &BTreeMap<u32, OwnedResourceState>,
        outer: &mut dyn Scope,
    ) -> Result<Vec<RenderedNode>, Trap> {
        let def = &self.defs[def_id.0 as usize];
        let mut active_arms = BTreeSet::new();
        active_arms.insert(def.arm);
        for reg in &def.regions {
            let mut scope = ComponentScope {
                plan,
                def_id,
                def,
                prop_args: &self.use_args[use_id.0 as usize],
                local_slots,
                owned_resources,
                params: &[],
                writes: Vec::new(),
                allowed: None,
                outer,
            };
            let cond = run(&reg.subject, plan, &mut scope)?
                .as_bool()
                .unwrap_or(false);
            active_arms.insert(if cond { reg.then_arm } else { reg.else_arm });
        }
        let mut rendered = Vec::new();
        for node in &def.nodes {
            if !node.arm.is_some_and(|a| active_arms.contains(&a)) {
                continue;
            }
            let mut scope = ComponentScope {
                plan,
                def_id,
                def,
                prop_args: &self.use_args[use_id.0 as usize],
                local_slots,
                owned_resources,
                params: &[],
                writes: Vec::new(),
                allowed: None,
                outer,
            };
            let test_id = match &node.test_id {
                Some(steps) => run(steps, plan, &mut scope)?.as_str().map(str::to_owned),
                None => None,
            };
            let text = match &node.text {
                Some(steps) => run(steps, plan, &mut scope)?.as_str().map(str::to_owned),
                None => None,
            };
            let handlers = node
                .handlers
                .iter()
                .map(|(ev, act, _)| (*ev, *act))
                .collect();
            rendered.push(RenderedNode {
                node: node.id,
                test_id,
                text,
                handlers,
            });
        }
        Ok(rendered)
    }

    /// Dispatch an action on one mounted component instance, updating ONLY that instance
    /// (P1: work proportional to change).
    pub fn dispatch(
        &mut self,
        plan: &Plan,
        key: &InstanceKey,
        action: ActionsId,
        params: &[Value],
        outer: &mut dyn Scope,
    ) -> Result<(), Trap> {
        let Some(inst) = self.instances.get(key) else {
            return Err(Trap::NoResult);
        };
        if inst.life == OwnerLife::Retired {
            return Err(Trap::NoResult);
        }
        let def_id = inst.def;
        let use_id = inst.use_id;
        let def = &self.defs[def_id.0 as usize];
        let Some(action_steps) = def.actions.get(&action.0) else {
            return Err(Trap::NoResult);
        };
        let row = plan.action(action);
        let mut scope = ComponentScope {
            plan,
            def_id,
            def,
            prop_args: &self.use_args[use_id.0 as usize],
            local_slots: &inst.local_slots,
            owned_resources: &inst.owned_resources,
            params,
            writes: Vec::new(),
            allowed: Some((plan, row.writes)),
            outer,
        };
        run(action_steps, plan, &mut scope)?;
        let writes = scope.writes;
        let mut next_slots = inst.local_slots.clone();
        for (sid, val) in writes {
            let srow = plan.slot(sid);
            if check_value(plan, srow.ty, &val, false).is_err() {
                return Err(Trap::SlotValue {
                    slot: sid.0 as usize,
                    typed: false,
                });
            }
            next_slots.insert(sid.0, val);
        }
        let rendered = self.render_instance(
            plan,
            def_id,
            use_id,
            &next_slots,
            &inst.owned_resources,
            outer,
        )?;
        self.evaluations += 1;
        let inst = self.instances.get_mut(key).unwrap();
        inst.local_slots = next_slots;
        inst.rendered = rendered;
        Ok(())
    }

    /// Dispatch a handler on the first matching `event` inside `key` (or on a node matching `test_id`).
    pub fn dispatch_event(
        &mut self,
        plan: &Plan,
        key: &InstanceKey,
        test_id: Option<&str>,
        event: EventKind,
        payload: Option<Value>,
        outer: &mut dyn Scope,
    ) -> Result<bool, Trap> {
        let Some(inst) = self.instances.get(key) else {
            return Ok(false);
        };
        if inst.life == OwnerLife::Retired {
            return Ok(false);
        }
        let def_id = inst.def;
        let use_id = inst.use_id;
        let def = &self.defs[def_id.0 as usize];
        let target_node = inst.rendered.iter().find(|rn| {
            test_id.is_none_or(|want| rn.test_id.as_deref() == Some(want))
                && rn.handlers.iter().any(|(ev, _)| *ev == event)
        });
        let Some(rn) = target_node else {
            return Ok(false);
        };
        let node_id = rn.node;
        let Some(cnode) = def.nodes.iter().find(|n| n.id == node_id) else {
            return Ok(false);
        };
        let Some((_, action, arg_exprs)) = cnode.handlers.iter().find(|(ev, _, _)| *ev == event)
        else {
            return Ok(false);
        };
        let action = *action;
        let mut params = Vec::with_capacity(arg_exprs.len() + usize::from(payload.is_some()));
        {
            let mut scope = ComponentScope {
                plan,
                def_id,
                def,
                prop_args: &self.use_args[use_id.0 as usize],
                local_slots: &inst.local_slots,
                owned_resources: &inst.owned_resources,
                params: &[],
                writes: Vec::new(),
                allowed: None,
                outer,
            };
            for expr in arg_exprs {
                params.push(run(expr, plan, &mut scope)?);
            }
        }
        if let Some(p) = payload {
            if params.len() < plan.action(action).params.len as usize {
                params.push(p);
            }
        }
        self.dispatch(plan, key, action, &params, outer)?;
        Ok(true)
    }

    /// Transition an instance's owner lifecycle. `OwnerLife::Retired` atomically drops
    /// its local state slots AND cancels every in-flight owned resource ticket (`OwnerGone`).
    pub fn set_owner_life(&mut self, key: &InstanceKey, life: OwnerLife) -> Vec<u64> {
        let mut cancelled = Vec::new();
        let Some(inst) = self.instances.get_mut(key) else {
            return cancelled;
        };
        inst.life = life;
        if life == OwnerLife::Retired {
            inst.local_slots.clear();
            inst.rendered.clear();
            for res in inst.owned_resources.values_mut() {
                if let Some(ticket) = res.active_ticket.take() {
                    self.live_tickets.remove(&ticket);
                    self.retired_tickets.insert(ticket);
                    cancelled.push(ticket);
                }
                res.pending = false;
            }
            inst.owned_resources.clear();
        }
        cancelled
    }

    /// Atomically retire every component instance bound to route `visit_id`
    /// (dropping screen-local state AND cancelling in-flight screen-local resource requests).
    pub fn retire_visit(&mut self, visit_id: u64) -> Vec<u64> {
        let keys: Vec<InstanceKey> = self
            .instances
            .iter()
            .filter(|(_, inst)| inst.visit_id == Some(visit_id) && inst.life != OwnerLife::Retired)
            .map(|(k, _)| k.clone())
            .collect();
        let mut cancelled = Vec::new();
        for key in keys {
            cancelled.extend(self.set_owner_life(&key, OwnerLife::Retired));
        }
        cancelled
    }

    /// Drain newly issued requests from mounted component-owned resources.
    pub fn take_requests(&mut self) -> Vec<OwnedRequest> {
        core::mem::take(&mut self.pending_requests)
    }

    /// Deliver a reply for an owned resource ticket. Returns `DeliveryVerdict::OwnerGone`
    /// if the owning component instance or route visit was retired before the reply arrived.
    pub fn deliver_reply(
        &mut self,
        plan: &Plan,
        ticket: u64,
        outcome: Result<Value, String>,
        outer: &mut dyn Scope,
    ) -> Result<DeliveryVerdict, Trap> {
        if self.retired_tickets.remove(&ticket) {
            return Ok(DeliveryVerdict::OwnerGone);
        }
        let Some((key, res_id)) = self.live_tickets.remove(&ticket) else {
            return Ok(DeliveryVerdict::UnknownTicket);
        };
        let Some(inst) = self.instances.get(&key) else {
            return Ok(DeliveryVerdict::OwnerGone);
        };
        if inst.life == OwnerLife::Retired {
            return Ok(DeliveryVerdict::OwnerGone);
        }
        let def_id = inst.def;
        let use_id = inst.use_id;
        let mut next_resources = inst.owned_resources.clone();
        if let Some(entry) = next_resources.get_mut(&res_id) {
            entry.pending = false;
            entry.active_ticket = None;
            match outcome {
                Ok(v) => {
                    entry.value = v;
                    entry.failed = false;
                }
                Err(_) => {
                    entry.failed = true;
                }
            }
        }
        let rendered = self.render_instance(
            plan,
            def_id,
            use_id,
            &inst.local_slots,
            &next_resources,
            outer,
        )?;
        self.evaluations += 1;
        let inst = self.instances.get_mut(&key).unwrap();
        inst.owned_resources = next_resources;
        inst.rendered = rendered;
        Ok(DeliveryVerdict::Accepted)
    }

    /// Synchronize route-gated component uses against `router`.
    ///
    /// Retires any live route-bound instance whose `VisitId` departed or whose route entity
    /// (`name`, `params`) changed (atomically dropping screen-local state AND cancelling
    /// in-flight screen-local resource requests with `OwnerGone`), and mounts any newly active
    /// route screen component uses. Returns the list of cancelled resource tickets.
    pub fn sync_route_uses(
        &mut self,
        plan: &Plan,
        router: &exact_core_eval::routes::Router,
        outer: &mut dyn Scope,
    ) -> Result<Vec<u64>, Trap> {
        let mut live_entries: BTreeMap<u64, String> = BTreeMap::new();
        for tab in &router.tabs {
            for entry in &tab.stack {
                live_entries.insert(entry.id, route_entity_fingerprint(entry));
            }
        }
        let top_entry = exact_core_eval::routes::top(router);

        // Compute desired active `(use_id, visit_id, fingerprint, optional item Value)` tuples.
        let mut desired: Vec<(ComponentUsesId, u64, String, Option<(u32, Value)>)> = Vec::new();
        for (ui, u) in plan.component_uses.iter().enumerate() {
            let Some(mut arm) = u.arm else { continue };
            if plan.is_inside_component_def(Some(arm)) {
                continue;
            }
            let mut chain = Vec::new();
            while let Some(a) = Some(arm) {
                let reg_id = plan.arm(a).region;
                let reg = plan.region(reg_id);
                let arm_idx = a.0.saturating_sub(reg.arms.start);
                chain.push((reg_id, arm_idx));
                match reg.arm {
                    Some(parent_arm) => arm = parent_arm,
                    None => break,
                }
            }
            chain.reverse();

            // Check if the chain contains an `Each` region (e.g., `for e in stack(nav)`).
            if let Some(each_pos) = chain
                .iter()
                .position(|(rid, _)| plan.region(*rid).kind == RegionKind::Each)
            {
                let (each_rid, _) = chain[each_pos];
                let Some(subject_steps) = self.outer_region_subjects.get(&each_rid.0) else {
                    continue;
                };
                let list_val = run(subject_steps, plan, outer)?;
                let Value::List(items) = &list_val else {
                    continue;
                };
                for item_val in items.as_slice() {
                    let Some(visit_id) = entry_visit_id(item_val) else {
                        continue;
                    };
                    let Some(fp) = live_entries.get(&visit_id).cloned() else {
                        continue;
                    };
                    let mut item_scope = ItemScope {
                        region: each_rid.0,
                        item: item_val,
                        outer,
                    };
                    let mut matched = true;
                    for &(rid, arm_idx) in &chain[each_pos + 1..] {
                        if plan.region(rid).kind == RegionKind::When {
                            let Some(steps) = self.outer_region_subjects.get(&rid.0) else {
                                matched = false;
                                break;
                            };
                            let cond = run(steps, plan, &mut item_scope)?
                                .as_bool()
                                .unwrap_or(false);
                            if (arm_idx == 0) != cond {
                                matched = false;
                                break;
                            }
                        }
                    }
                    if matched {
                        desired.push((
                            ComponentUsesId(ui as u32),
                            visit_id,
                            fp,
                            Some((each_rid.0, item_val.clone())),
                        ));
                    }
                }
            } else if let Some(top) = top_entry {
                let mut matched = true;
                for &(rid, arm_idx) in &chain {
                    if plan.region(rid).kind == RegionKind::When {
                        let Some(steps) = self.outer_region_subjects.get(&rid.0) else {
                            matched = false;
                            break;
                        };
                        let cond = run(steps, plan, outer)?.as_bool().unwrap_or(false);
                        if (arm_idx == 0) != cond {
                            matched = false;
                            break;
                        }
                    }
                }
                if matched {
                    desired.push((
                        ComponentUsesId(ui as u32),
                        top.id,
                        route_entity_fingerprint(top),
                        None,
                    ));
                }
            }
        }

        // 1. Retire any mounted route-bound instance whose `(use_id, visit_id, fp)` is no longer desired.
        let to_retire: Vec<InstanceKey> = self
            .instances
            .iter()
            .filter_map(|(k, inst)| {
                let vid = inst.visit_id?;
                if inst.life == OwnerLife::Retired {
                    return None;
                }
                let still_live = desired.iter().any(|(uid, d_vid, d_fp, _)| {
                    *uid == inst.use_id
                        && *d_vid == vid
                        && inst.entity_fingerprint.as_deref() == Some(d_fp.as_str())
                });
                (!still_live).then(|| k.clone())
            })
            .collect();
        let mut cancelled = Vec::new();
        for key in to_retire {
            cancelled.extend(self.set_owner_life(&key, OwnerLife::Retired));
        }

        // 2. Mount any desired `(use_id, visit_id, fp)` not already live.
        for (use_id, visit_id, fp, item_binding) in desired {
            let already_mounted = self.instances.values().any(|inst| {
                inst.life != OwnerLife::Retired
                    && inst.use_id == use_id
                    && inst.visit_id == Some(visit_id)
                    && inst.entity_fingerprint.as_deref() == Some(fp.as_str())
            });
            if already_mounted {
                continue;
            }
            let keyed_path = vec![visit_id.to_string()];
            let key = match item_binding {
                Some((region, item_val)) => {
                    let mut item_scope = ItemScope {
                        region,
                        item: &item_val,
                        outer,
                    };
                    self.mount_use(plan, use_id, 0, keyed_path, Some(visit_id), &mut item_scope)?
                }
                None => self.mount_use(plan, use_id, 0, keyed_path, Some(visit_id), outer)?,
            };
            if let Some(inst) = self.instances.get_mut(&key) {
                inst.entity_fingerprint = Some(fp);
            }
        }
        Ok(cancelled)
    }

    /// Iterate all component instances (both active and retired).
    pub fn instances(&self) -> impl Iterator<Item = (&InstanceKey, &ComponentInstance)> {
        self.instances.iter()
    }

    /// Return all non-retired instances currently bound to route `visit_id`.
    pub fn active_instances_for_visit(&self, visit_id: u64) -> Vec<&ComponentInstance> {
        self.instances
            .values()
            .filter(|i| i.visit_id == Some(visit_id) && i.life != OwnerLife::Retired)
            .collect()
    }

    /// Look up the latest mounted instance for a static `component_uses` row.
    pub fn instance_for_use(&self, use_id: ComponentUsesId) -> Option<&ComponentInstance> {
        let key = self.by_use.get(&use_id.0)?;
        self.instances.get(key)
    }

    /// Look up any instance by its `InstanceKey`.
    pub fn instance(&self, key: &InstanceKey) -> Option<&ComponentInstance> {
        self.instances.get(key)
    }

    /// Per-use P19 provenance chain (`call_site_span` + `def_span`) for a mounted use.
    pub fn provenance_for_use(&self, use_id: ComponentUsesId) -> Option<&ProvenanceChain> {
        Some(&self.instance_for_use(use_id)?.provenance)
    }

    /// Per-instance P19 provenance chain.
    pub fn provenance(&self, key: &InstanceKey) -> Option<&ProvenanceChain> {
        Some(&self.instances.get(key)?.provenance)
    }

    /// Read a local state slot by authored name on `key`.
    pub fn instance_slot<'a>(
        &'a self,
        key: &InstanceKey,
        name: &str,
        plan: &Plan,
    ) -> Option<&'a Value> {
        let inst = self.instances.get(key)?;
        if inst.life == OwnerLife::Retired {
            return None;
        }
        let def = plan.component_def(inst.def);
        let sid = def
            .local_state_slots
            .iter()
            .find(|&sid| plan.str(plan.slot(sid).name) == name)?;
        inst.local_slots.get(&sid.0)
    }

    /// Read an owned resource's state by authored name on `key`.
    pub fn instance_resource<'a>(
        &'a self,
        key: &InstanceKey,
        name: &str,
        plan: &Plan,
    ) -> Option<&'a OwnedResourceState> {
        let inst = self.instances.get(key)?;
        if inst.life == OwnerLife::Retired {
            return None;
        }
        let def = plan.component_def(inst.def);
        let rid = def
            .resource_indices
            .iter()
            .find(|&rid| plan.str(plan.resource(rid).name) == name)?;
        inst.owned_resources.get(&rid.0)
    }
}

struct ComponentScope<'a> {
    plan: &'a Plan,
    def_id: ComponentDefsId,
    def: &'a CompiledDefBody,
    prop_args: &'a [Vec<Step>],
    local_slots: &'a BTreeMap<u32, Value>,
    owned_resources: &'a BTreeMap<u32, OwnedResourceState>,
    params: &'a [Value],
    writes: Vec<(SlotsId, Value)>,
    allowed: Option<(&'a Plan, exact_plan::WritesRange)>,
    outer: &'a mut dyn Scope,
}

impl Scope for ComponentScope<'_> {
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        if let Some(v) = self.local_slots.get(&slot.0) {
            return Ok(v.clone());
        }
        self.outer.slot(slot, pc)
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        self.outer.derive(index, pc)
    }

    fn component_prop(
        &mut self,
        def: ComponentDefsId,
        prop_index: u32,
        pc: usize,
    ) -> Result<Option<Value>, Trap> {
        if def != self.def_id {
            return self.outer.component_prop(def, prop_index, pc);
        }
        let Some(steps) = self.prop_args.get(prop_index as usize) else {
            return Err(Trap::BadParam {
                pc,
                index: prop_index as u16,
            });
        };
        // Evaluate the caller's prop expression in the caller's outer scope (zero closures).
        let value = run(steps, self.plan, self.outer)?;
        Ok(Some(value))
    }

    fn resource(&mut self, index: u32, part: ResourcePart, pc: usize) -> Result<Value, Trap> {
        if let Some(res) = self.owned_resources.get(&index) {
            return Ok(match part {
                ResourcePart::Value => res.value.clone(),
                ResourcePart::Pending => Value::Bool(res.pending),
                ResourcePart::Failed => Value::Bool(res.failed),
            });
        }
        self.outer.resource(index, part, pc)
    }

    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        self.def
            .derives
            .get(&id)
            .cloned()
            .or_else(|| self.outer.executable(id))
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        if region == Some(self.def.region) {
            Some(0)
        } else {
            self.outer.cut(region)?.checked_add(1)
        }
    }

    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }

    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        if let Some((plan, range)) = self.allowed {
            if !range.iter().any(|w| plan.write(w).slot == slot) {
                return Err(Trap::WriteNotDeclared { pc, slot: slot.0 });
            }
        }
        self.writes.push((slot, value));
        Ok(())
    }

    fn clock(&mut self) -> Option<f64> {
        self.outer.clock()
    }

    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.outer.routes()
    }

    fn refuse(&mut self, intent: &str, message: &str) {
        self.outer.refuse(intent, message);
    }

    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.outer.bound(depth, pc)
    }

    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.outer.item(depth, pc)
    }

    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.outer.index(depth, pc)
    }

    fn reads(&mut self) -> Option<&mut BTreeSet<usize>> {
        self.outer.reads()
    }
}

/// Whether `p` has any non-component-def runtime region that `core-regions` must mount.
pub(crate) fn has_runtime_regions(p: &Plan) -> bool {
    p.regions.iter().enumerate().any(|(i, r)| {
        !p.is_component_carrier_region(exact_plan::RegionsId(i as u32))
            && !p.is_inside_component_def(r.arm)
    })
}

/// Whether `p` has any non-component-def `Each` region.
pub(crate) fn has_runtime_each(p: &Plan) -> bool {
    p.regions.iter().enumerate().any(|(i, r)| {
        r.kind == RegionKind::Each
            && !p.is_component_carrier_region(exact_plan::RegionsId(i as u32))
            && !p.is_inside_component_def(r.arm)
    })
}

fn route_entity_fingerprint(entry: &exact_core_eval::routes::Entry) -> String {
    let mut fp = entry.name.clone();
    for (k, v) in entry.params.iter() {
        fp.push('\0');
        fp.push_str(k);
        fp.push('=');
        fp.push_str(v);
    }
    fp
}

fn entry_visit_id(value: &Value) -> Option<u64> {
    let Value::Record(fields) = value else {
        return None;
    };
    let n = fields.as_slice().first()?.as_number()?;
    (n.is_finite() && n >= 0.0).then_some(n as u64)
}

struct ItemScope<'a> {
    region: u32,
    item: &'a Value,
    outer: &'a mut dyn Scope,
}

impl Scope for ItemScope<'_> {
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.outer.slot(slot, pc)
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        self.outer.derive(index, pc)
    }

    fn component_prop(
        &mut self,
        def: ComponentDefsId,
        prop_index: u32,
        pc: usize,
    ) -> Result<Option<Value>, Trap> {
        self.outer.component_prop(def, prop_index, pc)
    }

    fn resource(&mut self, index: u32, part: ResourcePart, pc: usize) -> Result<Value, Trap> {
        self.outer.resource(index, part, pc)
    }

    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        self.outer.executable(id)
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        if region == Some(self.region) {
            Some(0)
        } else {
            self.outer.cut(region)?.checked_add(1)
        }
    }

    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.outer.param(index, pc)
    }

    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        self.outer.store(slot, value, pc)
    }

    fn clock(&mut self) -> Option<f64> {
        self.outer.clock()
    }

    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.outer.routes()
    }

    fn refuse(&mut self, intent: &str, message: &str) {
        self.outer.refuse(intent, message);
    }

    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.outer.bound(depth, pc)
    }

    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            Ok(self.item.clone())
        } else {
            self.outer.item(depth - 1, pc)
        }
    }

    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            Ok(Value::Number(0.0))
        } else {
            self.outer.index(depth - 1, pc)
        }
    }

    fn reads(&mut self) -> Option<&mut BTreeSet<usize>> {
        self.outer.reads()
    }
}
