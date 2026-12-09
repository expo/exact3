use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::{BTreeSet, VecDeque};
use alloc::rc::Rc;
use exact_plan::slate_tables::{POLICY_EXCLUSIVE, POLICY_LATEST, POLICY_PARALLEL, POLICY_QUEUE};
use exact_plan::{MutationMode, MutationsId, SlotsId};

mod due;
pub(super) use due::Deadlines;

const OUTSTANDING: usize = 64;

#[derive(Clone)]
pub struct Send {
    pub pc: usize,
    pub index: usize,
    pub source: exact_plan::StrId,
    pub args: Vec<Value>,
    pub key: Option<String>,
}

/// Outcome of a Slate `mutation_policies` reply observed at Step 1 (`L0`) so the session
/// can execute exact 5-step settlement (`L0 -> L1 -> Step 3 -> L2 -> Projection`).
#[derive(Clone)]
pub struct LandedSlateMutation {
    pub index: usize,
    pub seq: u64,
    pub concluded: bool,
    pub ok: bool,
    pub reply: Answer,
    pub sent_args: Vec<Value>,
    pub key: Option<String>,
    pub has_waiting: bool,
}

impl Send {
    /// Validation follows execution of the whole body, before any request or write lands.
    pub fn check_arguments(&self) -> Result<(), Trap> {
        super::arguments(&self.args, Some(self.pc))
    }
}

/// A send waiting or starting: its fetch row, its request (none when it cannot be
/// assembled) and its number among all sends.
#[derive(Clone)]
#[cfg_attr(debug_assertions, derive(Debug))]
struct Pending {
    source: exact_plan::StrId,
    fetch: Option<usize>,
    work: Result<Work, Failure>,
    args: Vec<Value>,
    key: Option<String>,
    seq: u64,
}

/// Committed work due at the same clock runs by kind, then by index.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Due {
    Then(usize),
    Queue(usize),
    Timer(usize),
    Poll(usize),
    LiveTime,
}

/// Only the host-send root includes the call encoder in a product.
#[inline(never)]
fn host_call(target: &str, source: &str, args: Vec<Value>) -> Work {
    Work::Call(Call {
        target: target.into(),
        source: source.into(),
        args: Value::list(args).to_bytes(),
    })
}

#[derive(Clone, Default)]
#[cfg_attr(debug_assertions, derive(Debug))]
pub(crate) struct Mutation {
    active: Vec<(Capability, u64, Vec<Value>, Option<String>)>,
    waiting: VecDeque<Rc<Pending>>,
    follow: bool,
    slate: bool,
    armed: Option<(u64, Due)>,
    deferred: bool,
    concluded: u64,
    failure: Option<Failure>,
}

impl Mutation {
    /// A send concluded: a newer conclusion stands in parallel mode, any in the others.
    fn conclude(&mut self, parallel: bool, seq: u64, failure: Option<Failure>) -> bool {
        let newest = !parallel || seq >= self.concluded;
        if newest {
            self.concluded = seq;
            self.failure = failure;
        }
        newest
    }

    #[cfg(not(exact_core_no_std))]
    pub(crate) fn canonical_encode(&self, ticket_map: &mut BTreeMap<u64, u64>, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.active.len() as u64).to_le_bytes());
        for (cap, _, _, _) in &self.active {
            let next = ticket_map.len() as u64;
            let mapped = *ticket_map.entry(cap.ticket()).or_insert(next);
            out.extend_from_slice(&mapped.to_le_bytes());
        }
        out.extend_from_slice(&(self.waiting.len() as u64).to_le_bytes());
        for pending in &self.waiting {
            out.extend_from_slice(&pending.source.0.to_le_bytes());
            out.push(u8::from(pending.work.is_ok()));
        }
        out.push(u8::from(self.follow));
        out.push(u8::from(self.armed.is_some()));
        out.push(u8::from(self.deferred));
        match &self.failure {
            None => out.push(0),
            Some(f) => {
                out.push(1);
                let bytes = f.0.to_bytes();
                out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                out.extend_from_slice(&bytes);
            }
        }
    }
}

#[derive(Default)]
pub struct MutationChanges {
    rows: BTreeMap<usize, Mutation>,
    opens: Vec<(usize, Pending)>,
    opening: BTreeMap<usize, usize>,
    drops: Vec<Capability>,
    refresh_writers: BTreeMap<usize, usize>,
    assigned: BTreeSet<usize>,
    sent: u64,
    pub value: Option<(SlotsId, Value)>,
    pub refresh: Vec<usize>,
    pub landed_slate: Option<LandedSlateMutation>,
}

