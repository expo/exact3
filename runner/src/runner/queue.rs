//! Sends that wait their turn (LLP 1092 D2–D4): a `queue` mutation has one
//! request in flight; a later send waits, with the arguments it was made
//! with, and is asked in a `next` commit of its own once the mutation is
//! free — its reply landed or let go, and that reply's `then` run.
//!
//! The waiting sends and the stalls are in the commit's checkpoint, so a
//! refused action queues nothing and a refused `next` puts its head back.
//! `next_due` is not: like `then_due` it is cleared before its commit, and
//! armed only by the scan ([`Runner::arm_next`]) after a commit concludes.

use super::modules::{CallOrigin, Causes};
use super::*;
use std::collections::VecDeque;
use std::rc::Rc;

/// At most this many sends wait per mutation (LLP 1092 D4); the send in
/// flight does not count. One more refuses its action: dropping a write
/// silently is the bug a queue removes (LLP 1041 D2). It bounds a parallel
/// mutation's sends in flight too (LLP 1161.000 D2).
pub const QUEUE_BOUND: usize = 64;

/// A send that waits: the source it names and its send-time arguments.
#[derive(Clone)]
pub(super) struct Waiting {
    pub(super) source: String,
    pub(super) args: Vec<Value>,
    /// The optimistic write made when this send was accepted, if any.
    pub(super) write: Option<u64>,
    /// The origin of the commit that sent it, which its `next` runs under.
    pub(super) origin: CallOrigin,
    /// The invocation that commit was part of (LLP 1133.023 D7); 0 for none.
    pub(super) id: u64,
    /// That commit's causes (LLP 1133.035 D16 item 6).
    pub(super) causes: Causes,
}

/// The state a refused `next` saw. A standing commit that changes a slot,
/// a resource or a derive value from it clears the stall (D3); one that
/// changes none of them leaves the send waiting, so a permanently failing
/// ask is not retried every frame.
#[derive(Clone, Debug)]
pub struct QueueBasis {
    /// Slot values at the refused head.
    pub slots: Vec<Value>,
    /// Settled root derives at that same basis.
    pub derives: Vec<Option<Value>>,
    /// Resource values, independent of pending and failure flags.
    pub resources: Vec<Option<crate::held::Held>>,
}

/// Every mutation's waiting sends, when its head is due, and its stall; and
/// a parallel mutation's sends' numbers ([`Target::Sent`]).
#[derive(Default)]
pub(super) struct Queues {
    pub(super) waiting: Vec<VecDeque<Waiting>>,
    /// The last send number given, by any parallel mutation. Not put back
    /// by a refusal, so a number is never given twice.
    pub(super) sends: u64,
    /// Each parallel mutation's latest concluded send, by number: its reply
    /// landed or it failed without one (LLP 1161.000 D4); 0 for none.
    pub(super) concluded: Vec<u64>,
    /// When each mutation's head is asked, as a one-shot timer: infinite
    /// while nothing is due. Reported by `timer_due_ms` as `then_due` is.
    pub(super) next_due: Vec<f64>,
    pub(super) stalled: Vec<Option<Rc<QueueBasis>>>,
    /// The last advance stopped on a `next`'s refusal: a frame's armed
    /// frame tasks fire anyway (D3).
    pub(super) stopped_on_next: bool,
}

/// What a commit's checkpoint keeps of the queues.
pub(super) struct Saved {
    waiting: Vec<VecDeque<Waiting>>,
    stalled: Vec<Option<Rc<QueueBasis>>>,
    concluded: Vec<u64>,
}

/// How a `next` commit was refused: by its own ask (the source erred, or
/// its answer missed the shape), which can never succeed, or by anything
/// else, which may once the state changes.
pub(super) enum NextRefusal {
    Ask,
    Other,
}

impl Queues {
    pub(super) fn new(mutations: usize) -> Queues {
        Queues {
            waiting: vec![VecDeque::new(); mutations],
            next_due: vec![f64::INFINITY; mutations],
            stalled: vec![None; mutations],
            stopped_on_next: false,
            sends: 0,
            concluded: vec![0; mutations],
        }
    }

