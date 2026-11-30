//! Plan-selected questions and the transactional outbox carried by the core door.
#![forbid(unsafe_code)]

use exact_core::demand::bindings::Readers;
use exact_core::door::CapabilityRecord;
use exact_core::{CoreFault, Turn};
use exact_core_eval::{ResourcePart, Scope, Step, Trap};
use exact_plan::{FetchesRow, Plan, TypeKind, TypesId, Value};
use std::collections::{BTreeMap, HashMap};

mod book;
mod mutations;
pub use book::{Book, MutationEffects};
use mutations::MutationChanges;
pub use mutations::{Due, Send};

pub type Lower = fn(&[u8]) -> Result<Vec<Step>, String>;
pub type Run = fn(&[Step], &Plan, &mut dyn Scope) -> Result<Value, Trap>;
pub type DataLink = fn(&Plan, Lower, Option<FetchLink>) -> Result<Box<dyn Book>, String>;
pub const SOURCES: DataLink = lower::<true, true>;
pub const READS: DataLink = lower::<false, false>;
pub const HTTP_SENDS: DataLink = lower::<true, false>;

pub type FetchRequest = fn(&Plan, &FetchesRow, &[Value]) -> Option<HttpRequest>;
/// A reply decoded against the value its target holds: what the reply leaves equal is the
/// held value's own allocation.
pub type FetchReply = fn(&Plan, &FetchesRow, TypesId, &[u8], Option<&Value>) -> Option<Value>;

#[derive(Clone, Copy)]
pub struct FetchLink {
    pub request: FetchRequest,
    pub reply: FetchReply,
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(debug_assertions, derive(Debug))]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone)]
#[cfg_attr(debug_assertions, derive(Debug))]
pub struct HttpWork {
    pub target: String,
    pub request: HttpRequest,
    pub forced: bool,
}

pub struct IssuedHttp {
    pub capability: Capability,
    pub work: HttpWork,
}

/// Issued work's authority. Only the book issues one; its target is read from the
/// live issuing record, never from the bearer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability {
    ticket: u64,
    record: CapabilityRecord,
}

impl Capability {
    pub fn ticket(&self) -> u64 {
        self.ticket
    }
    pub fn record(&self) -> CapabilityRecord {
        self.record
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Resource(usize),
    Mutation { index: usize, fetch: Option<usize> },
}

#[derive(Clone)]
#[cfg_attr(debug_assertions, derive(Debug))]
pub struct Call {
    pub target: String,
    pub source: String,
    pub args: Vec<u8>,
}

pub struct Issued {
    pub capability: Capability,
    pub call: Call,
}

struct Resource {
    name: String,
    source: String,
    pub ty: TypesId,
    pub placeholder: Value,
    args: Vec<Vec<Step>>,
    gate: Option<Vec<Step>>,
    asked: Option<Vec<Value>>,
    active: Option<Capability>,
    closed: bool,
    pub binding: usize,
    fetch: Option<(FetchesRow, FetchLink)>,
    in_flight_http: Option<HttpRequest>,
}

impl Resource {
    /// Asking a question equal to the last one preserves its settled state.
    pub fn ask(
        &self,
        plan: &Plan,
        run: Run,
        scope: &mut dyn Scope,
        force: bool,
    ) -> Result<Option<Question>, Trap> {
        if let Some(gate) = self.gate.as_deref() {
            if run(gate, plan, scope)? != Value::Bool(true) {
                return Ok((!self.closed).then_some(Question::Close));
            }
        }
        let args = self
            .args
            .iter()
            .map(|arg| run(arg, plan, scope))
            .collect::<Result<Vec<_>, _>>()?;
        arguments(&args, None)?;
        if !force && self.asked.as_ref() == Some(&args) {
            return Ok(None);
        }
        let work = if let Some((row, fetch)) = &self.fetch {
            let Some(request) = (fetch.request)(plan, row, &args) else {
                return Ok(Some(Question::Rejected { args }));
            };
            if !force && !self.closed && self.in_flight_http.as_ref() == Some(&request) {
                return Ok(Some(Question::Reuse { args }));
            }
            Work::Http(HttpWork {
                target: self.name.clone(),
                request,
                forced: force || self.closed,
            })
        } else {
            Work::Call(Call {
                target: self.name.clone(),
                source: self.source.clone(),
                args: Value::list(args.clone()).to_bytes(),
            })
        };
        Ok(Some(Question::Ask { args, work }))
    }

    pub fn is_http(&self) -> bool {
        self.fetch.is_some()
    }

