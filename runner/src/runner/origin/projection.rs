//! Reply inputs of a refused projection, including the subjects enclosing its failure.

use super::*;
use crate::vm::{Demand, Read};
use exact_plan::Opcode;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

type Components = Option<&'static crate::instance::ComponentLinks>;
type Observe = fn(&ProjectionReads, Code, &Env<'_>, Components);

/// The calls one observation may take, as the VM bounds one evaluation's derive calls.
const CALLS: usize = 65_536;

/// The status reads of a refused publication's evaluations, observed by the entry the
/// requests row selected.
pub(crate) struct ProjectionReads {
    reads: RefCell<HashSet<Read>>,
    /// The call bound cut a walk short, so reads past it are unknown.
    incomplete: Cell<bool>,
    observe: Observe,
}

impl ProjectionReads {
    fn new(observe: Observe) -> Self {
        Self {
            reads: RefCell::default(),
            incomplete: Cell::new(false),
            observe,
        }
    }

    /// Observe the reply inputs of `code`, evaluated in `env`, through the selected entry.
    /// The original evaluation supplies the turn's value or trap.
    #[inline(always)]
    pub(crate) fn body(&self, code: Code, env: &Env<'_>, components: Components) {
        (self.observe)(self, code, env, components)
    }

    /// A record that traces as the requests entry does, for a check of what a site records.
    #[cfg(test)]
    pub(crate) fn traced() -> Self {
        Self::new(trace_projection_reads)
    }

    /// Whether the record holds `read`.
    #[cfg(test)]
    pub(crate) fn holds(&self, read: Read) -> bool {
        self.reads.borrow().contains(&read)
    }
}

/// How a refused publication's reply inputs are traced, kept and compared. Only the
/// requests entry names these, so a product that selects no request links none of them.
pub(crate) struct ReplyInputs<D: DataSource> {
    observe: Observe,
    capture: fn(&Runner<D>, ProjectionReads) -> ReplyStatus,
    changed: fn(&ReplyStatus, &Runner<D>) -> bool,
}

impl<D: DataSource> Copy for ReplyInputs<D> {}
impl<D: DataSource> Clone for ReplyInputs<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D: DataSource> ReplyInputs<D> {
    pub(crate) const LINKED: Self = Self {
        observe: trace_projection_reads,
        capture: capture_reply_status,
        changed: compare_reply_status,
    };
}

fn trace_projection_reads(
    reads: &ProjectionReads,
    code: Code,
    env: &Env<'_>,
    components: Components,
) {
    let _ = Trace::new(reads, components, CALLS).run(code, env);
}

/// Observes through the VM. A settled derive's body and a read resource's gate and family
/// list, with the key of each element the list holds, are walked once each, after the
/// evaluation and from the top, so a cached chain of any length keeps its upstream status
/// reads. Unsettled derive calls share one count; a walk the count cuts short leaves the
/// reads incomplete.
struct Trace<'a> {
    statuses: &'a ProjectionReads,
    derives: RefCell<HashSet<u32>>,
    resources: RefCell<HashSet<usize>>,
    walk: RefCell<Vec<Walk>>,
    depth: Cell<usize>,
    calls: Cell<usize>,
    limit: usize,
    components: Components,
}

/// What a trace walks after its evaluation: a body, or a family's list and its key.
#[derive(Clone, Copy)]
enum Walk {
    Body(Code),
    Family(Code, Code),
}

impl<'a> Trace<'a> {
    fn new(statuses: &'a ProjectionReads, components: Components, limit: usize) -> Self {
        Self {
            statuses,
            derives: RefCell::default(),
            resources: RefCell::default(),
            walk: RefCell::default(),
            depth: Cell::new(0),
            calls: Cell::new(0),
            limit,
            components,
        }
    }

    /// The observed evaluation's result, after every walk it queued.
    fn run(&self, code: Code, env: &Env<'_>) -> Result<Outcome, Trap> {
        let env = Env {
            demand: Some(self),
            ..*env
        };
        let result = self.eval(code, &env);
        let top = Env {
            frames: &[],
            params: &[],
            ..env
        };
        loop {
            let next = self.walk.borrow_mut().pop();
            match next {
                None => break,
                Some(Walk::Body(code)) => drop(self.eval(code, &top)),
                Some(Walk::Family(list, key)) => self.family(list, key, &top),
            }
        }
        result
    }

