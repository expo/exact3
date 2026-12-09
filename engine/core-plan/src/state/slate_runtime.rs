//! Contract Slate v1 async truth tables, 5-step settlement (`L0 -> L1 -> Step 3 -> L2 -> Projection`),
//! `HiddenPaused` / `ReconcileBarrier` held continuations, and `on mount:` hooks (`LLP 1229.005` D2–D3).
//! Zero allocations and zero reactive cells on plans without Slate side tables or phase opcodes (`P9`).

use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::collections::VecDeque;
use exact_core_data::{Answer, Capability, LandedSlateMutation, MutationEffects, Question, Target};
use exact_plan::slate_tables::{POLICY_EXCLUSIVE, POLICY_LATEST, POLICY_PARALLEL, POLICY_QUEUE};
use exact_plan::{ActionsId, MutationsId, ResourcesId};

/// Whether a plan requires Slate v1 runtime tracking (`0` overhead on legacy plans and `apps/hello`).
pub(super) fn uses_slate_runtime(plan: &Plan, used: &crate::Counts) -> bool {
    !plan.mutation_policies.is_empty()
        || !plan.load_settlements.is_empty()
        || !plan.mount_hooks.is_empty()
        || used.contains_key("opcode.ResourcePhase")
        || used.contains_key("opcode.LoadResourceCurrent")
        || used.contains_key("opcode.MutationPhase")
        || used.contains_key("opcode.MutationPhaseKeyed")
}

/// Number of extra reactive generation cells reserved for Slate phase readers.
pub(super) fn extra_graph_cells(plan: &Plan, used: &crate::Counts) -> usize {
    if uses_slate_runtime(plan, used) {
        plan.resources.len() + plan.mutations.len()
    } else {
        0
    }
}

/// Canonical string form of a Slate send admission key (`LLP 1229.005` D2.1).
pub(super) fn canonical_key_str(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_owned();
    }
    match v {
        Value::Int(n) => format!("{n}"),
        Value::Number(n) | Value::Float(n) => format!("{n}"),
        Value::Bool(b) => {
            if *b {
                "true".into()
            } else {
                "false".into()
            }
        }
        other => format!("{other:?}"),
    }
}

#[derive(Clone, Debug)]
pub(super) struct SlateLoadState {
    pub(super) enabled: bool,
    pub(super) in_flight: bool,
    pub(super) failed: bool,
    pub(super) payload: Option<Value>,
    pub(super) faulted: bool,
    pub(super) keep: bool,
    pub(super) keep_cache: Option<(Vec<Value>, Value)>,
    pub(super) last_args: Option<Vec<Value>>,
    pub(super) on_ok: Option<ActionsId>,
    pub(super) on_err: Option<ActionsId>,
    pub(super) on_settled: Option<ActionsId>,
    pub(super) state_cell: usize,
    pub(super) gen: i64,
}

impl SlateLoadState {
    pub(super) fn phase(&self, kind: u8) -> Option<bool> {
        let has_val = self.payload.is_some();
        Some(match kind {
            0 => !self.enabled && !self.in_flight && !self.failed && !has_val, // .idle
            1 => self.enabled && self.in_flight && !self.failed && !has_val,   // .pending
            2 => self.enabled && self.in_flight && !self.failed && has_val,    // .refreshing
            3 => self.enabled && !self.in_flight && !self.failed && has_val,   // .fresh
            4 => self.enabled && !self.in_flight && self.failed && !has_val,   // .failed
            5 => self.enabled && !self.in_flight && self.failed && has_val,    // .stale
            6 => self.enabled && self.in_flight && !self.failed,               // .loading
            7 => self.faulted,                                                 // .faulted
            _ => return None,
        })
    }

    pub(super) fn apply_question(&mut self, q: &Question) {
        match q {
            Question::Close => {
                self.enabled = false;
                self.in_flight = false;
                self.failed = false;
                self.payload = None;
                self.last_args = None;
                if !self.keep {
                    self.keep_cache = None;
                }
            }
            Question::Unmount(_) => {
                self.enabled = false;
                self.in_flight = false;
                self.failed = false;
                self.payload = None;
                self.last_args = None;
                self.keep_cache = None;
            }
            Question::Ask { args, .. } => {
                if !self.enabled {
                    if self.keep {
                        if let Some((cached_args, cached_val)) = &self.keep_cache {
                            if cached_args == args {
                                self.payload = Some(cached_val.clone());
                            } else {
                                self.keep_cache = None;
                                self.payload = None;
                            }
                        } else {
                            self.payload = None;
                        }
                    } else {
                        self.keep_cache = None;
                        self.payload = None;
                    }
                } else if self.last_args.as_ref() != Some(args) {
                    // Re-key (`A -> B`): clear payload and keep cache so stale `A` never leaks.
                    self.payload = None;
                    self.keep_cache = None;
                }
                self.enabled = true;
                self.in_flight = true;
                self.failed = false;
                self.last_args = Some(args.clone());
            }
            Question::Reuse { args } => {
                self.enabled = true;
                self.in_flight = true;
                self.failed = false;
                self.last_args = Some(args.clone());
            }
            Question::Rejected { args, .. } => {
                if self.enabled && self.last_args.as_ref() != Some(args) {
                    self.payload = None;
                    self.keep_cache = None;
                } else if !self.enabled {
                    self.payload = None;
                }
                self.enabled = true;
                self.in_flight = false;
                self.failed = true;
                self.faulted = false;
                self.last_args = Some(args.clone());
            }
            Question::Sample(val) => {
                self.enabled = true;
                self.in_flight = false;
                self.failed = false;
                self.payload = Some(val.clone());
                self.faulted = false;
                self.last_args = Some(Vec::new());
            }
            Question::Family(_) => {}
        }
    }