    pub fn decode(&self, plan: &Plan, body: &[u8], held: Option<&Value>) -> Option<Value> {
        let (row, fetch) = self.fetch.as_ref()?;
        (fetch.reply)(plan, row, self.ty, body, held)
    }
}

fn arguments(args: &[Value], pc: Option<usize>) -> Result<(), Trap> {
    match args.iter().position(|arg| !finite(arg)) {
        Some(argument) => Err(Trap::NonFiniteSourceArgument { pc, argument }),
        None => Ok(()),
    }
}

/// Every executor must be able to carry an argument.
pub fn finite(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.is_finite(),
        Value::Option(Some(value)) => finite(value),
        Value::List(items) | Value::Record(items) => items.iter().all(finite),
        _ => true,
    }
}

#[inline]
pub fn cell(plan: &Plan, resource: usize, part: ResourcePart) -> usize {
    plan.slots.len() + resource * 3 + part as usize
}

pub enum Question {
    Close,
    Reuse { args: Vec<Value> },
    Rejected { args: Vec<Value> },
    Ask { args: Vec<Value>, work: Work },
}

#[derive(Clone)]
#[cfg_attr(debug_assertions, derive(Debug))]
pub enum Work {
    Call(Call),
    Http(HttpWork),
}

impl Question {
    #[inline]
    pub fn pending(&self) -> bool {
        matches!(self, Self::Ask { .. } | Self::Reuse { .. })
    }
    #[inline]
    pub fn failed(&self) -> bool {
        matches!(self, Self::Rejected { .. })
    }
}

#[derive(Default)]
pub struct Events {
    pub released: Vec<u64>,
    pub cancelled: Vec<u64>,
}

#[cfg_attr(all(test, debug_assertions), derive(Default))]
struct Data<const SENDS: bool = true, const CALLS: bool = true> {
    pub resources: Vec<Resource>,
    local_slots: usize,
    mutation_by_slot: BTreeMap<exact_plan::SlotsId, usize>,
    next: u64,
    issued: Vec<Issued>,
    http: Vec<IssuedHttp>,
    cancelled: Vec<u64>,
    // Terminal cancellations must still answer late deliveries by their original identity.
    retired: Readers,
    // Each live ticket's target, read at delivery from the issuing record.
    live: HashMap<u64, (Capability, Target)>,
    pending_failures: Vec<(Target, u64)>,
    events: Events,
    mutations: Vec<mutations::Mutation>,
    due: mutations::Deadlines,
    // Sends are numbered when sent, so a concluded failure orders against replies.
    sent: u64,
    refresh_writers: Vec<usize>,
    #[cfg(all(test, debug_assertions))]
    refresh_reads: std::cell::Cell<usize>,
    fetch_by_source: BTreeMap<u32, usize>,
    fetch_link: Option<FetchLink>,
}

pub enum TicketState {
    Live,
    Consumed,
    Cancelled,
    Unknown,
}

struct PreparedQuestion {
    index: usize,
    question: Question,
    cap: Option<Capability>,
    http: Option<HttpRequest>,
    // Tickets released and cancelled in this turn before `cap`, for a target refreshed again.
    early: Vec<(Capability, Work)>,
}

struct Prepared {
    changes: Vec<PreparedQuestion>,
    cancelled: Vec<u64>,
    retired: Readers,
    next: u64,
    sent: u64,
    sends: Vec<(Capability, Target, Work)>,
    mutations: BTreeMap<usize, mutations::Mutation>,
    refresh_writers: BTreeMap<usize, usize>,
}

impl Prepared {
    fn issue(&mut self, turn: &mut Turn<'_>) -> Result<Capability, CoreFault> {
        let cap = Capability {
            ticket: self.next,
            record: turn.issue_work()?,
        };
        self.next = self
            .next
            .checked_add(1)
            .ok_or(CoreFault::ResourceExhausted)?;
        Ok(cap)
    }

    fn retire(&mut self, turn: &mut Turn<'_>, cap: Capability) -> Result<(), CoreFault> {
        turn.cancel_work(cap.record)?;
        self.cancelled.push(cap.ticket);
        self.retired
            .insert(usize::try_from(cap.ticket).map_err(|_| CoreFault::OutOfBounds)?);
        Ok(())
    }
}

impl<const SENDS: bool, const CALLS: bool> Data<SENDS, CALLS> {
    pub fn cell(&self, resource: usize, part: ResourcePart) -> usize {
        self.local_slots + resource * 3 + part as usize
    }
    /// The target of a live capability, from its issuing record.
    pub fn target(&self, cap: Capability) -> Option<Target> {
        self.live
            .get(&cap.ticket)
            .filter(|(issued, _)| *issued == cap)
            .map(|&(_, target)| target)
    }