    /// A family's list, then the key of each element it lists until one refuses, as
    /// settlement runs them.
    fn family(&self, list: Code, key: Code, top: &Env<'_>) {
        let Ok(Outcome {
            value: Value::List(items),
            ..
        }) = self.eval(list, top)
        else {
            return;
        };
        for item in items.iter() {
            let params = std::slice::from_ref(item);
            let keyed = self.eval(key, &Env { params, ..*top });
            if !keyed.is_ok_and(|out| crate::instance::key_text(&out.value).is_some()) {
                return;
            }
        }
    }

    fn eval(&self, code: Code, env: &Env<'_>) -> Result<Outcome, Trap> {
        vm::eval_with(env.plan.code(code), env, &[], self.components, false)
    }
}

impl Demand for Trace<'_> {
    fn read(&self, read: Read, env: &Env<'_>) {
        let Some(target) = status_target(read) else {
            return;
        };
        self.statuses.reads.borrow_mut().insert(read);
        // A resource's statuses follow its gate and a family's list: their status reads are
        // the read's inputs too.
        let Target::Resource(i) = target else {
            return;
        };
        let Some(row) = env.plan.resources.get(i) else {
            return;
        };
        if self.resources.borrow_mut().insert(i) {
            let mut walk = self.walk.borrow_mut();
            walk.extend(
                row.gate
                    .iter()
                    .map(|gate| Walk::Body(env.plan.arg(gate).expr)),
            );
            let family = env.plan.resource_each(row);
            walk.extend(family.map(|(list, key)| Walk::Family(list, key)));
        }
    }

    fn derive(&self, index: u32, env: &Env<'_>, pc: usize) -> Result<Outcome, Trap> {
        let i = index as usize;
        let row = env.plan.derives.get(i).ok_or(Trap::Malformed { pc })?;
        if !row.unsettled {
            if self.derives.borrow_mut().insert(index) {
                self.walk.borrow_mut().push(Walk::Body(row.body));
            }
            let value = env
                .derives
                .get(i)
                .ok_or(Trap::Malformed { pc })?
                .clone()
                .ok_or(Trap::Pending { pc })?;
            return Ok(Outcome {
                value,
                ..Outcome::default()
            });
        }
        let calls = self.calls.get() + 1;
        self.calls.set(calls);
        if calls > self.limit {
            self.statuses.incomplete.set(true);
            return Err(Trap::CallLimit { pc });
        }
        let depth = self.depth.get();
        if depth >= 64 {
            return Err(Trap::CallDepth { pc });
        }
        let linked = self
            .components
            .map(|link| (link.derive)(env.plan, env.frames, index, pc))
            .transpose()?
            .flatten();
        let (body, frames) = match linked {
            Some((code, depth)) => (code, &env.frames[..depth]),
            None => (
                row.body,
                env.plan
                    .owner_frames(env.frames, row.owner, |f| f.region)
                    .ok_or(Trap::BadScope { pc, depth: 0 })?,
            ),
        };
        self.depth.set(depth + 1);
        let result = self.eval(
            body,
            &Env {
                frames,
                params: &[],
                ..*env
            },
        );
        self.depth.set(depth);
        result
    }
}

fn status_target((op, index): Read) -> Option<Target> {
    use Opcode::{
        CurrentResource, FailedMutation, FailedResource, FailureMutation, FailureResource,
        PendingMutation, PendingResource,
    };
    let i = index as usize;
    match op {
        PendingResource | CurrentResource | FailedResource | FailureResource => {
            Some(Target::Resource(i))
        }
        PendingMutation | FailedMutation | FailureMutation => Some(Target::Mutation(i)),
        _ => None,
    }
}

#[derive(PartialEq)]
enum Status<'a> {
    Flag(bool),
    Failure(Option<(&'a str, &'a str, &'a str)>),
}

impl<'a> Status<'a> {
    fn failure(failed: bool, why: Option<&'a crate::failure::Failure>) -> Self {
        Self::Failure(failed.then(|| {
            why.map_or(("error", "it failed", ""), |why| {
                (
                    why.exposed_code(),
                    why.message.as_str(),
                    why.reason.as_str(),
                )
            })
        }))
    }
}

enum KeptStatus {
    Flag(bool),
    Failure(Option<(String, String, String)>),
}

impl KeptStatus {
    fn read(&self) -> Status<'_> {
        match self {
            Self::Flag(flag) => Status::Flag(*flag),
            Self::Failure(failure) => {
                Status::Failure(failure.as_ref().map(|(code, message, reason)| {
                    (code.as_str(), message.as_str(), reason.as_str())
                }))
            }
        }
    }
}