    pub(super) fn apply_reply(&mut self, answer: &Answer) {
        self.enabled = true;
        self.in_flight = false;
        self.faulted = false;
        match answer {
            Ok(val) => {
                self.failed = false;
                self.payload = Some(val.clone());
                if self.keep {
                    let key_args = self.last_args.clone().unwrap_or_default();
                    self.keep_cache = Some((key_args, val.clone()));
                }
            }
            Err(_) => {
                self.failed = true;
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct SlateSendState {
    pub(super) policy: u8,
    pub(super) cap: u8,
    pub(super) key_steps: Option<Vec<Step>>,
    pub(super) on_ok: Option<ActionsId>,
    pub(super) on_err: Option<ActionsId>,
    pub(super) on_settled: Option<ActionsId>,
    pub(super) last_outcome: Option<bool>,
    pub(super) faulted: bool,
    pub(super) settled_key: Option<String>,
    pub(super) state_cell: usize,
    pub(super) gen: i64,
}

impl SlateSendState {
    pub(super) fn phase(
        &self,
        kind: u8,
        active_keys: &[Option<String>],
        waiting_keys: &[Option<String>],
        held_keys: &[Option<String>],
    ) -> Option<bool> {
        let active_or_held = active_keys.len() + held_keys.len();
        let waiting = waiting_keys.len();
        let is_active = active_or_held > 0 || waiting > 0;
        Some(match kind {
            0 => !is_active && self.last_outcome.is_none(), // .idle
            1 => is_active,                                 // .pending
            2 => self.last_outcome == Some(true),           // .ok
            3 => self.last_outcome == Some(false),          // .failed
            4 => self.faulted,                              // .faulted
            5 => match self.policy {
                POLICY_EXCLUSIVE => is_active,
                POLICY_QUEUE => waiting >= self.cap as usize,
                POLICY_LATEST => false,
                POLICY_PARALLEL => active_or_held >= self.cap as usize,
                _ => false,
            }, // .at_capacity
            _ => return None,
        })
    }

    pub(super) fn phase_keyed(
        &self,
        kind: u8,
        key: &str,
        active_keys: &[Option<String>],
        waiting_keys: &[Option<String>],
        held_keys: &[Option<String>],
    ) -> Option<bool> {
        let active_or_held = active_keys.len() + held_keys.len();
        let waiting = waiting_keys.len();
        let has_key = |list: &[Option<String>]| list.iter().any(|k| k.as_deref() == Some(key));
        Some(match kind {
            0 => has_key(active_keys) || has_key(waiting_keys) || has_key(held_keys), // .pending(k)
            1 => self.last_outcome == Some(true) && self.settled_key.as_deref() == Some(key), // .ok(k)
            2 => match self.policy {
                POLICY_QUEUE => waiting >= self.cap as usize && !has_key(waiting_keys),
                POLICY_EXCLUSIVE => active_or_held > 0 || waiting > 0,
                POLICY_LATEST => false,
                POLICY_PARALLEL => active_or_held >= self.cap as usize,
                _ => false,
            }, // .at_capacity(k)
            _ => return None,
        })
    }
}

#[derive(Clone)]
pub(super) enum HeldSlateTarget {
    Send {
        index: usize,
        ok: bool,
        reply: Answer,
        sent_args: Vec<Value>,
        key: Option<String>,
    },
    Load {
        index: usize,
        ok: bool,
        reply: Answer,
    },
}

#[derive(Clone)]
pub(super) struct HeldSlateSettlement {
    pub(super) target: HeldSlateTarget,
}

pub(super) struct SlateState {
    pub(super) loads: Vec<SlateLoadState>,
    pub(super) sends: Vec<SlateSendState>,
    pub(super) held: VecDeque<HeldSlateSettlement>,
    pub(super) hidden_paused: bool,
    pub(super) retired: bool,
    pub(super) mount_hooks: Vec<ActionsId>,
    pub(super) mount_hooks_ran: bool,
}

impl SlateState {
    pub(super) fn init(
        plan: &Plan,
        used: &crate::Counts,
        lower: fn(&[u8]) -> Result<Vec<Step>, String>,
        graph: &mut Bindings<Value, Vec<Step>, Destination>,
        core: &mut CoreSession,
    ) -> Result<Option<Box<Self>>, String> {
        if !uses_slate_runtime(plan, used) {
            return Ok(None);
        }
        let mut loads = Vec::with_capacity(plan.resources.len());
        for i in 0..plan.resources.len() {
            let cell = graph
                .source(core, Value::Int(0))
                .map_err(|e| format!("{e:?}"))? as usize;
            let row = plan.load_settlement_for(0, ResourcesId(i as u32));
            loads.push(SlateLoadState {
                enabled: false,
                in_flight: false,
                failed: false,
                payload: None,
                faulted: false,
                keep: row.is_some_and(|r| r.keep),
                keep_cache: None,
                last_args: None,
                on_ok: row.and_then(|r| r.on_ok),
                on_err: row.and_then(|r| r.on_err),
                on_settled: row.and_then(|r| r.on_settled),
                state_cell: cell,
                gen: 0,
            });
        }
        let mut sends = Vec::with_capacity(plan.mutations.len());
        for i in 0..plan.mutations.len() {
            let cell = graph
                .source(core, Value::Int(0))
                .map_err(|e| format!("{e:?}"))? as usize;
            let row = plan.mutation_policy_for(0, MutationsId(i as u32));
            let key_steps = match row.filter(|r| r.key.len > 0) {
                Some(r) => Some(lower(plan.code(r.key))?),
                None => None,
            };
            sends.push(SlateSendState {
                policy: row.map_or(POLICY_EXCLUSIVE, |r| r.policy),
                cap: row.map_or(0, |r| r.cap),
                key_steps,
                on_ok: row.and_then(|r| r.on_ok),
                on_err: row.and_then(|r| r.on_err),
                on_settled: row.and_then(|r| r.on_settled),
                last_outcome: None,
                faulted: false,
                settled_key: None,
                state_cell: cell,
                gen: 0,
            });
        }
        let mount_hooks: Vec<ActionsId> = plan
            .mount_hooks
            .iter()
            .filter(|h| h.owner_def == 0 && h.owner.is_none())
            .map(|h| h.action)
            .collect();
        Ok(Some(Box::new(Self {
            loads,
            sends,
            held: VecDeque::new(),
            hidden_paused: false,
            retired: false,
            mount_hooks,
            mount_hooks_ran: false,
        })))
    }

    pub(super) fn held_send_counts(&self) -> BTreeMap<usize, usize> {
        let mut out = BTreeMap::new();
        for h in &self.held {
            if let HeldSlateTarget::Send { index, .. } = &h.target {
                *out.entry(*index).or_insert(0) += 1;
            }
        }
        out
    }

    pub(super) fn held_send_keys(&self, index: usize) -> Vec<Option<String>> {
        self.held
            .iter()
            .filter_map(|h| match &h.target {
                HeldSlateTarget::Send { index: i, key, .. } if *i == index => Some(key.clone()),
                _ => None,
            })
            .collect()
    }
}

/// Transactional overlay staged inside a `CoreSession::turn` and installed atomically on commit.
#[derive(Default)]
pub(super) struct SlateCandidate {
    pub(super) loads: BTreeMap<usize, SlateLoadState>,
    pub(super) sends: BTreeMap<usize, SlateSendState>,
    pub(super) send_queues: BTreeMap<usize, (Vec<Option<String>>, Vec<Option<String>>)>,
    pub(super) push_held: Vec<HeldSlateSettlement>,
    pub(super) immediate_continuation: Option<HeldSlateTarget>,
}

impl SlateCandidate {
    pub(super) fn load<'a>(
        &'a self,
        slate: &'a SlateState,
        index: usize,
    ) -> Option<&'a SlateLoadState> {
        self.loads.get(&index).or_else(|| slate.loads.get(index))
    }

    pub(super) fn send<'a>(
        &'a self,
        slate: &'a SlateState,
        index: usize,
    ) -> Option<&'a SlateSendState> {
        self.sends.get(&index).or_else(|| slate.sends.get(index))
    }