    pub fn state(&self, cap: Capability) -> TicketState {
        if self.target(cap).is_some() {
            TicketState::Live
        } else if usize::try_from(cap.ticket).is_ok_and(|ticket| self.retired.contains(ticket)) {
            TicketState::Cancelled
        } else if cap.ticket > 0 && cap.ticket < self.next {
            TicketState::Consumed
        } else {
            TicketState::Unknown
        }
    }

    pub fn prepare(
        &mut self,
        plan: &Plan,
        turn: &mut Turn<'_>,
        questions: BTreeMap<usize, Question>,
        mutations: MutationChanges,
    ) -> Result<Prepared, CoreFault> {
        let mut changes = Vec::new();
        let mut cancelled = Vec::new();
        changes.try_reserve(questions.len())?;
        cancelled.try_reserve(questions.len())?;
        let mut prepared = Prepared {
            changes,
            cancelled,
            retired: self.retired.clone(),
            next: self.next,
            sent: self.sent,
            sends: Vec::new(),
            mutations: BTreeMap::new(),
            refresh_writers: BTreeMap::new(),
        };
        // A target refreshed by two settlements of one turn is asked twice: the first
        // request is released and cancelled by the second.
        let mut repeats = BTreeMap::new();
        for &resource in &mutations.refresh {
            *repeats.entry(resource).or_insert(0usize) += 1;
        }
        for (index, question) in questions {
            if let Some(cap) = self.resources[index]
                .active
                .filter(|_| !matches!(&question, Question::Reuse { .. }))
            {
                prepared.retire(turn, cap)?;
            }
            let mut early = Vec::new();
            if let Question::Ask { work, .. } = &question {
                for _ in 1..repeats.get(&index).copied().unwrap_or(0) {
                    early.try_reserve(1)?;
                    let cap = prepared.issue(turn)?;
                    prepared.cancelled.try_reserve(1)?;
                    prepared.retire(turn, cap)?;
                    early.push((cap, work.clone()));
                }
            }
            let issue = match &question {
                Question::Close | Question::Reuse { .. } | Question::Rejected { .. } => None,
                Question::Ask { .. } => Some(prepared.issue(turn)?),
            };
            let http = match &question {
                Question::Ask {
                    work: Work::Http(work),
                    ..
                } => Some(work.request.clone()),
                _ => None,
            };
            prepared.changes.push(PreparedQuestion {
                index,
                question,
                cap: issue,
                http,
                early,
            });
        }
        if SENDS {
            self.prepare_mutations(plan, turn, mutations, &mut prepared)?;
        } else {
            prepared.cancelled.sort_unstable();
        }
        let mut calls = 0;
        let mut http = 0;
        let mut count = |work: &Work, releases| match work {
            Work::Call(_) => calls += releases,
            Work::Http(_) => http += releases,
        };
        for q in &prepared.changes {
            if let Question::Ask { work, .. } = &q.question {
                count(work, q.early.len() + 1);
            }
        }
        for (_, _, work) in &prepared.sends {
            count(work, 1);
        }
        self.issued.try_reserve(calls)?;
        self.http.try_reserve(http)?;
        self.events.released.try_reserve(calls + http)?;
        self.live.try_reserve(calls + http)?;
        self.cancelled.try_reserve(prepared.cancelled.len())?;
        self.events
            .cancelled
            .try_reserve(prepared.cancelled.len())?;
        Ok(prepared)
    }