impl MutationChanges {
    pub fn flags(&self) -> impl Iterator<Item = (usize, bool, Option<Failure>)> + '_ {
        self.rows.iter().map(|(&i, row)| {
            (
                i,
                !row.active.is_empty() || !row.waiting.is_empty() || self.opening.contains_key(&i),
                row.failure.clone(),
            )
        })
    }

    pub fn queue_states(&self) -> Vec<(usize, Vec<Option<String>>, Vec<Option<String>>)> {
        self.rows
            .iter()
            .map(|(&i, row)| {
                let mut active_keys: Vec<Option<String>> =
                    row.active.iter().map(|(_, _, _, k)| k.clone()).collect();
                for (oi, pending) in &self.opens {
                    if *oi == i && !self.assigned.contains(&i) {
                        active_keys.push(pending.key.clone());
                    }
                }
                let waiting_keys: Vec<Option<String>> =
                    row.waiting.iter().map(|p| p.key.clone()).collect();
                (i, active_keys, waiting_keys)
            })
            .collect()
    }

    /// Each unsettled send is a writer of its declared refresh targets. A
    /// failure reconciles only targets whose last writer has gone.
    fn adjust_refreshes<const S: bool, const C: bool, const M: bool>(
        &mut self,
        data: &Data<S, C, M>,
        plan: &Plan,
        index: usize,
        delta: isize,
        ended: Option<bool>,
    ) -> Result<(), CoreFault> {
        if delta != 0 {
            for id in plan.mutations[index].refreshes.iter() {
                let resource = plan.mutation_refreshe(id).resource.0 as usize;
                let count = self
                    .refresh_writers
                    .entry(resource)
                    .or_insert_with(|| data.refresh_count(resource));
                *count = count
                    .checked_add_signed(delta)
                    .ok_or(CoreFault::InvalidPlan)?;
                // Slate mutations NEVER refresh on remote L0 failure (`LLP 1229.002` D2.1 Step 4).
                // Legacy non-Slate mutations retain last-writer failure reconciliation (`door_tests`).
                let is_slate = plan
                    .mutation_policy_for(0, MutationsId(index as u32))
                    .is_some();
                if ended == Some(true) || (!is_slate && ended == Some(false) && *count == 0) {
                    self.refresh.push(resource);
                }
            }
        }
        Ok(())
    }
}

impl<const SENDS: bool, const CALLS: bool, const MEMBERS: bool> Data<SENDS, CALLS, MEMBERS> {
    fn refresh_count(&self, resource: usize) -> usize {
        #[cfg(all(test, debug_assertions))]
        self.refresh_reads.set(self.refresh_reads.get() + 1);
        self.refresh_writers[resource]
    }

    /// Removes a spent send and returns its number.
    pub(crate) fn remove_mutation(&mut self, index: usize, cap: Capability) -> u64 {
        let active = &mut self.mutations[index].active;
        let seq = active
            .iter()
            .find(|(live, _, _, _)| *live == cap)
            .map_or(0, |a| a.1);
        active.retain(|(live, _, _, _)| *live != cap);
        seq
    }

    pub(crate) fn mutation_queue_state(
        &self,
        index: usize,
    ) -> (usize, Vec<Option<String>>, Vec<Option<String>>) {
        let Some(row) = self.mutations.get(index) else {
            return (0, Vec::new(), Vec::new());
        };
        let active_keys = row.active.iter().map(|(_, _, _, k)| k.clone()).collect();
        let waiting_keys = row.waiting.iter().map(|p| p.key.clone()).collect();
        (row.active.len(), active_keys, waiting_keys)
    }

    pub(crate) fn due(&self) -> Option<(f64, Due)> {
        let (at, due) = self.due.first()?;
        Some((f64::from_bits(at), due))
    }

    pub(crate) fn defer(&mut self, index: usize, deferred: bool) -> bool {
        let row = &mut self.mutations[index];
        if row.deferred == deferred || (deferred && row.armed.is_none()) {
            return false;
        }
        row.deferred = deferred;
        self.due.set(index, if deferred { None } else { row.armed });
        true
    }

    pub(crate) fn waiting(&self, index: usize) -> usize {
        self.mutations[index].waiting.len()
    }