    pub(super) fn held_send_keys(&self, slate: &SlateState, index: usize) -> Vec<Option<String>> {
        let mut keys = slate.held_send_keys(index);
        for h in &self.push_held {
            if let HeldSlateTarget::Send { index: i, key, .. } = &h.target {
                if *i == index {
                    keys.push(key.clone());
                }
            }
        }
        keys
    }

    pub(super) fn stage_load_question(
        &mut self,
        state: &State,
        turn: &mut Turn<'_>,
        candidate: &mut Candidate<Value>,
        affected: &mut BTreeSet<usize>,
        resource: usize,
        question: &Question,
    ) -> Result<(), CoreFault> {
        let Some(slate) = state.slate.as_deref() else {
            return Ok(());
        };
        let Some(base) = self.load(slate, resource).cloned() else {
            return Ok(());
        };
        let mut next = base;
        next.apply_question(question);
        next.gen = next.gen.wrapping_add(1);
        let cell = next.state_cell;
        let gen = next.gen;
        self.loads.insert(resource, next);
        candidate.stage(
            &state.graph,
            turn,
            cell,
            Value::Int(gen),
            affected,
            exact_core_eval::equivalent,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_load_reply(
        &mut self,
        plan: &Plan,
        state: &State,
        turn: &mut Turn<'_>,
        candidate: &mut Candidate<Value>,
        affected: &mut BTreeSet<usize>,
        resource: usize,
        answer: &Answer,
        hold: bool,
    ) -> Result<(), CoreFault> {
        let Some(slate) = state.slate.as_deref() else {
            return Ok(());
        };
        let Some(base) = self.load(slate, resource).cloned() else {
            return Ok(());
        };
        let mut next = base;
        next.apply_reply(answer);
        next.gen = next.gen.wrapping_add(1);
        let cell = next.state_cell;
        let gen = next.gen;
        self.loads.insert(resource, next);
        if let Some(row) = plan.load_settlement_for(0, ResourcesId(resource as u32)) {
            let has_handlers =
                row.on_ok.is_some() || row.on_err.is_some() || row.on_settled.is_some();
            if has_handlers {
                let target = HeldSlateTarget::Load {
                    index: resource,
                    ok: answer.is_ok(),
                    reply: answer.clone(),
                };
                if hold {
                    self.push_held.push(HeldSlateSettlement { target });
                } else {
                    self.immediate_continuation = Some(target);
                }
            }
        }
        candidate.stage(
            &state.graph,
            turn,
            cell,
            Value::Int(gen),
            affected,
            exact_core_eval::equivalent,
        )
    }

    pub(super) fn stage_mutations(
        &mut self,
        state: &State,
        turn: &mut Turn<'_>,
        candidate: &mut Candidate<Value>,
        affected: &mut BTreeSet<usize>,
        effects: &MutationEffects,
        hold: bool,
    ) -> Result<(), CoreFault> {
        let Some(slate) = state.slate.as_deref() else {
            return Ok(());
        };
        let mut bumped = BTreeSet::new();
        for (index, active_keys, waiting_keys) in &effects.queue_states {
            self.send_queues
                .insert(*index, (active_keys.clone(), waiting_keys.clone()));
            bumped.insert(*index);
        }
        if let Some(LandedSlateMutation {
            index,
            concluded,
            ok,
            reply,
            sent_args,
            key,
            ..
        }) = &effects.landed_slate
        {
            if *concluded {
                if let Some(mut next) = self.send(slate, *index).cloned() {
                    next.last_outcome = Some(*ok);
                    next.faulted = false;
                    next.settled_key = key.clone();
                    self.sends.insert(*index, next);
                    bumped.insert(*index);
                }
                let target = HeldSlateTarget::Send {
                    index: *index,
                    ok: *ok,
                    reply: reply.clone(),
                    sent_args: sent_args.clone(),
                    key: key.clone(),
                };
                if hold {
                    self.push_held.push(HeldSlateSettlement { target });
                } else {
                    self.immediate_continuation = Some(target);
                }
            } else {
                // Superseded out-of-order parallel reply (`concluded == false`):
                // leave `last_outcome`, `faulted`, and `settled_key` completely untouched!
                bumped.insert(*index);
            }
        }
        for index in bumped {
            if let Some(mut next) = self.send(slate, index).cloned() {
                next.gen = next.gen.wrapping_add(1);
                let cell = next.state_cell;
                let gen = next.gen;
                self.sends.insert(index, next);
                candidate.stage(
                    &state.graph,
                    turn,
                    cell,
                    Value::Int(gen),
                    affected,
                    exact_core_eval::equivalent,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn install(self, slate: &mut SlateState) {
        for (i, load) in self.loads {
            if let Some(slot) = slate.loads.get_mut(i) {
                *slot = load;
            }
        }
        for (i, send) in self.sends {
            if let Some(slot) = slate.sends.get_mut(i) {
                *slot = send;
            }
        }
        for held in self.push_held {
            slate.held.push_back(held);
        }
    }
}

pub(super) fn apply_boot_question(state: &mut State, resource: usize, question: Option<&Question>) {
    let Some(slate) = state.slate.as_deref_mut() else {
        return;
    };
    let Some(load) = slate.loads.get_mut(resource) else {
        return;
    };
    if let Some(q) = question {
        load.apply_question(q);
    }
}

fn build_sent_record(plan: &Plan, param_ty: exact_plan::TypesId, sent_args: &[Value]) -> Value {
    let ty = plan.type_(param_ty);
    if ty.fields.len as usize == sent_args.len() {
        Value::record(sent_args.to_vec())
    } else if ty.fields.len == 1
        && plan.str(plan.field(exact_plan::FieldsId(ty.fields.start)).name) == "_unit"
    {
        Value::record(vec![Value::Bool(true)])
    } else {
        Value::record(sent_args.to_vec())
    }
}

fn send_handler_params(
    plan: &Plan,
    aid: ActionsId,
    primary_val: Option<Value>,
    sent_args: &[Value],
) -> Vec<Value> {
    let row = plan.action(aid);
    let n = row.params.len as usize;
    let mut out = Vec::with_capacity(n);
    match (primary_val, n) {
        (_, 0) => {}
        (Some(val), 1) => out.push(val),
        (Some(val), 2) => {
            out.push(val);
            let p1 = plan.param(row.params.iter().nth(1).expect("second param"));
            out.push(build_sent_record(plan, p1.ty, sent_args));
        }
        (None, 1) => {
            let p0 = plan.param(row.params.iter().next().expect("first param"));
            out.push(build_sent_record(plan, p0.ty, sent_args));
        }
        _ => {}
    }
    out
}

fn load_handler_params(plan: &Plan, aid: ActionsId, primary_val: Option<Value>) -> Vec<Value> {
    let n = plan.action(aid).params.len as usize;
    match (primary_val, n) {
        (Some(val), 1) => vec![val],
        _ => Vec::new(),
    }
}

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    /// Pause Slate L1/Step 3/L2 settlement continuations (`HiddenPaused`, `LLP 1229.002` D4).
    /// Incoming transport replies still run L0 immediately and hold `(L1, Step 3, L2)` losslessly.
    pub fn pause_slate_session(&mut self) {
        if let Some(slate) = self.state.as_mut().and_then(|s| s.slate.as_deref_mut()) {
            slate.hidden_paused = true;
        }
    }

    /// Resume Slate settlement continuations and drain held `(L1, Step 3, L2)` entries FIFO
    /// when no `ReconcileBarrier` is active (`LLP 1229.002` D4/D5.3).
    pub fn resume_slate_session(&mut self) -> Result<Vec<SlotsId>, ActionError> {
        if let Some(slate) = self.state.as_mut().and_then(|s| s.slate.as_deref_mut()) {
            slate.hidden_paused = false;
        }
        self.drain_held_slate_continuations()
    }

    /// Retire this Slate session/frame: drop held `(L1, Step 3, L2)` continuations cleanly
    /// without running them and drop unsent waiting Slate sends (`LLP 1229.002` D4).
    pub fn retire_slate_session(&mut self) {
        if let Some(state) = self.state.as_mut() {
            if let Some(slate) = state.slate.as_deref_mut() {
                slate.retired = true;
                slate.held.clear();
            }
            if DATA {
                if let Some(data) = state.data.as_mut() {
                    data.clear_slate_waiting();
                }
            }
        }
    }

    /// Number of Slate `(L1, Step 3, L2)` continuations currently held behind `HiddenPaused`
    /// or `ReconcileBarrier`.
    pub fn slate_held_count(&self) -> usize {
        self.state
            .as_ref()
            .and_then(|s| s.slate.as_deref())
            .map_or(0, |s| s.held.len())
    }

    /// Read a Slate load phase (`0=idle, 1=pending, 2=refreshing, 3=fresh, 4=failed, 5=stale, 6=loading, 7=faulted`).
    pub fn slate_load_phase(&self, index: usize, kind: u8) -> Option<bool> {
        self.state
            .as_ref()?
            .slate
            .as_deref()?
            .loads
            .get(index)?
            .phase(kind)
    }

    /// Read a Slate load's `.current` (`Option<Value>`, never populated from `else F`).
    pub fn slate_load_current(&self, index: usize) -> Option<Value> {
        self.state
            .as_ref()?
            .slate
            .as_deref()?
            .loads
            .get(index)?
            .payload
            .clone()
    }

    /// Read a Slate send phase (`0=idle, 1=pending, 2=ok, 3=failed, 4=faulted, 5=at_capacity`).
    pub fn slate_send_phase(&self, index: usize, kind: u8) -> Option<bool> {
        let state = self.state.as_ref()?;
        let slate = state.slate.as_deref()?;
        let send = slate.sends.get(index)?;
        let (_, active_keys, waiting_keys) = if DATA {
            state
                .data
                .as_ref()
                .map_or((0, Vec::new(), Vec::new()), |d| {
                    d.mutation_queue_state(index)
                })
        } else {
            (0, Vec::new(), Vec::new())
        };
        let held_keys = slate.held_send_keys(index);
        send.phase(kind, &active_keys, &waiting_keys, &held_keys)
    }

    /// Read a keyed Slate send predicate (`0=pending(k), 1=ok(k), 2=at_capacity(k)`).
    pub fn slate_send_phase_keyed(&self, index: usize, kind: u8, key: &str) -> Option<bool> {
        let state = self.state.as_ref()?;
        let slate = state.slate.as_deref()?;
        let send = slate.sends.get(index)?;
        let (_, active_keys, waiting_keys) = if DATA {
            state
                .data
                .as_ref()
                .map_or((0, Vec::new(), Vec::new()), |d| {
                    d.mutation_queue_state(index)
                })
        } else {
            (0, Vec::new(), Vec::new())
        };
        let held_keys = slate.held_send_keys(index);
        send.phase_keyed(kind, key, &active_keys, &waiting_keys, &held_keys)
    }

    pub(super) fn is_slate_retired(&self) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.slate.as_deref())
            .is_some_and(|s| s.retired)
    }

    /// Execute declared root `on mount:` hooks once on mount, each in its own nested rollbackable
    /// turn (`LLP 1229.005` D3.3). Deferred while `ReconcileBarrier` is active.
    pub(super) fn run_slate_mount_hooks(&mut self) {
        if self.is_reconcile_barrier_active() || self.is_slate_retired() {
            return;
        }
        let hooks = {
            let Some(slate) = self.state.as_mut().and_then(|s| s.slate.as_deref_mut()) else {
                return;
            };
            if slate.mount_hooks_ran || slate.mount_hooks.is_empty() {
                return;
            }
            slate.mount_hooks_ran = true;
            slate.mount_hooks.clone()
        };
        for aid in hooks {
            if self.is_slate_retired() {
                break;
            }
            let _ = self.invoke_slate_l1_pair(Some((aid, Vec::new())), None);
        }
    }

    /// Drain held Slate `(L1, Step 3, L2)` continuations in FIFO order once BOTH
    /// `hidden_paused == false` AND `pending_reconcile.is_none()` (`LLP 1229.002` D4/D5.3).
    pub(super) fn drain_held_slate_continuations(&mut self) -> Result<Vec<SlotsId>, ActionError> {
        if self.is_reconcile_barrier_active() {
            return Ok(Vec::new());
        }
        let mut writes = Vec::new();
        loop {
            let next = {
                let Some(slate) = self.state.as_mut().and_then(|s| s.slate.as_deref_mut()) else {
                    break;
                };
                if slate.hidden_paused || slate.retired {
                    break;
                }
                slate.held.pop_front()
            };
            let Some(entry) = next else {
                break;
            };
            // Re-publish phase cell for the released held slot even if L1/L2 are empty.
            if let HeldSlateTarget::Send { index, .. } = &entry.target {
                let _ = self.bump_slate_send_cell(*index);
            }
            self.run_slate_continuation(&mut writes, entry.target);
        }
        writes.sort_unstable();
        writes.dedup();
        Ok(writes)
    }

    pub(super) fn run_slate_continuation(
        &mut self,
        writes: &mut Vec<SlotsId>,
        target: HeldSlateTarget,
    ) {
        if self.is_slate_retired() {
            return;
        }
        match target {
            HeldSlateTarget::Send {
                index,
                ok,
                reply,
                sent_args,
                ..
            } => {
                let (primary_id, on_settled) = {
                    let Some(send) = self
                        .state
                        .as_ref()
                        .and_then(|s| s.slate.as_deref())
                        .and_then(|s| s.sends.get(index))
                    else {
                        return;
                    };
                    (if ok { send.on_ok } else { send.on_err }, send.on_settled)
                };
                // Step 2 (`L1`): run `on_ok`/`on_err` + `on_settled` together in one nested
                // rollbackable turn. Fault rolls back L1 only and sets `.faulted = true`;
                // `abort` rolls back L1 only and leaves `.faulted = false`.
                if primary_id.is_some() || on_settled.is_some() {
                    let primary = primary_id.map(|aid| {
                        let primary_val = match &reply {
                            Ok(v) => v.clone(),
                            Err(f) => f.value().clone(),
                        };
                        let params =
                            send_handler_params(&self.plan, aid, Some(primary_val), &sent_args);
                        (aid, params)
                    });
                    let settled = on_settled.map(|aid| {
                        let params = send_handler_params(&self.plan, aid, None, &sent_args);
                        (aid, params)
                    });
                    match self.invoke_slate_l1_pair(primary, settled) {
                        Ok(l1_writes) => writes.extend(l1_writes),
                        Err(ActionError::Trap(Trap::TurnAborted { .. })) => {
                            // `abort` inside L1 rolls back L1 only and leaves `.faulted = false`.
                        }
                        Err(_) => {
                            let _ = self.set_slate_send_faulted(index, true);
                        }
                    }
                }
                // Step 3: if retired during L1 structural reconcile, skip Step 4 (L2).
                if self.is_slate_retired() {
                    return;
                }
                // Step 4 (`L2`): post-L1 refreshes (ONLY on L0 ok, even if L1 rolled back!)
                // + same-turn promotion of next waiting queue/latest entry (on either L0 ok or err).
                let mut l2_refresh = BTreeSet::new();
                if ok {
                    for id in self.plan.mutations[index].refreshes.iter() {
                        l2_refresh.insert(self.plan.mutation_refreshe(id).resource.0 as usize);
                    }
                }
                let promote = if DATA {
                    self.state.as_ref().is_some_and(|s| {
                        let has_waiting = s.data.as_ref().is_some_and(|d| d.waiting(index) > 0);
                        let active_empty = s
                            .data
                            .as_ref()
                            .is_some_and(|d| d.mutation_queue_state(index).0 == 0);
                        let held_empty = s
                            .slate
                            .as_deref()
                            .is_none_or(|sl| sl.held_send_keys(index).is_empty());
                        has_waiting && active_empty && held_empty
                    })
                } else {
                    false
                };
                if !l2_refresh.is_empty() || promote {
                    if let Ok(l2_writes) = self.settle(
                        &Context::default(),
                        |_, _| {
                            Ok(ActionIntents {
                                refresh: l2_refresh,
                                head: promote.then_some(index),
                                ..Default::default()
                            })
                        },
                        |_, _| Ok(()),
                    ) {
                        writes.extend(l2_writes);
                    }
                }
            }
            HeldSlateTarget::Load { index, ok, reply } => {
                let (primary_id, on_settled) = {
                    let Some(load) = self
                        .state
                        .as_ref()
                        .and_then(|s| s.slate.as_deref())
                        .and_then(|s| s.loads.get(index))
                    else {
                        return;
                    };
                    (if ok { load.on_ok } else { load.on_err }, load.on_settled)
                };
                if primary_id.is_some() || on_settled.is_some() {
                    let primary = primary_id.map(|aid| {
                        let primary_val = match &reply {
                            Ok(v) => v.clone(),
                            Err(f) => f.value().clone(),
                        };
                        let params = load_handler_params(&self.plan, aid, Some(primary_val));
                        (aid, params)
                    });
                    let settled = on_settled.map(|aid| (aid, Vec::new()));
                    match self.invoke_slate_l1_pair(primary, settled) {
                        Ok(l1_writes) => writes.extend(l1_writes),
                        Err(ActionError::Trap(Trap::TurnAborted { .. })) => {}
                        Err(_) => {
                            let _ = self.set_slate_load_faulted(index, true);
                        }
                    }
                }
            }
        }
    }

    /// Evaluate 1 or 2 Slate settlement/mount actions (`on_ok`/`on_err` + `on_settled`) as a single
    /// atomic nested rollbackable turn (`non_interactive = true`).
    fn invoke_slate_l1_pair(
        &mut self,
        first: Option<(ActionsId, Vec<Value>)>,
        second: Option<(ActionsId, Vec<Value>)>,
    ) -> Result<Vec<SlotsId>, ActionError> {
        if SELECT & crate::STATEFUL == 0 {
            return Err(ActionError::MissingRouter);
        }
        let plan = self.plan.clone();
        let state = self.state.as_mut().ok_or(ActionError::MissingRouter)?;
        state.next_collection_turn = state.next_collection_turn.wrapping_add(1);
        let turn_id = state.next_collection_turn;
        let mut l1_changes: BTreeMap<usize, Value> = BTreeMap::new();
        let mut combined = ActionIntents {
            non_interactive: true,
            ..ActionIntents::default()
        };
        let mut collection_writes = Vec::new();
        let mut draw_order = 0u16;

        for (aid, params) in first.into_iter().chain(second) {
            let row = plan
                .actions
                .get(aid.0 as usize)
                .ok_or(ActionError::UnknownAction(aid))?;
            if params.len() != row.params.len as usize {
                return Err(ActionError::Arity {
                    action: plan.str(row.name).into(),
                    expected: row.params.len as usize,
                    actual: params.len(),
                });
            }
            for (pid, value) in row.params.iter().zip(&params) {
                let param = plan.param(pid);
                let name = plan.str(param.name);
                check_value(&plan, param.ty, value, name.starts_with('@'))
                    .map_err(|e| ActionError::argument(e, plan.str(row.name), name))?;
            }
            let mut scope = Image::<DATA>::new(state, &l1_changes);
            scope.params = &params;
            scope.allowed = Some((&plan, row.writes));
            scope.collection_turn_id = turn_id;
            scope.collection_draw_order = draw_order;
            let eval_res = eval(state.run, &state.actions[aid.0 as usize], &plan, &mut scope)
                .map_err(ActionError::Trap);
            if let Err(err) = eval_res {
                if let Some(port) = &state.collection_port {
                    port.borrow_mut().rollback_draws(turn_id);
                }
                return Err(err);
            }
            if DATA {
                for send in &scope.sends {
                    if let Err(trap) = send.check_arguments() {
                        if let Some(port) = &state.collection_port {
                            port.borrow_mut().rollback_draws(turn_id);
                        }
                        return Err(ActionError::Trap(trap));
                    }
                }
            }
            let Image {
                writes: scope_writes,
                journal: scope_journal,
                refresh: scope_refresh,
                sends: scope_sends,
                commands: scope_commands,
                did_reset: scope_did_reset,
                collection_writes: scope_col_writes,
                collection_draw_order: next_draw_order,
                ..
            } = scope;
            draw_order = next_draw_order;
            for (slot_id, val) in &scope_writes {
                let srow = plan.slot(*slot_id);
                if let Err(e) = check_value(&plan, srow.ty, val, false) {
                    if let Some(port) = &state.collection_port {
                        port.borrow_mut().rollback_draws(turn_id);
                    }
                    return Err(ActionError::write(e, plan.str(srow.name)));
                }
                if srow.owner.is_none() {
                    l1_changes.insert(slot_id.0 as usize, val.clone());
                }
            }
            combined.writes.extend(scope_writes);
            combined.journal.extend(scope_journal);
            combined.refresh.extend(scope_refresh);
            combined.sends.extend(scope_sends);
            combined.commands.extend(scope_commands);
            combined.did_reset |= scope_did_reset;
            collection_writes.extend(scope_col_writes);
        }
        if !collection_writes.is_empty() {
            let persist_writes: Vec<(SlotsId, Value)> = combined
                .writes
                .iter()
                .filter(|(slot_id, _)| plan.slot(*slot_id).persist)
                .cloned()
                .collect();
            let collection = collection_writes[0].collection;
            let fallback_intents = combined.clone();
            return self.settle_with_collection(
                &Context::default(),
                |_, _| Ok(combined),
                |_, _| Ok(()),
                None,
                Some(hooks::StagedCollectionEdit {
                    turn_id,
                    collection,
                    writes: collection_writes,
                    persist_writes,
                    fallback_intents,
                }),
            );
        }
        self.settle(&Context::default(), |_, _| Ok(combined), |_, _| Ok(()))
    }

    fn set_slate_send_faulted(&mut self, index: usize, faulted: bool) -> Result<(), ActionError> {
        self.settle(
            &Context::default(),
            |_, _| {
                Ok(ActionIntents {
                    slate_send_faulted: Some((index, faulted)),
                    ..Default::default()
                })
            },
            |_, _| Ok(()),
        )
        .map(drop)
    }

    fn set_slate_load_faulted(&mut self, index: usize, faulted: bool) -> Result<(), ActionError> {
        self.settle(
            &Context::default(),
            |_, _| {
                Ok(ActionIntents {
                    slate_load_faulted: Some((index, faulted)),
                    ..Default::default()
                })
            },
            |_, _| Ok(()),
        )
        .map(drop)
    }

    fn bump_slate_send_cell(&mut self, index: usize) -> Result<(), ActionError> {
        self.settle(
            &Context::default(),
            |_, _| {
                Ok(ActionIntents {
                    slate_bump_send: Some(index),
                    ..Default::default()
                })
            },
            |_, _| Ok(()),
        )
        .map(drop)
    }
}

impl<const SELECT: u32> Session<true, SELECT> {
    /// Returns `true` if `cap` targets a Slate `mutation_policies` or `load_settlements` row.
    pub(super) fn is_slate_work(&self, cap: Capability) -> bool {
        if self.state.as_ref().and_then(|s| s.slate.as_ref()).is_none() {
            return false;
        }
        match self.work_target(cap) {
            Some(Target::Mutation { index, .. }) => self
                .plan
                .mutation_policy_for(0, MutationsId(index as u32))
                .is_some(),
            Some(Target::Resource(index)) => self
                .plan
                .load_settlement_for(0, ResourcesId(index as u32))
                .is_some(),
            _ => false,
        }
    }
}