    pub fn install(&mut self, prepared: Prepared, now: f64) {
        self.next = prepared.next;
        self.sent = prepared.sent;
        self.retired = prepared.retired;
        for PreparedQuestion {
            index,
            question,
            cap,
            http,
            early,
        } in prepared.changes
        {
            let row = &mut self.resources[index];
            if let Question::Reuse { args } = question {
                row.asked = Some(args);
                continue;
            }
            row.active = cap;
            row.in_flight_http = http;
            row.closed = matches!(&question, Question::Close);
            row.asked = match question {
                Question::Close => None,
                Question::Reuse { .. } => unreachable!("kept the in-flight request"),
                Question::Rejected { args } => Some(args),
                Question::Ask { args, work } => {
                    for (capability, work) in early {
                        self.events.released.push(capability.ticket);
                        match work {
                            Work::Call(call) => self.issued.push(Issued { capability, call }),
                            Work::Http(work) => self.http.push(IssuedHttp { capability, work }),
                        }
                    }
                    let capability = cap.expect("prepared work recorded a ticket");
                    self.events.released.push(capability.ticket);
                    self.live
                        .insert(capability.ticket, (capability, Target::Resource(index)));
                    match work {
                        Work::Call(call) => self.issued.push(Issued { capability, call }),
                        Work::Http(work) => self.http.push(IssuedHttp { capability, work }),
                    }
                    Some(args)
                }
            }
        }
        for ticket in prepared.cancelled {
            self.live.remove(&ticket);
            self.cancelled.push(ticket);
            self.events.cancelled.push(ticket);
        }
        if SENDS {
            for (index, mutation) in prepared.mutations {
                self.install_row(index, mutation, now);
            }
        }
        for (index, count) in prepared.refresh_writers {
            self.refresh_writers[index] = count;
        }
        for (capability, target, work) in prepared.sends {
            self.events.released.push(capability.ticket);
            if !self.retired.contains(capability.ticket as usize) {
                self.live.insert(capability.ticket, (capability, target));
            }
            match work {
                Work::Call(call) => self.issued.push(Issued { capability, call }),
                Work::Http(work) => self.http.push(IssuedHttp { capability, work }),
            }
        }
    }

    pub fn reserve_failure(&mut self) -> Result<(), CoreFault> {
        Ok(self.pending_failures.try_reserve(1)?)
    }

    pub fn pending_failures(&self) -> &[(Target, u64)] {
        &self.pending_failures
    }

    pub fn settled_failures(&mut self) {
        self.pending_failures.clear();
    }

    /// The door consumed a live ticket. A refused commit leaves its failure for the next turn.
    pub fn spent(&mut self, cap: Capability, refused: bool) {
        let Some((_, target)) = self.live.remove(&cap.ticket) else {
            return;
        };
        match target {
            Target::Resource(index) => {
                if refused {
                    self.pending_failures.push((target, 0));
                }
                self.resources[index].active = None;
                self.resources[index].in_flight_http = None;
            }
            Target::Mutation { index, .. } if refused => {
                let seq = self.remove_mutation(index, cap);
                self.pending_failures.push((target, seq));
            }
            Target::Mutation { .. } => {}
        }
    }

    pub fn decode_mutation(
        &self,
        plan: &Plan,
        index: usize,
        fetch: usize,
        body: &[u8],
    ) -> Option<Value> {
        let row = &plan.fetches[fetch];
        (self.fetch_link?.reply)(plan, row, plan.mutations[index].ty, body, None)
    }

    pub fn take_calls(&mut self) -> Vec<Issued> {
        std::mem::take(&mut self.issued)
    }

    pub fn take_http(&mut self) -> Vec<IssuedHttp> {
        std::mem::take(&mut self.http)
    }

    pub fn take_cancelled(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.cancelled)
    }

    pub fn take_events(&mut self) -> Events {
        std::mem::take(&mut self.events)
    }
}