    pub(super) fn save(&self) -> Saved {
        Saved {
            waiting: self.waiting.clone(),
            stalled: self.stalled.clone(),
            concluded: self.concluded.clone(),
        }
    }

    pub(super) fn restore(&mut self, s: Saved) {
        self.waiting = s.waiting;
        self.stalled = s.stalled;
        self.concluded = s.concluded;
    }

    /// Whether a send of `m` waits.
    pub(super) fn waits(&self, m: usize) -> bool {
        self.waiting.get(m).is_some_and(|w| !w.is_empty())
    }
}

impl<D: DataSource> Runner<D> {
    /// Whether `m` is free (D3): no request of it in flight, neither its
    /// `then` nor its `next` armed, and not stalled. Checked from state,
    /// never from the kind of commit.
    fn idle(&self, m: usize) -> bool {
        mutation_idle(
            self.pending.iter().any(|p| p.target == Target::Mutation(m)),
            self.then_due[m].is_finite(),
            self.queues.next_due[m].is_finite(),
            self.queues.stalled[m].is_some(),
        )
    }

    /// Whether a send of queue mutation `m` made now is asked now (D2):
    /// `m` is free and no send waits before it.
    pub(super) fn asks_now(&self, m: usize) -> bool {
        queue_asks_now(self.idle(m), self.queues.waits(m))
    }

    /// A send of `m` that joins its queue: nothing is asked and nothing
    /// read again (D4) until its turn. The 65th waiter refuses its action.
    pub(super) fn wait_turn(
        &mut self,
        m: usize,
        source: &str,
        args: &[Value],
        write: Option<u64>,
    ) -> Result<(), RunnerError> {
        if self.queues.waiting[m].len() >= QUEUE_BOUND {
            return Err(RunnerError::QueueFull {
                mutation: self.plan.str(self.plan.mutations[m].name).to_string(),
            });
        }
        let (origin, id) = (self.call_origin(), self.invocation_id());
        let causes = self.commit_causes();
        self.queues.waiting[m].push_back(Waiting {
            source: source.to_string(),
            args: args.to_vec(),
            write,
            origin,
            id,
            causes,
        });
        self.pending_mut[m] = true;
        Ok(())
    }

    /// The scan (D3), after every commit concludes, whether it stood or
    /// was refused: a stalled
    /// mutation whose basis a standing commit changed is let go, and a
    /// free mutation with a send waiting is due now.
    pub(super) fn arm_next(&mut self, stood: bool) {
        for m in 0..self.queues.waiting.len() {
            if stood
                && self.queues.stalled[m]
                    .as_ref()
                    .is_some_and(|b| self.changed_from(b))
            {
                self.trace_branch("arm/stall-changed");
                self.queues.stalled[m] = None;
            }
            // A head made before the source could answer waits for it, as
            // an unqueued send does (`unsent`); `data_ready` scans again.
            let ready = self.data.ready()
                || self.queues.waiting[m].front().is_some_and(|w| {
                    exact_plan::runner_owned_source(&w.source) || self.source_ready(&w.source)
                });
            if self.queues.waits(m) && self.idle(m) && ready {
                self.trace_branch("arm/head");
                self.queues.next_due[m] = self.armed_at();
            }
        }
    }

    /// Whether a slot, resource or derive value differs from `basis`.
    fn changed_from(&self, basis: &QueueBasis) -> bool {
        basis.changed_from(
            &self.slots,
            &self.derives,
            crate::vm::Column::rows(&self.resources, |row| &row.value),
        )
    }

    /// The earliest due `next` by `now_ms`, by index on ties.
    pub(super) fn due_next(&self, now_ms: f64) -> Option<(usize, f64)> {
        self.queues
            .next_due
            .iter()
            .enumerate()
            .filter(|(_, at)| **at <= now_ms)
            .min_by(|(ia, a), (ib, b)| a.partial_cmp(b).unwrap().then(ia.cmp(ib)))
            .map(|(m, at)| (m, *at))
    }

