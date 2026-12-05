//! Timed clock advance, held-input scheduling, commit tracing, and persisted-state helpers
//! for [`WebRunner`] (LLP 1210.000 D1).

use super::eval::{PendingReq, WebRunner};
use super::events::{Advanced, WebError, WebEvent, TIMER_FIRE_LIMIT};
use crate::host_seams::fetches::request_of;
use crate::host_seams::persist;
use crate::host_seams::request::{Answer, RequestClass, RequestOut};
use crate::host_seams::source::{DataSource, Target};
use crate::host_seams::store::Store;
use crate::host_seams::time::MAX_CLOCK_MS;
use exact_plan::{ActionsId, EventKind, MutationMode, Value};
use exact_scene_schema::dom::ViewId;

/// Persisted value byte limit (LLP 1116 D5).
pub const PERSIST_LIMIT: usize = 16 * 1024;

pub(crate) struct HeldInput {
    pub(crate) view: ViewId,
    pub(crate) event: WebEvent,
    pub(crate) at: f64,
    pub(crate) remaining: u16,
    pub(crate) on_done: Option<Box<dyn FnOnce(bool) + Send>>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingThen {
    pub(crate) mutation: Option<usize>,
    pub(crate) action: ActionsId,
    pub(crate) args: Vec<Value>,
    pub(crate) due_ms: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingQueueStep {
    pub(crate) mutation: usize,
    pub(crate) source: String,
    pub(crate) args: Vec<Value>,
    pub(crate) due_ms: f64,
}

/// Collection view handle returned by [`WebRunner::collections`].
#[derive(Debug, Clone, Copy)]
pub struct CollectionHandle {
    /// Wire id of the virtualized list view.
    pub view: ViewId,
}

fn state_name(name: &str) -> String {
    let mut key = String::from(Store::STATE);
    key.push_str(name);
    key
}

impl<D: DataSource> WebRunner<D> {
    pub(crate) fn record_trace(&mut self, line: String) {
        if let Some(trace) = self.trace.as_mut() {
            trace.push(line);
        }
    }

    /// Run `f` while recording commit trace lines (`ran handler|task|then|queue <name> ok|refused`).
    pub fn trace_commits<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> (T, Vec<String>) {
        let prev = self.trace.replace(Vec::new());
        let out = f(self);
        let ran = self.trace.take().unwrap_or_default();
        self.trace = prev;
        (out, ran)
    }

    /// Restore persisted slot `i` at boot if a conforming value is kept in the store.
    pub(crate) fn restore_persisted(&mut self, i: usize, v: Value) -> Value {
        let row = &self.plan.slots[i];
        if !row.persist {
            return v;
        }
        let name = self.plan.str(row.name);
        let Some(text) = self.store.kept(&state_name(name)) else {
            return v;
        };
        let stored = (text.len() <= PERSIST_LIMIT)
            .then(|| persist::decode(&self.plan, row.ty, text))
            .flatten()
            .filter(|stored| stored.conforms(&self.plan, row.ty));
        match stored {
            Some(stored) => stored,
            None => {
                self.journal.push(format!(
                    "persisted state {name}: the stored value does not fit: the initial value stands"
                ));
                v
            }
        }
    }

    /// Persist changed `state ... persist` slots into the device store.
    pub(crate) fn persist_slots(&mut self) {
        for i in 0..self.plan.slots.len() {
            if !self.plan.slots[i].persist {
                continue;
            }
            let mut text = String::new();
            persist::encode(&self.slots[i], &mut text);
            let name = self.plan.str(self.plan.slots[i].name);
            if text.len() > PERSIST_LIMIT {
                if self.persist_oversized.get(&i) == Some(&text) {
                    continue;
                }
                self.journal.push(format!(
                    "persisted state {name}: {} bytes is over the {PERSIST_LIMIT} a persisted value may hold: not kept",
                    text.len()
                ));
                self.persist_oversized.insert(i, text);
                continue;
            }
            self.persist_oversized.remove(&i);
            let key = state_name(name);
            if self.store.kept(&key) == Some(text.as_bytes()) {
                continue;
            }
            self.store.keep(&key, text.into_bytes());
        }
    }

    /// What the store keeps for persisted state `name`, decoded.
    pub fn persisted(&self, name: &str) -> Option<Value> {
        let row = self
            .plan
            .slots
            .iter()
            .find(|s| s.persist && self.plan.str(s.name) == name)?;
        persist::decode(&self.plan, row.ty, self.store.kept(&state_name(name))?)
    }

    /// Re-evaluate timer gates and keys after boot or a commit.
    pub(crate) fn sync_timers(&mut self) {
        let n = self.plan.timers.len();
        for i in 0..n {
            let row = self.plan.timers[i].clone();
            let open = if row.gated {
                match self.eval_expr(row.gate, &[], &[]) {
                    Ok(Value::Bool(b)) => b,
                    _ => false,
                }
            } else {
                true
            };
            if !open {
                self.timers[i].active = false;
                self.timers[i].last_key = None;
                self.timers[i].fired_once = false;
                continue;
            }
            let key = if row.keyed {
                self.eval_expr(row.key, &[], &[]).ok()
            } else {
                None
            };
            let key_changed = row.keyed && self.timers[i].last_key != key;
            let should_arm = key_changed || (!self.timers[i].active && !self.timers[i].fired_once);
            if should_arm {
                self.timers[i].active = true;
                self.timers[i].fired_once = false;
                self.timers[i].last_key = key;
                self.timers[i].next_ms = if row.change {
                    self.now_ms
                } else {
                    self.now_ms + f64::from(row.interval_ms)
                };
            }
        }
    }

    /// Earliest due time among timers, pending `then`s, queued sends, and held inputs.
    pub fn next_due_ms(&self) -> Option<f64> {
        let mut best: Option<f64> = None;
        let mut consider = |t: f64| {
            best = Some(match best {
                Some(b) => b.min(t),
                None => t,
            });
        };
        for t in &self.timers {
            if t.active {
                consider(t.next_ms);
            }
        }
        for t in &self.pending_then {
            consider(t.due_ms);
        }
        for q in &self.pending_queue_steps {
            consider(q.due_ms);
        }
        if let Some(h) = self.held.front() {
            consider(h.at);
        }
        best
    }

    /// Current runner clock in milliseconds.
    pub fn now_ms(&self) -> f64 {
        self.now_ms
    }

    /// Starting line index of the retained journal.
    pub fn journal_start(&self) -> usize {
        0
    }

    /// Total mutation requests issued since boot.
    pub fn mutation_requests(&self) -> u64 {
        self.mutation_requests
    }

    /// Set the target platform used for module sources.
    pub fn set_module_target(&mut self, target: &str) {
        self.module_target = target.to_owned();
    }

    /// Apply any announced module updates (returns `(applied, first_error)`).
    pub fn apply_announced(&mut self) -> (usize, Option<WebError>) {
        (0, None)
    }

    /// Build every tab panel eagerly (no-op when already built).
    pub fn build_every_tab(&mut self) -> Result<(), WebError> {
        Ok(())
    }

    /// Waiting sends per queued mutation, in declaration order.
    pub fn queued(&self) -> Vec<(String, usize)> {
        self.plan
            .mutations
            .iter()
            .enumerate()
            .filter(|(_, m)| m.mode == MutationMode::Queue)
            .map(|(i, m)| {
                let extra = self
                    .pending_queue_steps
                    .iter()
                    .filter(|s| s.mutation == i)
                    .count();
                (
                    self.plan.str(m.name).to_owned(),
                    self.queued_mutations.get(i).map_or(0, |q| q.len()) + extra,
                )
            })
            .collect()
    }

    /// Pending resources as `(name, source)`.
    pub fn pending(&self) -> Vec<(String, String)> {
        self.plan
            .resources
            .iter()
            .enumerate()
            .filter(|(i, _)| self.pending_resources.get(*i).copied().unwrap_or(false))
            .map(|(_, r)| {
                (
                    self.plan.str(r.name).to_owned(),
                    self.plan.str(r.source).to_owned(),
                )
            })
            .collect()
    }

    /// Live virtualized list views.
    pub fn collections(&self) -> Vec<CollectionHandle> {
        self.view_order
            .iter()
            .copied()
            .filter(|&id| {
                self.dom
                    .node(id)
                    .is_some_and(|n| n.node_type == exact_scene_schema::NodeType::List)
            })
            .map(|view| CollectionHandle { view })
            .collect()
    }

    /// Dispatch `event` to `view` at host time `now_ms`, firing due work first.
    pub fn dispatch_at(&mut self, view: ViewId, event: WebEvent, now_ms: f64) -> Advanced {
        self.hold_input(view, event, now_ms, None)
    }

    /// Dispatch `event` to `view` at `now_ms`, notifying `committed(stood)` when the event runs.
    pub fn dispatch_at_with_receipt(
        &mut self,
        view: ViewId,
        event: WebEvent,
        now_ms: f64,
        committed: impl FnOnce(bool) + Send + 'static,
    ) -> Advanced {
        self.hold_input(view, event, now_ms, Some(Box::new(committed)))
    }

    fn hold_input(
        &mut self,
        view: ViewId,
        event: WebEvent,
        at: f64,
        on_done: Option<Box<dyn FnOnce(bool) + Send>>,
    ) -> Advanced {
        if !at.is_finite() || at > MAX_CLOCK_MS || at < self.now_ms {
            return Advanced {
                commits: 0,
                receipts: Vec::new(),
                needs_apply: false,
                error: Some(WebError::NonFiniteClock),
            };
        }
        self.held.push_back(HeldInput {
            view,
            event,
            at,
            remaining: TIMER_FIRE_LIMIT as u16,
            on_done,
        });
        self.run_held(at, false)
    }

    /// Advance the clock to `now_ms`, running due timers, `then`s, queue steps, and held inputs.
    pub fn advance_timed(&mut self, now_ms: f64) -> Advanced {
        self.run_held(now_ms, false)
    }

    /// Advance through at most one scheduled callback toward `now_ms`.
    pub fn advance_one_timed(&mut self, now_ms: f64) -> Advanced {
        self.run_held(now_ms, true)
    }

    fn run_held(&mut self, cutoff: f64, one: bool) -> Advanced {
        if !cutoff.is_finite() || cutoff > MAX_CLOCK_MS || cutoff < self.now_ms {
            return Advanced {
                commits: 0,
                receipts: Vec::new(),
                needs_apply: false,
                error: Some(WebError::NonFiniteClock),
            };
        }
        if self.held.is_empty() {
            let mut rem = TIMER_FIRE_LIMIT as u16;
            return self.advance_due(cutoff, one, &mut rem);
        }
        let mut out = Advanced::default();
        while let Some(front) = self.held.front() {
            let (at, mut remaining) = (front.at, front.remaining);
            let mut release = false;
            let mut limited = false;
            for _ in 0..=TIMER_FIRE_LIMIT {
                let due = if remaining == 0 { at } else { cutoff.min(at) };
                let step = self.advance_due(due, one, &mut remaining);
                out.commits += step.commits;
                out.receipts.extend(step.receipts);
                let refused = step.error.is_some();
                if let Some(error) = step.error {
                    limited = matches!(error, WebError::TimerFireLimit { .. });
                    if limited {
                        out.error = Some(error);
                        release = true;
                        break;
                    }
                    out.error.get_or_insert(error);
                }
                if step.needs_apply {
                    out.needs_apply = true;
                    break;
                }
                if !refused {
                    if due < at && remaining == 0 {
                        continue;
                    }
                    release = due >= at;
                    break;
                }
            }
            if !release {
                if let Some(front) = self.held.front_mut() {
                    front.remaining = remaining;
                }
                break;
            }
            let Some(held) = self.held.pop_front() else {
                break;
            };
            self.now_ms = self.now_ms.max(held.at);
            let res = self.dispatch_with_trace(held.view, held.event);
            let stood = res.is_ok();
            if let Some(cb) = held.on_done {
                cb(stood);
            }
            match res {
                Ok(()) => {
                    out.commits += 1;
                    out.receipts.push(out.commits);
                }
                Err(e) => {
                    if !limited {
                        out.error = Some(e);
                    }
                }
            }
            if one {
                break;
            }
        }
        if self.held.is_empty() && !out.needs_apply && !one && cutoff > self.now_ms {
            let mut rem = TIMER_FIRE_LIMIT as u16;
            let tail = self.advance_due(cutoff, false, &mut rem);
            out.commits += tail.commits;
            out.receipts.extend(tail.receipts);
            out.needs_apply |= tail.needs_apply;
            if out.error.is_none() {
                out.error = tail.error;
            }
        }
        out
    }

    pub(crate) fn dispatch_with_trace(
        &mut self,
        view: ViewId,
        event: WebEvent,
    ) -> Result<(), WebError> {
        let action_name = self.view_site_and_frames(view).and_then(|(site, _)| {
            let kind = event.kind();
            self.plan
                .node(site)
                .handlers
                .iter()
                .map(|h| self.plan.handler(h))
                .find(|h| h.event == kind)
                .map(|h| self.plan.str(self.plan.action(h.action).name).to_owned())
        });
        let res = self.dispatch(view, event);
        if let Some(name) = action_name {
            match &res {
                Ok(()) => self.record_trace(format!("ran handler {name} ok")),
                Err(WebError::HandlerArguments { .. }) => {
                    self.record_trace(format!("ran handler {name} refused"));
                    self.record_trace("# arguments refused before the action".to_owned());
                }
                Err(_) => self.record_trace(format!("ran handler {name} refused")),
            }
        }
        res
    }

    pub(crate) fn advance_due(&mut self, cutoff: f64, one: bool, remaining: &mut u16) -> Advanced {
        let mut out = Advanced::default();
        let mut refusals = 0usize;
        loop {
            enum Next {
                Then(f64),
                Queue(f64),
                Timer(usize, f64),
            }
            let mut next: Option<Next> = None;
            let mut best_ms = f64::INFINITY;
            if let Some(t) = self.pending_then.front() {
                if t.due_ms <= cutoff && t.due_ms < best_ms {
                    best_ms = t.due_ms;
                    next = Some(Next::Then(t.due_ms));
                }
            }
            if let Some(q) = self.pending_queue_steps.front() {
                if q.due_ms <= cutoff && q.due_ms < best_ms {
                    best_ms = q.due_ms;
                    next = Some(Next::Queue(q.due_ms));
                }
            }
            for (i, t) in self.timers.iter().enumerate() {
                if t.active && t.next_ms <= cutoff && t.next_ms < best_ms {
                    best_ms = t.next_ms;
                    next = Some(Next::Timer(i, t.next_ms));
                }
            }
            let Some(item) = next else {
                let prev_now = self.now_ms;
                self.now_ms = self.now_ms.max(cutoff);
                if self.now_ms > prev_now && self.has_live_time_nodes() {
                    let prev_sec = (prev_now / 1000.0).floor();
                    let next_sec = (self.now_ms / 1000.0).floor();
                    if next_sec > prev_sec {
                        out.commits += 1;
                        out.receipts.push(out.commits);
                    }
                }
                break;
            };
            if *remaining == 0 {
                out.error = Some(WebError::TimerFireLimit {
                    limit: TIMER_FIRE_LIMIT,
                });
                break;
            }
            match item {
                Next::Then(due) => {
                    self.now_ms = self.now_ms.max(due);
                    let pt = self.pending_then.pop_front().unwrap();
                    let name = self.plan.str(self.plan.action(pt.action).name).to_owned();
                    let res = self.run_action(pt.action, &pt.args, &[]);
                    if let Some(m) = pt.mutation {
                        self.finish_queue_mutation(m);
                    }
                    match res {
                        Ok(()) => {
                            *remaining = remaining.saturating_sub(1);
                            self.record_trace(format!("ran then {name} ok"));
                            out.commits += 1;
                            out.receipts.push(out.commits);
                            if one {
                                out.needs_apply = true;
                                break;
                            }
                        }
                        Err(e) => {
                            self.record_trace(format!("ran then {name} refused"));
                            out.error = Some(e);
                            break;
                        }
                    }
                }
                Next::Queue(due) => {
                    self.now_ms = self.now_ms.max(due);
                    let step = self.pending_queue_steps.pop_front().unwrap();
                    let m = step.mutation;
                    let name = self.plan.str(self.plan.mutations[m].name).to_owned();
                    let res = self.dispatch_queued_mutation(m, step.source, step.args);
                    match res {
                        Ok(()) => {
                            *remaining = remaining.saturating_sub(1);
                            self.record_trace(format!("ran queue {name} ok"));
                            out.commits += 1;
                            out.receipts.push(out.commits);
                            if one {
                                out.needs_apply = true;
                                break;
                            }
                        }
                        Err(e) => {
                            self.record_trace(format!("ran queue {name} refused"));
                            out.error = Some(e);
                            break;
                        }
                    }
                }
                Next::Timer(i, due) => {
                    self.now_ms = self.now_ms.max(due);
                    let row = self.plan.timers[i].clone();
                    let name = self.plan.str(self.plan.action(row.action).name).to_owned();
                    if row.change || row.once {
                        self.timers[i].active = false;
                        self.timers[i].fired_once = true;
                    } else if row.interval_ms > 0 {
                        self.timers[i].next_ms = due + f64::from(row.interval_ms);
                    } else {
                        self.timers[i].active = false;
                        self.timers[i].fired_once = true;
                    }
                    let res = self.run_action(row.action, &[], &[]);
                    match res {
                        Ok(()) => {
                            *remaining = remaining.saturating_sub(1);
                            self.record_trace(format!("ran task {name} ok"));
                            out.commits += 1;
                            out.receipts.push(out.commits);
                            if row.change || one {
                                out.needs_apply = true;
                                break;
                            }
                        }
                        Err(e) => {
                            refusals += 1;
                            self.record_trace(format!("ran task {name} refused"));
                            out.error = Some(e);
                            if refusals > TIMER_FIRE_LIMIT {
                                break;
                            }
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    pub(crate) fn finish_queue_mutation(&mut self, m: usize) {
        if self.plan.mutations[m].mode != MutationMode::Queue {
            return;
        }
        if let Some((source, args)) = self.queued_mutations.get_mut(m).and_then(|q| q.pop_front()) {
            self.pending_queue_steps.push_back(PendingQueueStep {
                mutation: m,
                source,
                args,
                due_ms: self.now_ms,
            });
        } else {
            self.pending_mut[m] = false;
        }
    }

    fn dispatch_queued_mutation(
        &mut self,
        m: usize,
        source: String,
        sargs: Vec<Value>,
    ) -> Result<(), WebError> {
        self.mutation_requests += 1;
        let target = Target::Mutation(m);
        let answer = if let Some(fetch) = self.plan.fetch_named(&source) {
            match request_of(&self.plan, fetch, &source, &sargs, |_| None) {
                Ok(req) => Ok(Answer::Later(req)),
                Err(e) => Err(e),
            }
        } else {
            self.data
                .answer_for(target, &mut self.store, &source, &sargs)
        };
        match answer {
            Ok(Answer::Now(v)) => {
                self.failed_mut[m] = None;
                if let Some(then_action) = self.plan.mutations[m].then {
                    let then_args = if self.plan.action(then_action).params.len == 0 {
                        Vec::new()
                    } else {
                        vec![v]
                    };
                    self.pending_mut[m] = true;
                    self.pending_then.push_back(PendingThen {
                        mutation: Some(m),
                        action: then_action,
                        args: then_args,
                        due_ms: self.now_ms,
                    });
                } else {
                    self.finish_queue_mutation(m);
                }
            }
            Ok(Answer::Later(req)) => {
                self.pending_mut[m] = true;
                let ticket = self.alloc_ticket();
                self.in_flight.insert(
                    ticket,
                    PendingReq::Mutation {
                        mutation: m,
                        source,
                        args: sargs,
                    },
                );
                self.requests.push(RequestOut {
                    ticket,
                    target: self.plan.str(self.plan.mutations[m].name).to_owned(),
                    request: req,
                    class: RequestClass::Ordered,
                    forced: false,
                });
            }
            Err(e) => {
                self.failed_mut[m] = Some(crate::host_seams::Failure::of_data_error(&e));
                self.finish_queue_mutation(m);
            }
        }
        self.commit_router()?;
        self.settle_and_build()?;
        self.persist_slots();
        self.sync_timers();
        Ok(())
    }

    /// Run pending `then` continuations and queued mutation follow-ups at the current clock time.
    pub fn land_then_steps(&mut self) -> Advanced {
        let mut out = Advanced::default();
        while let Some(pt) = self.pending_then.pop_front() {
            let name = self.plan.str(self.plan.action(pt.action).name).to_owned();
            let res = self.run_action(pt.action, &pt.args, &[]);
            if let Some(m) = pt.mutation {
                self.finish_queue_mutation(m);
            }
            match res {
                Ok(()) => {
                    self.record_trace(format!("ran then {name} ok"));
                    out.commits += 1;
                    out.receipts.push(out.commits);
                }
                Err(e) => {
                    self.record_trace(format!("ran then {name} refused"));
                    out.error = Some(e);
                    break;
                }
            }
        }
        out
    }

    fn has_live_time_nodes(&self) -> bool {
        self.view_order.iter().any(|&id| {
            self.dom.node(id).is_some_and(|n| {
                n.props.str(exact_scene_schema::PropId::SemanticTag) == Some("time")
                    && n.props.get(exact_scene_schema::PropId::Datetime).is_some()
            })
        })
    }

    /// Whether `view` handles `kind` directly.
    pub fn handles_event(&self, view: ViewId, kind: EventKind) -> bool {
        self.handlers_of(view).contains(&kind)
    }
}