#[inline(never)]
fn lower<const SENDS: bool, const CALLS: bool>(
    plan: &Plan,
    lower: Lower,
    fetch: Option<FetchLink>,
) -> Result<Box<dyn Book>, String> {
    let fetches: BTreeMap<_, _> = plan
        .fetches
        .iter()
        .map(|row| (plan.sources[row.source.0 as usize].name.0, row))
        .collect();
    let mut resources = Vec::with_capacity(plan.resources.len());
    for row in &plan.resources {
        let name = plan.str(row.name);
        let source = plan.str(row.source);
        let signature = plan
            .sources
            .iter()
            .find(|s| s.name == row.source)
            .ok_or_else(|| format!("declare the source signature for {source}"))?;
        // A reply settles the resource's own type, which the plan must declare alike.
        let ty = row.ty;
        if signature.ty != ty || signature.params.len != row.args.len {
            return Err(format!("declare {name} with its source's signature"));
        }
        if !stand_in_fits(plan, ty) {
            return Err(format!("bound the depth and size of {name}'s type"));
        }
        let placeholder = if row.placeholder_value.len != 0 {
            Value::from_bytes(plan.bytes(row.placeholder_value)).ok()
        } else {
            zero(plan, row.ty)
        }
        .filter(|value| value.conforms(plan, row.ty))
        .ok_or_else(|| format!("declare a stand-in of the resource's type for {name}"))?;
        let body = |i| lower(plan.code(plan.arg(i).expr));
        resources.push(Resource {
            name: name.into(),
            source: source.into(),
            ty,
            placeholder,
            args: row.args.iter().map(body).collect::<Result<_, _>>()?,
            gate: row.gate.iter().next().map(body).transpose()?,
            asked: None,
            active: None,
            closed: false,
            binding: 0,
            in_flight_http: None,
            fetch: fetches
                .get(&row.source.0)
                .map(|r| {
                    fetch
                        .map(|link| ((*r).clone(), link))
                        .ok_or("link the declared HTTP sources")
                })
                .transpose()?,
        });
    }
    Ok(Box::new(Data::<SENDS, CALLS> {
        resources,
        local_slots: plan.slots.len(),
        mutation_by_slot: if SENDS {
            plan.mutations
                .iter()
                .enumerate()
                .map(|(i, m)| (m.slot, i))
                .collect()
        } else {
            BTreeMap::new()
        },
        next: 1,
        issued: Vec::new(),
        http: Vec::new(),
        cancelled: Vec::new(),
        retired: Readers::default(),
        live: HashMap::new(),
        pending_failures: Vec::new(),
        events: Events::default(),
        mutations: if SENDS {
            vec![mutations::Mutation::default(); plan.mutations.len()]
        } else {
            Vec::new()
        },
        due: if SENDS
            && plan
                .mutations
                .iter()
                .any(|r| r.mode == exact_plan::MutationMode::Queue || r.then.is_some())
        {
            mutations::Deadlines::new(plan.mutations.len())
        } else {
            Default::default()
        },
        sent: 0,
        refresh_writers: vec![0; plan.resources.len()],
        #[cfg(all(test, debug_assertions))]
        refresh_reads: std::cell::Cell::new(0),
        fetch_by_source: plan
            .fetches
            .iter()
            .enumerate()
            .map(|(index, row)| (plan.sources[row.source.0 as usize].name.0, index))
            .collect(),
        fetch_link: fetch,
    }))
}

/// Deepest nesting a settled type may have: its stand-in, projection and
/// conformance each recurse once per level.
pub const TYPE_DEPTH: u32 = 64;
/// Most values a stand-in may expand to.
pub const STAND_IN_VALUES: u64 = 4096;

/// Whether a type's nesting and its stand-in's expanded size are within the bounds,
/// computed without recursion and once per type.
pub fn stand_in_fits(plan: &Plan, ty: TypesId) -> bool {
    let mut measured: BTreeMap<u32, (u32, u64)> = BTreeMap::new();
    let mut stack = vec![(ty, false)];
    // Each type expands once in an acyclic graph; more expansions mean a cycle.
    let mut expansions = plan.types.len() + plan.fields.len() + 1;
    while let Some((at, ready)) = stack.pop() {
        if measured.contains_key(&at.0) {
            continue;
        }
        let Some(row) = plan.types.get(at.0 as usize) else {
            return false;
        };
        let fields: Vec<TypesId> = row.fields.iter().map(|f| plan.field(f).ty).collect();
        let children = fields.iter().copied().chain(row.elem);
        if !ready {
            expansions = match expansions.checked_sub(1) {
                Some(left) => left,
                None => return false,
            };
            stack.push((at, true));
            stack.extend(
                children
                    .filter(|c| !measured.contains_key(&c.0))
                    .map(|c| (c, false)),
            );
            continue;
        }
        let mut depth = 0;
        let mut size: u64 = 1;
        for child in children {
            let Some(&(d, n)) = measured.get(&child.0) else {
                return false;
            };
            depth = depth.max(d);
            if row.kind == TypeKind::Record {
                size = size.saturating_add(n);
            }
        }
        measured.insert(at.0, (depth + 1, size));
    }
    measured
        .get(&ty.0)
        .is_some_and(|&(depth, size)| depth <= TYPE_DEPTH && size <= STAND_IN_VALUES)
}

fn zero(plan: &Plan, ty: TypesId) -> Option<Value> {
    let row = plan.type_(ty);
    Some(match row.kind {
        TypeKind::Number => Value::Number(0.),
        TypeKind::String => Value::str(
            row.fields
                .iter()
                .next()
                .map_or("", |f| plan.str(plan.field(f).name)),
        ),
        TypeKind::Bool => Value::Bool(false),
        TypeKind::Unit => Value::Unit,
        TypeKind::Option => Value::NONE,
        TypeKind::List => Value::list(Vec::new()),
        TypeKind::Record => Value::record(
            row.fields
                .iter()
                .map(|f| zero(plan, plan.field(f).ty))
                .collect::<Option<_>>()?,
        ),
    })
}