    /// A `next` commit (D3): `m`'s head, popped and asked as an action's
    /// send is. Its own ask's refusal drops the head (it can never be
    /// asked) and the successor is due; any other refusal keeps the head
    /// and stalls `m` until a standing commit changes the state.
    pub(super) fn run_next(&mut self, m: usize) -> Result<CommitReceipt, RunnerError> {
        self.trace_branch("next/pop");
        self.queues.next_due[m] = f64::INFINITY;
        let name = self.plan.str(self.plan.mutations[m].name).to_string();
        let checkpoint = self.checkpoint();
        let (origin, id, causes) = self.queues.waiting[m]
            .front()
            .map_or((CallOrigin::App, 0, Causes::default()), |w| {
                (w.origin, w.id, w.causes)
            });
        let next = self.as_invocation_caused(origin, id, causes, |r| r.next_inner(m, &name));
        let (result, refusal) = match next {
            Ok(receipt) => (Ok(receipt), None),
            Err((e, why)) => (Err(e), Some(why)),
        };
        let stood = self.conclude(checkpoint, &result);
        // Its `then`, and the commit a refused ask makes, are the queued
        // send's: armed and made under its origin, invocation and causes.
        self.as_invocation_caused(origin, id, causes, |r| r.arm_then(stood));
        // The commit that tells the view `pending` ended is the host's to
        // apply, its refusal the host's to hear, as a failed reply's is (LLP 1092).
        let mut ended = None;
        if let (Err(e), false) = (&result, stood) {
            if !queue_stalls(matches!(refusal, Some(NextRefusal::Ask))) {
                self.trace_branch("next/drop-ask-error");
                let was = self.pending_mut[m];
                let head = self.queues.waiting[m].pop_front().expect("restored head");
                let shown = self.end_waiting(m, head);
                self.sync_pending_flags();
                self.log(format!("{name} queued send refused: {e:?}"));
                // Nothing waits behind it and nothing is in flight: the
                // view hears `pending` end, as after a failed reply; and
                // the resources its write showed in drop it.
                if (was && !self.pending_mut[m]) || shown {
                    self.trace_branch("next/recommit");
                    ended = Some(self.as_invocation_caused(origin, id, causes, |r| {
                        r.commit_again(Vec::new(), "a refused queued send")
                    }));
                }
            } else {
                self.trace_branch("next/stall");
                self.queues.stalled[m] = Some(Rc::new(QueueBasis {
                    slots: self.slots.clone(),
                    derives: self.derives.clone(),
                    resources: crate::vm::Column::rows(&self.resources, |row| &row.value).to_vec(),
                }));
                self.log(format!("{name} next refused ({e:?}); waits for a change"));
            }
        }
        self.arm_next(stood);
        ended.unwrap_or(result)
    }

    fn next_inner(
        &mut self,
        m: usize,
        name: &str,
    ) -> Result<CommitReceipt, (RunnerError, NextRefusal)> {
        let other = |e| (e, NextRefusal::Other);
        let Some(head) = self.queues.waiting[m].pop_front() else {
            return self.update().map_err(other);
        };
        let waiting = self.queues.waiting[m].len();
        self.log(format!("{name} next ({waiting} waiting)"));
        // Inside next's checkpoint: a refused settlement restores the old failure.
        self.failed_mut[m] = None;
        let later = match self.ask_send(Target::Mutation(m), &head.source, &head.args, head.write) {
            Ok(Asked::Now(slot, value)) => {
                self.trace_branch("ask/now");
                self.slots[slot] = value;
                self.landed.push(m);
                None
            }
            Ok(Asked::Later(request)) => {
                self.trace_branch("ask/later");
                Some(request)
            }
            Ok(Asked::Failed) => {
                self.trace_branch("ask/structured-failure");
                if self.mutation_handles_failure(m) {
                    self.landed.push(m);
                }
                None
            }
            Err(e) => {
                self.trace_branch("ask/error");
                return Err((e, NextRefusal::Ask));
            }
        };
        self.sync_pending_flags();
        if later.is_some() {
            self.pending_mut[m] = true;
        }
        // Answered at once, it has landed: what it changes is asked, as an
        // action's or a reply's landing asks it. In flight, its write shows
        // through the overlay.
        if self.landed.contains(&m) && self.failed_mut[m].is_none() {
            for r in self.declared_refreshes(m) {
                self.force_refresh(r);
            }
        }
        if let Err(e) = self
            .router_change()
            .and_then(|_| self.settle(false))
            .and_then(|_| {
                // As in an action's commit: the request goes out after the
                // step, and a gate reads it pending.
                self.pending_mut[m] |= later.is_some();
                self.gate_step()
            })
        {
            if let Some(request) = &later {
                self.discard_request(request);
            }
            return Err(other(e));
        }
        if let Some(request) = later {
            self.enqueue(Target::Mutation(m), head.source, head.args, request, false);
        }
        self.update().map_err(other)
    }