impl From<Status<'_>> for KeptStatus {
    fn from(status: Status<'_>) -> Self {
        match status {
            Status::Flag(flag) => Self::Flag(flag),
            Status::Failure(failure) => Self::Failure(
                failure.map(|(code, message, reason)| (code.into(), message.into(), reason.into())),
            ),
        }
    }
}

/// Status fields read by the most recent refused publication, after rollback, and whether
/// its reads are incomplete.
#[doc(hidden)]
pub struct ReplyStatus(HashMap<(Target, Opcode), KeptStatus>, bool);

fn capture_reply_status<D: DataSource>(runner: &Runner<D>, reads: ProjectionReads) -> ReplyStatus {
    let incomplete = reads.incomplete.get();
    let kept = reads
        .reads
        .into_inner()
        .into_iter()
        .filter_map(|read @ (op, _)| {
            let target = status_target(read)?;
            let value = runner.reply_status(target, op)?;
            Some(((target, op), value.into()))
        })
        .collect();
    ReplyStatus(kept, incomplete)
}

/// Whether settlement changed any status the refused projection read. Incomplete reads
/// compare as changed: any reply may change what the cut walk would have read.
fn compare_reply_status<D: DataSource>(status: &ReplyStatus, runner: &Runner<D>) -> bool {
    status.1
        || status.0.iter().any(|(&(target, op), before)| {
            runner
                .reply_status(target, op)
                .is_some_and(|after| before.read() != after)
        })
}

impl<D: DataSource> Runner<D> {
    #[inline(always)]
    pub(crate) fn projection_reads(&self) -> Option<&ProjectionReads> {
        self.origin()?.projection_reads.as_deref()
    }

    /// The selected reply inputs, for a plan with a resource or mutation whose status a
    /// projection can read.
    #[inline(always)]
    fn reply_inputs(&self) -> Option<ReplyInputs<D>> {
        let statuses = !self.plan.resources.is_empty() || !self.plan.mutations.is_empty();
        self.request_entry
            .filter(|_| statuses)
            .map(|entry| entry.replies)
    }

    /// An empty record of the status reads of the publication about to run.
    #[inline(always)]
    pub(super) fn begin_projection_reads(&self) -> Option<Box<ProjectionReads>> {
        let inputs = self.reply_inputs()?;
        Some(Box::new(ProjectionReads::new(inputs.observe)))
    }

    /// The status fields `reads` names, as they stand after the refused publication's
    /// rollback.
    #[inline(always)]
    pub(super) fn kept_reply_status(&self, reads: ProjectionReads) -> Option<ReplyStatus> {
        Some((self.reply_inputs()?.capture)(self, reads))
    }

    /// Whether settlement changed any status the most recent refused publication read.
    #[doc(hidden)]
    pub fn origin_reply_status_changed(&self) -> bool {
        match (self.origin_reply_status(), self.reply_inputs()) {
            (Some(status), Some(inputs)) => (inputs.changed)(status, self),
            _ => false,
        }
    }

    pub(crate) fn record_projection(&self, code: Code, env: &Env<'_>) {
        if let Some(reads) = self.projection_reads() {
            reads.body(code, env, self.links.components);
        }
    }

    #[inline]
    pub(crate) fn observe_projection<T>(
        &self,
        code: Code,
        env: &Env<'_>,
        result: Result<T, Trap>,
    ) -> Result<T, Trap> {
        if result
            .as_ref()
            .is_err_and(|trap| !matches!(trap, Trap::Pending { .. }))
        {
            self.record_projection(code, env);
        }
        result
    }

    #[inline]
    pub(crate) fn eval_projection_body(&self, code: Code, env: &Env<'_>) -> Result<Outcome, Trap> {
        self.observe_projection(code, env, vm::eval(self.plan.code(code), env, &[]))
    }