    pub(crate) fn set_follow(&mut self, index: usize, armed: bool, now: f64) {
        let mut row = core::mem::take(&mut self.mutations[index]);
        row.follow = armed;
        self.install_row(index, row, now);
    }

    pub(crate) fn install_row(&mut self, index: usize, mut row: Mutation, now: f64) {
        let desired = if row.follow {
            Some(Due::Then(index))
        } else if !row.slate && row.active.is_empty() && !row.waiting.is_empty() {
            Some(Due::Queue(index))
        } else {
            None
        };
        let old = row.armed;
        if old.map(|(_, work)| work) != desired {
            row.armed = desired.map(|work| (now.max(0.).to_bits(), work));
            if !row.deferred {
                self.due.set(index, row.armed);
            }
        }
        self.mutations[index] = row;
    }

    pub(crate) fn clear_slate_waiting(&mut self) {
        for row in &mut self.mutations {
            if row.slate {
                row.waiting.clear();
            }
        }
    }

    #[cfg(test)]
    pub fn mutations(
        &self,
        plan: &Plan,
        sends: Vec<Send>,
        assigned: BTreeSet<usize>,
        head: Option<usize>,
        landed: Option<(Capability, Answer)>,
    ) -> Result<MutationChanges, CoreFault> {
        self.mutations_with_held(plan, sends, assigned, head, landed, &BTreeMap::new())
    }