    fn end_waiting(&mut self, m: usize, send: Waiting) -> bool {
        send.write
            .is_some_and(|id| self.end_write(Target::Mutation(m), Some(id)))
    }

    /// Whether a send of invocation `id` waits its turn.
    pub(super) fn queued_of(&self, id: u64) -> bool {
        id != 0 && (self.queues.waiting.iter()).any(|w| w.iter().any(|s| s.id == id))
    }

    /// Drop invocation `id`'s waiting sends and their writes. A dropped
    /// head takes its stall with it. Whether anything was dropped.
    pub(super) fn drop_queued_of(&mut self, id: u64) -> bool {
        if id == 0 {
            return false;
        }
        let mut dropped = false;
        for m in 0..self.queues.waiting.len() {
            if self.queues.waiting[m].front().is_some_and(|s| s.id == id) {
                self.queues.stalled[m] = None;
                self.queues.next_due[m] = f64::INFINITY;
            }
            let mut kept = VecDeque::new();
            let mut n = 0;
            while let Some(send) = self.queues.waiting[m].pop_front() {
                if send.id == id {
                    self.end_waiting(m, send);
                    n += 1;
                } else {
                    kept.push_back(send);
                }
            }
            self.queues.waiting[m] = kept;
            if n > 0 {
                dropped = true;
                let name = self.plan.str(self.plan.mutations[m].name).to_string();
                self.log(super::lines::forgot_waiting(n, &name));
            }
        }
        self.sync_pending_flags();
        dropped
    }

    /// Waiting send descriptions and pending flags in declaration order.
    /// This observes stored facts without settling any derive.
    pub fn queue_observation(&self) -> QueueObservation {
        (
            self.queues
                .waiting
                .iter()
                .map(|q| {
                    q.iter()
                        .map(|w| (w.source.clone(), w.args.clone()))
                        .collect()
                })
                .collect(),
            self.pending_mut.clone(),
        )
    }

    /// Each mutation with sends waiting, and how many (the agent's
    /// `state.queued`, LLP 1092 D10).
    pub fn queued(&self) -> Vec<(String, usize)> {
        self.queues
            .waiting
            .iter()
            .enumerate()
            .filter(|(_, w)| !w.is_empty())
            .map(|(m, w)| {
                (
                    self.plan.str(self.plan.mutations[m].name).to_string(),
                    w.len(),
                )
            })
            .collect()
    }
}

/// What asking a send gave: an answer now for the mutation's slot, or a
/// request for the host.
// (most sends that reach the host are requests: boxing one would cost each an allocation)
#[allow(clippy::large_enum_variant)]
pub(super) enum Asked {
    Now(usize, Value),
    Later(Request),
    Failed,
}