    /// Resource `i`'s argument, of `row`, runs because its gate is open, and a family
    /// member's because its family lists its element under its key: the gate's reads, the
    /// family's list and the member's key are inputs of the argument's refusal too. The
    /// first element listed under a key makes its request, so the keys of the elements
    /// before the member's decide which element that is, and are inputs too.
    pub(crate) fn observe_argument<T>(
        &self,
        i: usize,
        row: &exact_plan::ResourcesRow,
        env: &Env<'_>,
        result: &Result<T, Trap>,
    ) {
        let refused = result
            .as_ref()
            .is_err_and(|trap| !matches!(trap, Trap::Pending { .. }));
        if !refused || self.projection_reads().is_none() {
            return;
        }
        let top = Env {
            params: &[],
            ..*env
        };
        for gate in row.gate.iter() {
            self.record_projection(self.plan.arg(gate).expr, env);
        }
        let Some(member) = self.member(i) else {
            return;
        };
        let Some((list, key)) = self.plan.resource_each(self.resource_row(member.family)) else {
            return;
        };
        self.record_projection(list, &top);
        let Ok(Outcome {
            value: Value::List(items),
            ..
        }) = vm::eval(self.plan.code(list), &top, &[])
        else {
            return;
        };
        for item in items.iter() {
            let keyed = Env {
                params: std::slice::from_ref(item),
                ..top
            };
            self.record_projection(key, &keyed);
            let text = vm::eval(self.plan.code(key), &keyed, &[])
                .ok()
                .and_then(|out| crate::instance::key_text(&out.value));
            if text.is_none_or(|text| text == member.key) {
                return;
            }
        }
    }

    pub(crate) fn check_derive(
        &self,
        i: usize,
        env: &Env<'_>,
        value: &Value,
    ) -> Result<(), RunnerError> {
        let row = &self.plan.derives[i];
        if self.conforms(value, row.ty) {
            return Ok(());
        }
        self.record_projection(row.body, env);
        let name = self.plan.str(row.name).to_string();
        Err(if value.typed(&self.plan, row.ty) {
            RunnerError::NonFiniteValue { name }
        } else {
            RunnerError::DeriveType { derive: name }
        })
    }

    fn reply_status(&self, target: Target, op: Opcode) -> Option<Status<'_>> {
        use Opcode::{
            CurrentResource, FailedMutation, FailedResource, FailureMutation, FailureResource,
            PendingMutation, PendingResource,
        };
        Some(match (target, op) {
            (Target::Resource(i), PendingResource) => Status::Flag(self.resources.get(i)?.pending),
            (Target::Resource(i), CurrentResource) => Status::Flag(self.resources.get(i)?.current),
            (Target::Resource(i), FailedResource) => {
                Status::Flag(self.resources.get(i)?.failed_args.is_some())
            }
            (Target::Resource(i), FailureResource) => {
                let row = self.resources.get(i)?;
                Status::failure(row.failed_args.is_some(), row.failed_why.as_ref())
            }
            (Target::Mutation(i), PendingMutation) => Status::Flag(*self.pending_mut.get(i)?),
            (Target::Mutation(i), FailedMutation) => {
                Status::Flag(self.failed_mut.get(i)?.is_some())
            }
            (Target::Mutation(i), FailureMutation) => {
                let why = self.failed_mut.get(i)?.as_ref();
                Status::failure(why.is_some(), why)
            }
            _ => return None,
        })
    }

    /// The typed resource or mutation a pending ticket would settle.
    #[doc(hidden)]
    pub fn reply_target(&self, ticket: u64) -> Option<Target> {
        self.pending
            .iter()
            .find(|row| row.ticket == ticket)
            .map(|row| row.target)
    }

    /// The store's revision: a reply whose turn writes the store advances it.
    #[doc(hidden)]
    pub fn reply_store_revision(&self) -> u64 {
        self.store.revision()
    }

    /// The target's retained answer, excluding optimistic overlays.
    #[doc(hidden)]
    pub fn reply_value(&self, target: Target) -> Option<&Value> {
        let Target::Resource(i) = target else {
            return None;
        };
        self.resources
            .get(i)?
            .state
            .as_ref()
            .map(|state| state.value.get(&self.plan))
    }

    /// A failed reply can commit its target's failure while its public turn is refused.
    /// Retry the owed projection without admitting any effects of that refused turn.
    #[doc(hidden)]
    pub fn origin_reply_changed(&mut self) -> bool {
        let state = self.origin_mut().expect("an origin collects this reply");
        state.refused_publication = false;
        !state.owed.is_empty()
    }
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