    pub fn mutations_with_held(
        &self,
        plan: &Plan,
        sends: Vec<Send>,
        assigned: BTreeSet<usize>,
        head: Option<usize>,
        landed: Option<(Capability, Answer)>,
        held: &BTreeMap<usize, usize>,
    ) -> Result<MutationChanges, CoreFault> {
        let mut result = MutationChanges {
            sent: self.sent,
            ..MutationChanges::default()
        };
        for &(target, seq, ref cause) in self.pending_failures() {
            let Target::Mutation { index, .. } = target else {
                continue;
            };
            result.adjust_refreshes(self, plan, index, -1, Some(false))?;
            let mut candidate = result
                .rows
                .remove(&index)
                .unwrap_or_else(|| self.mutations[index].clone());
            candidate.conclude(
                plan.mutations[index].mode == MutationMode::Parallel,
                seq,
                Some(cause.clone()),
            );
            result.rows.insert(index, candidate);
        }
        if let Some((cap, value)) = landed {
            let Some(Target::Mutation { index, .. }) = self.target(cap) else {
                return Err(CoreFault::InvalidPlan);
            };
            let row = &plan.mutations[index];
            let slate_policy = plan.mutation_policy_for(0, MutationsId(index as u32));
            let mut candidate = result
                .rows
                .remove(&index)
                .unwrap_or_else(|| self.mutations[index].clone());
            let (seq, sent_args, key) = candidate
                .active
                .iter()
                .find(|(live, _, _, _)| *live == cap)
                .map(|a| (a.1, a.2.clone(), a.3.clone()))
                .ok_or(CoreFault::InvalidPlan)?;
            candidate.active.retain(|(live, _, _, _)| *live != cap);
            let is_parallel = slate_policy.map_or(row.mode == MutationMode::Parallel, |p| {
                p.policy == POLICY_PARALLEL
            });
            // Gate `then`, `value`, and `refreshes` strictly on `conclude() == true` so late
            // superseded parallel replies are true no-ops (`LLP 1229.002` D2.4).
            let newest = candidate.conclude(is_parallel, seq, value.as_ref().err().cloned());
            if let Some(_policy) = slate_policy {
                candidate.slate = true;
                if newest {
                    result.value = value
                        .as_ref()
                        .ok()
                        .map(|answer| (row.slot, Value::some(answer.clone())));
                }
                result.landed_slate = Some(LandedSlateMutation {
                    index,
                    seq,
                    concluded: newest,
                    ok: value.is_ok(),
                    reply: value,
                    sent_args,
                    key,
                    has_waiting: !candidate.waiting.is_empty(),
                });
                // Slate refreshes execute in Step 4 (`L2`) against post-L1 committed state.
                result.adjust_refreshes(self, plan, index, -1, Some(false))?;
            } else {
                if newest {
                    candidate.follow |= value.is_ok() && row.then.is_some();
                    result.value = value
                        .as_ref()
                        .ok()
                        .map(|answer| (row.slot, Value::some(answer.clone())));
                }
                result.adjust_refreshes(self, plan, index, -1, Some(newest && value.is_ok()))?;
            }
            result.rows.insert(index, candidate);
        }
        if let Some(index) = head {
            let mut candidate = result
                .rows
                .remove(&index)
                .unwrap_or_else(|| self.mutations[index].clone());
            let next = candidate
                .waiting
                .pop_front()
                .ok_or(CoreFault::InvalidPlan)?;
            result.start(self, plan, index, &mut candidate, Rc::unwrap_or_clone(next))?;
            result.rows.insert(index, candidate);
        }
        for Send {
            index,
            source,
            args,
            key,
            ..
        } in sends
        {
            let row = &plan.mutations[index];
            let slate_policy = plan.mutation_policy_for(0, MutationsId(index as u32));
            let fetch = self.fetch_by_source.get(&source.0).copied();
            let sent_args = args.clone();
            let work = if let Some(fetch) = fetch {
                let link = self.fetch_link.ok_or(CoreFault::InvalidPlan)?;
                let decl = &plan.fetches[fetch];
                if args.len() != plan.sources[decl.source.0 as usize].params.len as usize {
                    return Err(CoreFault::InvalidPlan);
                }
                #[cfg(not(exact_core_no_std))]
                let built = match (self.account.as_deref(), link.sealed_request) {
                    (Some(acc), Some(req)) => req(plan, decl, &args, &acc.seal),
                    _ => (link.request)(plan, decl, &args),
                };
                #[cfg(exact_core_no_std)]
                let built = (link.request)(plan, decl, &args);
                built.map(|request| {
                    Work::Http(HttpWork {
                        target: plan.str(row.name).into(),
                        request,
                        forced: false,
                    })
                })
            } else if CALLS {
                Ok(host_call(plan.str(row.name), plan.str(source), args))
            } else {
                return Err(CoreFault::InvalidPlan);
            };
            let mut candidate = result
                .rows
                .remove(&index)
                .unwrap_or_else(|| self.mutations[index].clone());
            let staged = result.opening.get(&index).copied().unwrap_or(0);
            result.sent = result
                .sent
                .checked_add(1)
                .ok_or(CoreFault::ResourceExhausted)?;
            let pending = Pending {
                source,
                fetch,
                work,
                args: sent_args,
                key,
                seq: result.sent,
            };
            let delta = 1;
            let held_count = held.get(&index).copied().unwrap_or(0);
            let busy = candidate.follow
                || staged > 0
                || !candidate.active.is_empty()
                || !candidate.waiting.is_empty()
                || held_count > 0;
            if let Some(policy) = slate_policy {
                candidate.slate = true;
                match policy.policy {
                    POLICY_EXCLUSIVE if busy => return Err(CoreFault::BudgetExceeded),
                    POLICY_QUEUE if busy => {
                        if let Some(ref k) = pending.key {
                            if let Some(pos) = candidate
                                .waiting
                                .iter()
                                .position(|w| w.key.as_deref() == Some(k.as_str()))
                            {
                                // Replacing an already-waiting key at cap stays admitted (`LLP 1229.005` D2.1).
                                candidate.waiting[pos] = Rc::new(pending);
                                result.rows.insert(index, candidate);
                                continue;
                            }
                        }
                        if candidate.waiting.len() >= policy.cap as usize {
                            return Err(CoreFault::BudgetExceeded);
                        }
                        candidate.waiting.push_back(Rc::new(pending));
                        result.adjust_refreshes(self, plan, index, delta, None)?;
                        result.rows.insert(index, candidate);
                        continue;
                    }
                    POLICY_LATEST if busy => {
                        let had_waiting = !candidate.waiting.is_empty();
                        candidate.waiting.clear();
                        candidate.waiting.push_back(Rc::new(pending));
                        if !had_waiting {
                            result.adjust_refreshes(self, plan, index, delta, None)?;
                        }
                        result.rows.insert(index, candidate);
                        continue;
                    }
                    POLICY_PARALLEL
                        if candidate.active.len() + staged + held_count >= policy.cap as usize =>
                    {
                        return Err(CoreFault::BudgetExceeded);
                    }
                    _ => {}
                }
            } else {
                match row.mode {
                    MutationMode::Queue if busy => {
                        if candidate.waiting.len() >= OUTSTANDING {
                            return Err(CoreFault::BudgetExceeded);
                        }
                        candidate.waiting.push_back(Rc::new(pending));
                        result.adjust_refreshes(self, plan, index, delta, None)?;
                        result.rows.insert(index, candidate);
                        continue;
                    }
                    MutationMode::Parallel if candidate.active.len() + staged >= OUTSTANDING => {
                        return Err(CoreFault::BudgetExceeded);
                    }
                    MutationMode::Newest if busy => {
                        // Coalesce `latest` strictly on the single waiting slot without
                        // client-side-only cancellation of an in-flight write (`LLP 1229.002` D2.4).
                        let had_waiting = !candidate.waiting.is_empty();
                        candidate.waiting.clear();
                        candidate.waiting.push_back(Rc::new(pending));
                        if !had_waiting {
                            result.adjust_refreshes(self, plan, index, delta, None)?;
                        }
                        result.rows.insert(index, candidate);
                        continue;
                    }
                    _ => {}
                }
            }
            result.adjust_refreshes(self, plan, index, delta, None)?;
            result.start(self, plan, index, &mut candidate, pending)?;
            result.rows.insert(index, candidate);
        }
        for index in assigned {
            let mut row = result
                .rows
                .remove(&index)
                .unwrap_or_else(|| self.mutations[index].clone());
            row.failure = None;
            if plan.mutations[index].mode == MutationMode::Newest {
                if !row.active.is_empty() || result.opening.remove(&index).is_some() {
                    result.adjust_refreshes(self, plan, index, -1, None)?;
                }
                result
                    .drops
                    .extend(row.active.drain(..).map(|(cap, _, _, _)| cap));
                result.assigned.insert(index);
            }
            result.rows.insert(index, row);
        }
        Ok(result)
    }