impl<D: DataSource> Runner<D> {
    /// Ask the source for one send (`target`, a mutation's or one of a
    /// parallel mutation's sends; LLP 1016 §4): an answer now must conform
    /// to the mutation's shape.
    pub(super) fn ask_send(
        &mut self,
        target: Target,
        source: &str,
        args: &[Value],
        write: Option<u64>,
    ) -> Result<Asked, RunnerError> {
        let m = target
            .mutation()
            .expect("a send's target names its mutation");
        let ty = self.plan.mutations[m].ty;
        let name = |plan: &Plan| plan.str(plan.mutations[m].name).to_string();
        self.check_send_arguments(m, args)?;
        self.snapshot_sockets();
        self.store.set_clock_ms(self.now_ms);
        self.mutation_requests += 1;
        let answer = if Self::activity_send(source) {
            self.activity_request(source, args)
        } else if self.plan.module_named(source).is_some() {
            // A native module's send (LLP 1133.002 D13): the runner's substitute.
            self.module_send(target, source, args)
        } else if self.plan.fetch_named(source).is_some() {
            // A source declared in Contract (LLP 1162.001 D6).
            self.fetch_answer(source, args)
        } else {
            let answer = self.answer_mutation(target, source, args);
            let answer = self.single_answer(target, answer);
            self.refuse_locked(answer)
        };
        // What its source staged on sockets goes out only with an answer
        // now that conforms (LLP 1016.000 D7); what the turns after its
        // source sent goes whatever it answers.
        self.stage_answer(target);
        let staged = self.store.take_sockets();
        // A mutation's console lines, including a refusal, reach the agent's
        // logs whether the answer comes now or the send waited its turn.
        self.take_data_logs();
        if let Err(DataError::Failed(code, why, reason)) = &answer {
            if self.conclude_send(target) {
                self.failed_mut[m] = Some(crate::failure::Failure {
                    code: *code,
                    message: why.clone(),
                    reason: reason.clone(),
                });
            }
            self.alert(super::lines::send_failed_now(&name(&self.plan), why));
            self.end_write(target, write);
            return Ok(Asked::Failed);
        }
        let answer = answer.map_err(|error| RunnerError::Data {
            resource: name(&self.plan),
            error,
        })?;
        match answer {
            Answer::Now(v) => {
                if !self.conforms(&v, ty) {
                    return Err(self.shape(name(&self.plan), &v, ty));
                }
                if let Err(why) = self.stage_sockets(m, staged) {
                    self.alert(super::lines::send_failed_now(&name(&self.plan), &why));
                    self.end_write(target, write);
                    return Ok(Asked::Failed);
                }
                let slot = self.mutation_slot(m)?;
                self.conclude_send(target);
                self.land_write(target, write, &v);
                Ok(Asked::Now(slot, Value::some(v)))
            }
            Answer::Later(_) if !staged.is_empty() => {
                let why = "a socket mutation must answer synchronously";
                self.alert(super::lines::send_failed_now(&name(&self.plan), why));
                self.end_write(target, write);
                Ok(Asked::Failed)
            }
            Answer::Later(request) => Ok(Asked::Later(request)),
        }
    }
}

impl<D: DataSource> Runner<D> {
    /// Mutation source requests issued this incarnation, excluding continuations and reads.
    /// Monotonic across a refused commit: the source was actually asked.
    pub fn mutation_requests(&self) -> u64 {
        self.mutation_requests
    }
}

/// Only a free mutation with no earlier waiter can ask immediately.
pub fn queue_asks_now(idle: bool, waits: bool) -> bool {
    idle && !waits
}

/// A queue is free only after its request, continuation and next turn have ended.
pub fn mutation_idle(request: bool, continuation: bool, next: bool, stalled: bool) -> bool {
    !request && !continuation && !next && !stalled
}

/// A settlement refusal keeps its head; an ask refusal drops it.
pub fn queue_stalls(ask_failed: bool) -> bool {
    !ask_failed
}

impl QueueBasis {
    /// Only standing value changes release a stalled queue.
    pub fn changed_from(
        &self,
        slots: &[Value],
        derives: &[Option<Value>],
        resources: crate::vm::Column<'_, Option<crate::held::Held>>,
    ) -> bool {
        let held = |a: &Option<crate::held::Held>, b: &Option<crate::held::Held>| match (a, b) {
            (Some(a), Some(b)) => crate::held::Held::equivalent(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        !(crate::compare::equivalent_all(&self.slots, slots)
            && self
                .derives
                .iter()
                .zip(derives)
                .all(|(a, b)| crate::compare::equivalent_opt(a, b))
            && self
                .resources
                .iter()
                .zip(resources)
                .all(|(a, b)| held(a, b)))
    }
}

/// Waiting argument records and mutation pending flags, in declaration order.
pub type QueueObservation = (Vec<Vec<(String, Vec<Value>)>>, Vec<bool>);