    pub(crate) fn prepare_mutations(
        &mut self,
        plan: &Plan,
        turn: &mut Turn<'_>,
        changes: MutationChanges,
        prepared: &mut Prepared,
    ) -> Result<(), CoreFault> {
        let MutationChanges {
            mut rows,
            assigned,
            opens,
            drops,
            refresh_writers,
            sent: changes_sent,
            ..
        } = changes;
        let changes_sent = changes_sent.max(prepared.sent);
        prepared.cancelled.try_reserve(drops.len() + opens.len())?;
        prepared.sends.try_reserve(opens.len())?;
        for cap in drops {
            prepared.retire(turn, cap)?;
        }
        for (index, pending) in opens {
            let work = pending.work.map_err(|_| CoreFault::InvalidPlan)?;
            let row = &plan.mutations[index];
            let is_slate = plan
                .mutation_policy_for(0, MutationsId(index as u32))
                .is_some();
            let candidate = rows.get_mut(&index).ok_or(CoreFault::InvalidPlan)?;
            if !is_slate && row.mode == MutationMode::Newest {
                for (old, _, _, _) in candidate.active.drain(..) {
                    prepared.retire(turn, old)?;
                }
            }
            let capability = prepared.issue(turn)?;
            if assigned.contains(&index) {
                prepared.retire(turn, capability)?;
            } else {
                candidate
                    .active
                    .push((capability, pending.seq, pending.args, pending.key));
            }
            let target = Target::Mutation {
                source: pending.source,
                index,
                fetch: pending.fetch,
            };
            prepared.sends.push((capability, target, work));
        }
        prepared.cancelled.sort_unstable();
        prepared.mutations = rows;
        prepared.refresh_writers = refresh_writers;
        prepared.sent = changes_sent;
        Ok(())
    }
}

impl MutationChanges {
    /// A send starts: it is released, or, when its request cannot be assembled, it is a
    /// writer that ends failed in this turn, as a failed reply would end it.
    fn start<const S: bool, const C: bool, const M: bool>(
        &mut self,
        data: &Data<S, C, M>,
        plan: &Plan,
        index: usize,
        candidate: &mut Mutation,
        pending: Pending,
    ) -> Result<(), CoreFault> {
        let cause = match &pending.work {
            Ok(_) => {
                // Legacy mutations clear earlier failure on start; Slate mutations preserve
                // `last_outcome` / `failure` across new sends (`LLP 1229.005` D2.1).
                if plan
                    .mutation_policy_for(0, MutationsId(index as u32))
                    .is_none()
                {
                    candidate.failure = None;
                }
                self.opens.push((index, pending));
                *self.opening.entry(index).or_default() += 1;
                return Ok(());
            }
            Err(cause) => cause.clone(),
        };
        let parallel = plan.mutations[index].mode == MutationMode::Parallel;
        candidate.conclude(parallel, pending.seq, Some(cause));
        self.adjust_refreshes(data, plan, index, -1, Some(false))
    }
}

#[cfg(all(test, debug_assertions))]
mod tests;
