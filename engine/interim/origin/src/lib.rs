//! The interim engine over a plan with an origin collection (LLP 1172.026.006 §9, patch 3):
//! up to eight admitted edits folded over one acknowledged window, one posted at a time,
//! on the hostless runner.
//!
//! A host whose delivered plan is a collection envelope names [`Collecting`]; any other
//! names nothing here. The engine decodes the envelope with the port admitted, gives the
//! inner plan one root slot holding the presented window and points the declared repeat's
//! subject at it, and runs the runner over [`OriginSource`], which selects the runner's
//! collection entries. Work for the origin port leaves through [`Collections`] with a
//! capability minted for that one open, edit or read; answers return through
//! [`Collections::deliver_collection`].
//!
//! The answers do not enter as a variant of the ordinary `Reply`: every product that
//! clones, drops or journals a `Reply` would compile its arm. The selected receiver
//! checks the same identity before consuming anything (session, construction, ticket,
//! owner, the answer's kind and an edit's operation), then the answer's shape against the
//! work it answers, and records the answer's turn through the interim's turn record, so
//! only a plan with a collection links its door.
//!
//! This engine owns the collection's edit decision at each recorded turn's boundary, once
//! its record is written ([`Answering::turn_recorded`]): an accepted turn admits one edit
//! holding every point its commits kept, any other discards them. What is owed is published
//! after the public entry that recorded an accepted turn has returned, as a public turn of
//! its own caused by the latest delivery whose projection it carries.
#![forbid(unsafe_code)]

use exact_collection_api::{self as records, Cut, Row};
use exact_collection_door::{
    collection_id, CollectionKind, CollectionOp, CollectionReply, CollectionWork, Collections,
    Edit, EditDelivery, EditReply, OperationId, OriginHead, OriginRefusal, ReplaceRefusal, Write,
};
use exact_engine_api::reply_authority::{ReplyEpoch, ReplyStamp};
use exact_engine_api::*;
use exact_engine_interim::{
    http, Answering, Calling, Capability as InterimCapability, CapturesShown, Declared, Interim,
    Linked, ReplyStatus, TicketHistory,
};
use exact_plan::collection::{Admission, CollectionPlan, Declaration, SERVED};
use exact_plan::{Code, Opcode, Plan, SlotsId, SlotsRow, TypeKind, TypesId, TypesRow, Value};
use exact_runner::runner::{
    CaptureEntry, DrawRefusal, Draws, Field, Head, Op, OriginAnswer, OriginCounts, OriginState,
    OriginWork, Point, PortRefusal, ProjectedOrderLinks, RecordedDraw, WindowLinks, RECOVERY,
};
use exact_runner::{Outcome, RequestOut, Runner};
use std::collections::BTreeMap;

pub use catalog::{catalog, descriptor, shape_id};
pub use exact_engine_interim::Application;
pub use exact_runner::runner::notebook_write_stamps;
pub use links::{
    development_plan, reads_elapsed_clock, reads_wall_clock, ClockEntries, CollectionLinks,
    SelectedCollection,
};
pub use paged::{PageCounts, PageLoop, PageSlot, PagingLinks};
pub use served::{ServedCounts, SourceCapability};

mod application;
mod catalog;
mod development;
#[cfg(test)]
mod development_tests;
mod links;
#[cfg(test)]
mod measure_tests;
mod paged;
mod served;
#[cfg(test)]
mod served_outcome_tests;
#[cfg(test)]
mod served_tests;
#[cfg(test)]
mod set_places_tests;

/// Each set site's field places, by site: `read` once for each distinct argument however
/// many set sites share it, as admission reads it. A plan with no set allocates none.
fn set_places(
    sites: &[exact_plan::collection::WriteSite],
    mut read: impl FnMut(&exact_plan::collection::WriteSite) -> Option<Vec<u32>>,
) -> BTreeMap<usize, Vec<u32>> {
    let set = exact_plan::collection::Operation::Set;
    let mut read_at = BTreeMap::new();
    let mut places = BTreeMap::new();
    for (at, site) in sites.iter().enumerate().filter(|(_, s)| s.operation == set) {
        let read = read_at
            .entry(site.argument.offset)
            .or_insert_with(|| read(site));
        if let Some(read) = read {
            places.insert(at, read.clone());
        }
    }
    places
}

/// The runner's two independent sources of effects.
pub struct OriginSource<A: Application = Declared> {
    application: A,
    state: Option<Box<OriginState>>,
    /// The capture the collection links selected: stamped only for Notebook's write stamps.
    capture: CaptureEntry<Self>,
    /// The latest delivery, whose projection an owed publication carries.
    owed_by: Ticket,
    /// An accepted turn left a publication due; the public entry runs it once it returns.
    due: bool,
}

impl<A: Application> Default for OriginSource<A> {
    fn default() -> Self {
        Self::fresh()
    }
}

impl<A: Application> TicketHistory for OriginSource<A> {
    fn finished_ticket(&mut self, ticket: Ticket, verdict: Verdict) {
        self.application.finished_ticket(ticket, verdict);
    }
    fn ticket_verdict(&self, ticket: Ticket) -> Option<Verdict> {
        self.application.ticket_verdict(ticket)
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        self.application.keep_finished_tickets()
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {
        self.application.visit_ticket();
    }
}

impl<A: Application> Answering for OriginSource<A> {
    const CALLS: bool = A::CALLS;
    const SETTLES_ABORTS: bool = true;
    type Clock = A::Clock;
    const LEGACY_CLOCK: bool = A::LEGACY_CLOCK;
    const CAPTURES_SHOWN: bool = A::CAPTURES_SHOWN;
    fn fresh() -> Self {
        Self {
            application: A::fresh(),
            state: None,
            capture: CaptureEntry::PLAIN,
            owed_by: 0,
            due: false,
        }
    }
    fn issued(&mut self, out: &RequestOut, capability: &InterimCapability) -> bool {
        self.application.issued(out, capability)
    }
    fn released(&mut self) -> Vec<Call<InterimCapability>> {
        self.application.released()
    }
    fn land(&mut self, plan: &Plan, ticket: Ticket, reply: Reply) -> Result<Outcome, String> {
        self.application.land(plan, ticket, reply)
    }
    fn wrote(
        runner: &mut Runner<Self>,
        verdict: Verdict,
        writes: &mut Vec<exact_engine_api::Write>,
    ) {
        A::wrote_from(runner, |source| &mut source.application, verdict, writes);
    }

    fn reply_status(runner: &Runner<Self>) -> Option<&ReplyStatus> {
        runner.origin_reply_status()
    }

    fn reply_status_changed(runner: &Runner<Self>) -> bool {
        runner.origin_reply_status_changed()
    }

    fn turn_recorded(
        engine: &mut Interim<Self>,
        verdict: Verdict,
        wrote_slot: bool,
        changed_reply: bool,
    ) {
        if let Some(runner) = engine.selected_runner() {
            let accepted = verdict == Verdict::Accepted;
            let mut due = runner.origin_turn_ended(accepted, wrote_slot || changed_reply);
            if !accepted && changed_reply {
                due |= runner.origin_reply_changed();
            }
            runner.data().due |= due;
        }
    }
}

impl<A: Application + CapturesShown> CapturesShown for OriginSource<A> {}

/// What the session needs to reach its origin: the app's ID, the writer epoch and the
/// source of the 16-byte draws for made keys.
pub struct Origin {
    pub app_id: String,
    pub epoch: u64,
    pub draws: Draws,
}

/// A capability of this engine's one-shot work: the inner engine's, or a served
/// collection's request, which this engine mints and answers itself.
#[derive(Clone, Debug)]
pub enum Capability {
    Engine(InterimCapability),
    Source(SourceCapability),
}

/// A capability for one collection operation, minted when the work is taken.
#[derive(Clone, Debug)]
pub struct CollectionCapability {
    ticket: Ticket,
    session: u64,
    generation: u64,
    owner: u64,
    stamp: ReplyStamp,
    kind: CollectionKind,
}

impl CollectionCapability {
    /// The operation this capability was minted for.
    pub fn kind(&self) -> CollectionKind {
        self.kind
    }
}

/// Collection tickets are numbered apart from the runner's request tickets, so a turn
/// record's `Deliver` names one work item.
const FIRST_TICKET: Ticket = 1 << 48;
const OWNER: u64 = 1;

/// One issued capability: its kind, an edit's operation, a read's demand, and whether an
/// answer spent it.
#[derive(Clone, Copy)]
struct Issued {
    kind: CollectionKind,
    op: Option<OperationId>,
    read: u64,
    spent: bool,
}

struct Door {
    epoch: ReplyEpoch,
    next: Ticket,
    issued: BTreeMap<Ticket, Issued>,
}

struct Pending<A: Application = Declared> {
    declaration: Declaration,
    window: SlotsId,
    key_index: usize,
    window_links: Option<&'static WindowLinks>,
    projected: Option<(usize, bool, &'static ProjectedOrderLinks)>,
    paging: Option<&'static exact_runner::runner::PageLinks>,
    capture: CaptureEntry<OriginSource<A>>,
    sets: BTreeMap<usize, Vec<u32>>,
    epoch: u64,
    draws: Draws,
}

/// The interim engine over a collection plan.
pub struct Collecting<A: Application = Declared> {
    engine: Calling<OriginSource<A>>,
    session: u64,
    door: Door,
    app_id: String,
    collection: records::CollectionId,
    shape: u32,
    pending: Option<Pending<A>>,
    viewport: Viewport,
    fields: Vec<RowField>,
    check_window: Option<links::CheckWindow>,
    /// A served collection's source; none for an origin collection, which pays a pointer.
    served: Option<Box<served::Served>>,
}

/// The shape version rows carry in this slice's descriptor.
const SHAPE_VERSION: u32 = 1;

impl Collecting {
    /// Open an ascending primary-key origin or a flat served collection with
    /// [`CollectionLinks::FLAT`]: a declaration that needs another entry is refused by name,
    /// and [`Collecting::new_selected`] opens it with the links its build emitted.
    pub fn new(
        envelope: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
        origin: Origin,
    ) -> Result<Self, String> {
        let flat = CollectionLinks::FLAT;
        Self::new_selected(
            envelope,
            session,
            host,
            viewport,
            links.into(),
            flat,
            origin,
        )
    }

    /// Open with the collection entries emitted for this product's plan
    /// (`exact_core_link::emit_collection`).
    pub fn new_selected(
        envelope: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: Linked,
        collection: CollectionLinks,
        origin: Origin,
    ) -> Result<Self, String> {
        Self::opened_with(
            envelope,
            session,
            viewport,
            origin,
            |bytes, admission| collection.decode(bytes, admission),
            |_| collection,
            |plan, opened| Self::unstyled(plan, opened, session, host, viewport, links),
        )
    }

    #[inline(never)]
    fn unstyled(
        plan: Plan,
        opened: &CollectionPlan,
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: Linked,
    ) -> Result<Calling<OriginSource>, String> {
        // The inner plan's check reads no write argument: the collection plan's reads each.
        links.0.check(opened)?;
        Calling::new(&plan.encode(), session, host, viewport, links)
    }

    /// [`Collecting::new`] for a development host, which loads any admitted plan: the inner
    /// engine built by `inner` from the plan it runs and the collection plan that holds it,
    /// with the app's map, and the collection entries resolved from the plan as it loads. A
    /// product opens with the entries its build emitted instead. An inner engine built with
    /// another session number than `session` is refused by name.
    pub fn opened(
        envelope: &[u8],
        session: u64,
        viewport: Viewport,
        origin: Origin,
        inner: impl FnOnce(Plan, &CollectionPlan) -> Result<Calling<OriginSource>, String>,
    ) -> Result<Self, String> {
        Self::opened_with(
            envelope,
            session,
            viewport,
            origin,
            development_plan,
            CollectionLinks::for_admitted_plan,
            inner,
        )
    }

    fn opened_with(
        envelope: &[u8],
        session: u64,
        viewport: Viewport,
        origin: Origin,
        read_plan: impl FnOnce(
            &[u8],
            Admission,
        ) -> Result<CollectionPlan, exact_plan::collection::Error>,
        select: impl FnOnce(&CollectionPlan) -> CollectionLinks,
        inner: impl FnOnce(Plan, &CollectionPlan) -> Result<Calling<OriginSource>, String>,
    ) -> Result<Self, String> {
        let opened = read_plan(envelope, Admission::Open).map_err(|e| e.to_string())?;
        let links = select(&opened);
        links.check(&opened)?;
        Self::open_checked(
            &opened,
            links,
            links.capture(),
            session,
            viewport,
            origin,
            inner,
        )
    }

    /// Open with the admitted plan and selection already checked before durable startup.
    pub fn opened_selected(
        selection: SelectedCollection,
        session: u64,
        viewport: Viewport,
        origin: Origin,
        inner: impl FnOnce(Plan, &CollectionPlan) -> Result<Calling<OriginSource>, String>,
    ) -> Result<Self, String> {
        Self::open_checked(
            selection.plan(),
            selection.links,
            selection.links.capture(),
            session,
            viewport,
            origin,
            inner,
        )
    }
}

impl<A: Application> Collecting<A> {
    /// Open a checked collection with its application source selected by the caller.
    pub fn opened_with_application(
        selection: SelectedCollection,
        session: u64,
        viewport: Viewport,
        origin: Origin,
        inner: impl FnOnce(Plan, &CollectionPlan) -> Result<Calling<OriginSource<A>>, String>,
    ) -> Result<Self, String> {
        let capture = if selection.links.has_write_stamps() {
            CaptureEntry::STAMPED
        } else {
            CaptureEntry::PLAIN
        };
        Self::open_checked(
            selection.plan(),
            selection.links,
            capture,
            session,
            viewport,
            origin,
            inner,
        )
    }

    fn open_checked(
        opened: &CollectionPlan,
        links: CollectionLinks,
        capture: CaptureEntry<OriginSource<A>>,
        session: u64,
        viewport: Viewport,
        origin: Origin,
        inner: impl FnOnce(Plan, &CollectionPlan) -> Result<Calling<OriginSource<A>>, String>,
    ) -> Result<Self, String> {
        if A::origin_hooks().is_some() || A::kept_entry().is_some() {
            return Err(
                "The collection owns its launch state. Use an app source without a nested origin or a kept-image entry.".into(),
            );
        }
        let declaration = opened.declaration().clone();
        let mut plan = opened.plan().clone();
        let fields = row_fields(&plan, &declaration)?;
        let shape = shape_id(opened)?;
        let first = plan.type_(declaration.shape).fields.start;
        let key_index = (declaration.key.0 - first) as usize;
        let projected =
            opened
                .projected_order()
                .zip(links.projected)
                .map(|((field, descending), links)| {
                    ((field.0 - first) as usize, descending, links.runner)
                });
        let sets = set_places(&declaration.sites, |site| opened.set_fields(site));
        let window = feed_window(&mut plan, &declaration)?;
        let collection = collection_id(&origin.app_id, &declaration.name)
            .map_err(|e| format!("collection {:?}: {e:?}", declaration.name))?;
        let served = match declaration.authority {
            SERVED => {
                let parts = catalog::Parts::new(opened, &origin.app_id)?;
                Some(Box::new(served::Served::new(opened, &parts, shape, links)?))
            }
            _ => None,
        };
        let engine = inner(plan, opened)?;
        if engine.session() != session {
            let built = engine.session();
            return Err(format!(
                "the inner engine runs session {built}, not {session}"
            ));
        }
        Ok(Self {
            engine,
            session,
            door: Door {
                epoch: ReplyEpoch::default(),
                next: FIRST_TICKET,
                issued: BTreeMap::new(),
            },
            app_id: origin.app_id,
            collection,
            shape,
            fields,
            check_window: links.ranked.map(|ranked| ranked.check_window),
            served,
            pending: Some(Pending {
                declaration,
                window,
                key_index,
                window_links: links.window,
                projected,
                paging: links.paging.map(|paging| paging.runner),
                capture,
                sets,
                epoch: origin.epoch,
                draws: origin.draws,
            }),
            viewport,
        })
    }

    fn state(&self) -> Option<&OriginState> {
        self.engine.source()?.state.as_deref()
    }

    fn state_mut(&mut self) -> Option<&mut OriginState> {
        self.engine.selected_runner()?.data().state.as_deref_mut()
    }

    /// Every draw consumed so far, in order, with its turn and placement.
    pub fn draws(&self) -> Vec<RecordedDraw> {
        self.state().map(OriginState::draws).unwrap_or_default()
    }

    /// The replay refusal that stopped a turn, if one did.
    pub fn draw_refusal(&self) -> Option<DrawRefusal> {
        self.state().and_then(OriginState::draw_refusal)
    }

    /// A replay ends with no recorded draw left over.
    pub fn finish_replay(&self) -> Result<(), DrawRefusal> {
        self.state().map_or(Ok(()), OriginState::finish_replay)
    }

    /// The settled head.
    pub fn head(&self) -> Option<Head> {
        self.state().and_then(OriginState::head)
    }

    /// Development counts of the collection's work.
    pub fn counts(&self) -> OriginCounts {
        self.state().map(OriginState::counts).unwrap_or_default()
    }

    /// The admitted edits that have no outcome: posted and unanswered, or waiting to be
    /// posted behind one that is.
    pub fn unsaved(&self) -> usize {
        self.state().map_or(0, OriginState::waiting)
    }

    /// The admitted edits that were posted and answered without an outcome, which the
    /// port may have applied: part of [`Collecting::unsaved`].
    pub fn unconfirmed(&self) -> usize {
        self.state().map_or(0, OriginState::unconfirmed)
    }

    /// The edits the port refused whose rollback no turn that stood has published: the
    /// screen may still show them as made. Not part of [`Collecting::unsaved`].
    pub fn rollbacks_owed(&self) -> usize {
        self.state().map_or(0, OriginState::rollbacks_owed)
    }

    /// Replaces refused with their rows unstored whose failure no publication that stood
    /// has shown: the close counts each among the replies not known stored.
    pub fn unshown_refusals(&self) -> usize {
        self.state().map_or(0, OriginState::unshown_refusals)
    }

    /// The first window's row limit.
    pub fn window_limit(&self) -> Option<usize> {
        self.state().map(OriginState::limit)
    }

    /// The runner, for a check that reads its slots and journal.
    pub fn runner(&self) -> Option<&Runner<OriginSource<A>>> {
        self.engine.selected_runner_ref()
    }

    /// Lend the open origin runner the release host's sample of elapsed time.
    pub fn live_clock(&mut self, sample: Box<dyn FnMut() -> f64>) -> Verdict {
        let Some(runner) = self.engine.selected_runner() else {
            return Verdict::Ended;
        };
        runner.set_live_clock(Some(sample));
        Verdict::Accepted
    }

    /// Settle every timer due by `cutoff_ms` on the live clock independently of its current
    /// reading, preserving the first refusal, then publish what its turns left owed.
    pub fn clock_to(&mut self, cutoff_ms: f64) -> Verdict {
        let verdict = self.engine.clock_to(cutoff_ms);
        self.publish_due(verdict)
    }

    /// Whether `reply` to `capability`'s work fits what is outstanding, as the door checks
    /// it before spending the capability.
    pub fn fits(
        &self,
        capability: &CollectionCapability,
        reply: CollectionReply,
    ) -> Result<(), &'static str> {
        let read = self
            .door
            .issued
            .get(&capability.ticket)
            .map_or(0, |i| i.read);
        let answer = self.answer(reply, read)?;
        self.state()
            .map_or(Err("the session is not open"), |s| s.fits(&answer))
    }

    /// The collection's open, minted by this engine's door for a host that opens the
    /// collection before the app opens, so that a store refusing it refuses the start. Its
    /// answer is the host's and is never delivered here: the door opens again when the app
    /// opens. `None` once the app has opened.
    pub fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        let name = self.pending.as_ref()?.declaration.name.clone();
        let app_id = self.app_id.clone();
        let capability = self.mint(CollectionKind::Open, None, 0);
        let op = CollectionOp::Open { app_id, name };
        Some(CollectionWork { capability, op })
    }

    /// The shape and version this engine's rows carry.
    pub fn shape(&self) -> (u32, u32) {
        (self.shape, SHAPE_VERSION)
    }

    fn value(&self, row: &Row) -> Result<Value, &'static str> {
        let served_order = self.check_window.is_some();
        row_value((self.shape, &self.fields, served_order), row)
    }

    fn mint(
        &mut self,
        kind: CollectionKind,
        op: Option<OperationId>,
        read: u64,
    ) -> CollectionCapability {
        let ticket = self.door.next;
        // Wrapping would take 2^64 issued operations.
        self.door.next += 1;
        let (info, stamp) = self.door.epoch.issue_for_owner(self.session, ticket, OWNER);
        let spent = false;
        let issued = Issued {
            kind,
            op,
            read,
            spent,
        };
        self.door.issued.insert(ticket, issued);
        CollectionCapability {
            ticket,
            session: info.session,
            generation: info.generation,
            owner: info.owner,
            stamp,
            kind,
        }
    }

    /// Publish what is owed, once, after a public entry whose accepted turn left it due
    /// (`run`, `sync`, `resize`, `deliver` and `open` record turns; a collection answer's own
    /// turn carries its projection). The publication's record is `Cause::Deliver` of the
    /// latest delivery, with no recorded input: a session journal cannot replay it from the
    /// record, and re-derives it from the turn before it.
    fn publish_due(&mut self, verdict: Verdict) -> Verdict {
        Self::publish_owed(&mut self.engine);
        verdict
    }

    fn publish_owed(engine: &mut Interim<OriginSource<A>>) {
        let Some(runner) = engine.selected_runner() else {
            return;
        };
        let source = runner.data();
        if std::mem::take(&mut source.due) {
            let cause = source.owed_by;
            engine.selected_delivery(cause, Runner::origin_publish);
        }
    }

    /// Whether a reply under `capability` is admitted, checked as its delivery checks it.
    pub fn admit(&self, capability: &Capability) -> Result<(), Verdict> {
        match capability {
            Capability::Engine(capability) => self.engine.admits_reply(capability),
            Capability::Source(capability) => self.admit_served(capability),
        }
    }

    fn deliver_origin(&mut self, ticket: Ticket, answer: OriginAnswer) -> Verdict {
        self.engine.selected_delivery(ticket, |runner| {
            let source = runner.data();
            source.owed_by = ticket;
            source.due = false;
            runner.origin_answer(answer)
        })
    }

    fn port_op(&self, work: OriginWork) -> CollectionOp {
        let name = || {
            self.state()
                .map(|s| s.declaration().name.clone())
                .unwrap_or_default()
        };
        match work {
            OriginWork::Open => CollectionOp::Open {
                app_id: self.app_id.clone(),
                name: name(),
            },
            OriginWork::Read { limit, .. } => CollectionOp::Read {
                from: Cut::Low,
                limit,
            },
            OriginWork::Edit {
                op,
                expected,
                points,
            } => CollectionOp::Edit(Edit {
                collection: self.collection,
                op: port_op_id(op),
                expected_head: port_head(expected),
                writes: (points.iter())
                    .map(|point| port_write(self.shape, point))
                    .collect(),
            }),
        }
    }

    /// The runner's form of `reply` to read `read` (if it answers a read), or why it is
    /// malformed: a row of another shape or kind is refused here, never taken as the
    /// port's failure.
    fn answer(&self, reply: CollectionReply, read: u64) -> Result<OriginAnswer, &'static str> {
        Ok(match reply {
            CollectionReply::Opened(result) => OriginAnswer::Opened(
                result
                    .map(runner_head)
                    .map_err(|why| port_refusal("collection-open", why)),
            ),
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { op, head })) => {
                OriginAnswer::Committed {
                    op: runner_op(op),
                    head: runner_head(head),
                }
            }
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { op, why })) => {
                OriginAnswer::Refused {
                    op: runner_op(op),
                    why: port_refusal("collection-edit", why),
                }
            }
            CollectionReply::Edited(EditDelivery::Reconcile { op }) => {
                OriginAnswer::Reconcile { op: runner_op(op) }
            }
            CollectionReply::Read(Err(why)) => OriginAnswer::Window {
                read,
                rows: Err(port_refusal("collection-window", why)),
            },
            // A replace whose outcome is unknown, whose store another writer took, or whose
            // handle is gone and could not be taken again: the store's rows are no longer
            // known to this session.
            CollectionReply::Replaced(Err(ReplaceRefusal::Port(
                why @ (OriginRefusal::RecoveryRequired
                | OriginRefusal::Store(
                    records::origin::StoreWhy::OpenAsCurrentWriter
                    | records::origin::StoreWhy::ReopenStore,
                )),
            ))) => OriginAnswer::Served(Err(port_refusal(RECOVERY, why))),
            CollectionReply::Replaced(result) => {
                OriginAnswer::Served(result.map(runner_head).map_err(|why| {
                    let reason = format!("{why:?}");
                    let reason = reason.split(['(', ' ', '{']).next().unwrap_or_default();
                    refusal("collection-served", &why.to_string(), reason)
                }))
            }
            CollectionReply::Paged(result) => {
                let page = (self.served.as_ref()).and_then(|served| served.paging.as_ref());
                let page = page.ok_or("a page answers no paged collection")?;
                let shape = (self.shape, &self.fields[..], self.check_window.is_some());
                return (page.links.answer)(page, *result, shape);
            }
            CollectionReply::Read(Ok(ref window))
                if self.check_window.is_some_and(|check| {
                    let served = self.served.as_ref().expect("checked served links");
                    !check(&served.convert, self.collection, &window.rows)
                }) =>
            {
                return Err(
                    "read the served window with increasing positions and distinct row identities",
                );
            }
            // A number key stored past 2^53 - 1 (as a store written before such keys were
            // refused at convert holds one) would show, and order, as another key: the
            // window is refused by name.
            CollectionReply::Read(Ok(window)) if window.rows.iter().any(served::inexact) => {
                OriginAnswer::Window {
                    read,
                    rows: Err(refusal(
                        "collection-window",
                        "a stored key is a number past 2^53 - 1, which no row shows exactly; \
                         serve the collection again to replace its rows",
                        "InexactNumber",
                    )),
                }
            }
            CollectionReply::Read(Ok(window)) => OriginAnswer::Window {
                read,
                rows: Ok((
                    runner_head(window.head),
                    (window.rows.iter())
                        .map(|presented| self.value(&presented.row))
                        .collect::<Result<Vec<_>, _>>()?,
                )),
            },
        })
    }
}

/// A stored row as the window shows it, read by the collection's row shape, its field
/// kinds and whether it is in served order; a row of another shape or kind is refused.
pub(crate) fn row_value(
    (shape, fields, served_order): (u32, &[RowField], bool),
    row: &Row,
) -> Result<Value, &'static str> {
    let bad = || "a row of another shape";
    let expected_len = fields.len() + usize::from(served_order);
    if (row.shape, row.version) != (shape, SHAPE_VERSION)
        || row.fields.len() != expected_len
        || (served_order && !matches!(row.fields.last(), Some(records::Value::Unsigned(_))))
    {
        return Err(bad());
    }
    let fields = row.fields[..fields.len()]
        .iter()
        .zip(fields)
        .map(|(field, kind)| match (field, kind.kind) {
            (records::Value::Null, _) if kind.optional => Ok(Value::Option(None)),
            (field, scalar) => {
                let value = match (field, scalar) {
                    (records::Value::Number(n), TypeKind::Number) => Value::Number(*n),
                    // A served number key, stored exactly; the view reads the number it was.
                    (records::Value::Signed(n), TypeKind::Number) => Value::Number(*n as f64),
                    (records::Value::Signed(n), TypeKind::Int) => Value::Int(*n),
                    (records::Value::Number(n), TypeKind::Float) => Value::Float(*n),
                    (records::Value::Boolean(b), TypeKind::Bool) => Value::Bool(*b),
                    (records::Value::Text(s), TypeKind::String) => Value::str(s),
                    _ => return Err(bad()),
                };
                Ok(match kind.optional {
                    true => Value::some(value),
                    false => value,
                })
            }
        })
        .collect::<Result<_, _>>()?;
    Ok(Value::record(fields))
}

fn refusal(code: &'static str, message: &str, reason: &str) -> PortRefusal {
    PortRefusal {
        code,
        message: message.into(),
        reason: reason.into(),
    }
}

fn port_refusal(code: &'static str, why: OriginRefusal) -> PortRefusal {
    let reason = format!("{why:?}");
    let reason = reason.split(['(', ' ', '{']).next().unwrap_or_default();
    refusal(code, &why.to_string(), reason)
}

/// The number of the field at `place` in a row of a shape compiled from Contract: its
/// place plus one, counting every declared field, so the key of a key-first shape is 1 and
/// its title 2, as the sync catalogs number them. The descriptor a shape's collection is
/// built with numbers its fields through this function, and [`port_write`] turns a set's
/// places into numbers through it; nothing else turns one into the other.
pub const fn field_number(place: u32) -> u32 {
    place + 1
}

/// A captured point of shape `shape` as the port takes it: the runner names a set's fields
/// by place and checked them at capture; the port names them by number.
pub fn port_write(shape: u32, point: &Point) -> Write {
    let key = |key: &String| vec![records::Value::Text(key.clone())];
    let row = |fields: &[Field]| Row {
        shape,
        version: SHAPE_VERSION,
        fields: fields.iter().map(port_value).collect(),
    };
    match point {
        Point::Add(fields) => Write::Add(row(fields)),
        Point::Put(fields) => Write::Put(row(fields)),
        Point::Set { key: k, fields } => Write::Set {
            key: key(k),
            fields: (fields.iter())
                .map(|(place, value)| (field_number(*place), port_value(value)))
                .collect(),
        },
        Point::Remove(k) => Write::Remove(key(k)),
    }
}

fn port_value(field: &Field) -> records::Value {
    match field {
        Field::Text(s) => records::Value::Text(s.clone()),
        Field::Number(n) => records::Value::Number(*n),
        Field::Int(n) => records::Value::Signed(*n),
        Field::Float(n) => records::Value::Number(*n),
        Field::Bool(b) => records::Value::Boolean(*b),
    }
}

fn runner_op(op: OperationId) -> Op {
    Op {
        epoch: op.epoch,
        counter: op.counter,
    }
}

fn port_op_id(op: Op) -> OperationId {
    OperationId {
        epoch: op.epoch,
        counter: op.counter,
    }
}

fn runner_head(head: OriginHead) -> Head {
    Head {
        seq: head.seq,
        last_op: head.last_op.map(runner_op),
    }
}

fn port_head(head: Head) -> OriginHead {
    OriginHead {
        seq: head.seq,
        last_op: head.last_op.map(port_op_id),
    }
}

/// A row field's scalar kind, and whether it is an option of it (a served row's alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowField {
    pub(crate) kind: TypeKind,
    pub(crate) optional: bool,
}

/// The row type's field kinds, in declaration order, by the plan's one rule
/// ([`exact_plan::collection::row_field`]), which the envelope's check applied: a field of
/// another kind is refused by name before the engine is built.
fn row_fields(plan: &Plan, declaration: &Declaration) -> Result<Vec<RowField>, String> {
    let served = declaration.served.is_some();
    plan.type_(declaration.shape)
        .fields
        .iter()
        .map(|id| {
            let field = plan.field(id);
            match exact_plan::collection::row_field(plan, field.ty, served) {
                Some((kind, optional)) => Ok(RowField { kind, optional }),
                None => Err(format!(
                    "collection {:?}: field {:?} must be a string, number or bool in this slice",
                    declaration.name,
                    plan.str(field.name)
                )),
            }
        })
        .collect()
}

/// Give the plan one root slot that holds the presented window, initialised as the
/// declared repeat's subject was (an empty list), and make that subject load it. The
/// region's rows then enter, leave and change through the ordinary keyed repeat.
fn feed_window(plan: &mut Plan, declaration: &Declaration) -> Result<SlotsId, String> {
    let list = match plan
        .types
        .iter()
        .position(|t| t.kind == TypeKind::List && t.elem == Some(declaration.shape))
    {
        Some(at) => TypesId(at as u32),
        None => {
            let name = plan.types[declaration.shape.0 as usize].name;
            plan.types.push(TypesRow {
                kind: TypeKind::List,
                elem: Some(declaration.shape),
                fields: Default::default(),
                name,
            });
            TypesId(plan.types.len() as u32 - 1)
        }
    };
    let region = declaration.region.0 as usize;
    let init = plan.regions[region].subject;
    let name = exact_plan::StrId(plan.strings.len() as u32);
    plan.strings.push(declaration.name.clone());
    let slot = SlotsId(plan.slots.len() as u32);
    plan.slots.push(SlotsRow {
        name,
        ty: list,
        init,
        owner: None,
        late: false,
        persist: false,
    });
    let code = plan.code.to_mut();
    let offset = code.len() as u32;
    code.push(Opcode::LoadSlot as u8);
    code.extend(slot.0.to_le_bytes());
    code.push(Opcode::Return as u8);
    plan.regions[region].subject = Code { offset, len: 6 };
    Ok(slot)
}

impl<A: Application> Engine for Collecting<A> {
    type Capability = Capability;
    fn info(capability: &Capability) -> CapabilityInfo {
        match capability {
            Capability::Engine(capability) => {
                <Calling<OriginSource<A>> as Engine>::info(capability)
            }
            Capability::Source(capability) => capability.info(),
        }
    }
    /// A scroll the engine takes demands the window: the read a give-up left owed is
    /// taken with it (one collection an engine, so a scroll of its app is one of it).
    fn post(&mut self, event: Event) -> Verdict {
        let scroll = matches!(event, Event::Scroll { .. });
        let verdict = self.engine.post(event);
        if scroll && matches!(verdict, Verdict::Accepted | Verdict::Queued) {
            let runner = self.engine.selected_runner();
            if let Some(state) = runner.and_then(|r| r.data().state.as_deref_mut()) {
                state.take_owed_read();
            }
        }
        verdict
    }
    fn run(&mut self) -> Verdict {
        let verdict = self.engine.run();
        let settled = self.engine.selected_aborts();
        self.publish_due(match verdict {
            Verdict::Idle => settled.unwrap_or(verdict),
            _ => verdict,
        })
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        let answered = self.engine.sync_after_inputs(question, |engine| {
            engine.selected_aborts();
            Self::publish_owed(engine);
        });
        Self::publish_owed(&mut self.engine);
        answered
    }
    /// A refused reply settles no abort and publishes nothing; the inner engine still
    /// records an ordinary reply's refusal.
    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        if let Err(refused) = self.admit(capability) {
            return match capability {
                Capability::Engine(capability) => self.engine.deliver(capability, reply),
                Capability::Source(_) => refused,
            };
        }
        self.engine.selected_aborts();
        let verdict = match capability {
            Capability::Engine(capability) => self.engine.deliver(capability, reply),
            Capability::Source(capability) => self.deliver_served(capability, reply),
        };
        self.engine.selected_aborts();
        self.publish_due(verdict)
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        if let Some(settled) = self.engine.selected_aborts() {
            self.publish_due(settled);
        }
        let work = self.engine.take_work().into_iter();
        work.map(|work| {
            let Work {
                capability,
                target,
                method,
                url,
                headers,
                body,
                forced,
            } = work;
            let capability = Capability::Engine(capability);
            Work {
                capability,
                target,
                method,
                url,
                headers,
                body,
                forced,
            }
        })
        .chain(self.take_source_work().map(|work| {
            let Work {
                capability,
                target,
                method,
                url,
                headers,
                body,
                forced,
            } = work;
            let capability = Capability::Source(capability);
            Work {
                capability,
                target,
                method,
                url,
                headers,
                body,
                forced,
            }
        }))
        .collect()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        let mut cancelled = self.engine.take_cancelled();
        cancelled.extend(self.take_served_cancelled());
        cancelled
    }
    /// An accepted resize sets the window limit; when the rows the list presents change
    /// with it, the window is published at the new limit after the resize's turn. Aborts the
    /// app queued settle before that publication; a refused resize settles none.
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        let verdict = self.engine.resize(viewport);
        if verdict == Verdict::Accepted {
            self.viewport = viewport;
            if let Some(source) = self.engine.selected_runner().map(|r| r.data()) {
                if let Some(state) = source.state.as_deref_mut() {
                    let due = state.set_viewport(viewport.height as f64);
                    source.due |= due;
                }
            }
            self.engine.selected_aborts();
        }
        self.publish_due(verdict)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.open_selected(url)
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
    fn next_turn_index(&self) -> u64 {
        self.engine.next_turn_index()
    }
    fn forget_turns(&mut self, before: u64) {
        self.engine.forget_turns(before)
    }
}

impl<A: Application> Collecting<A> {
    fn open_selected(&mut self, url: &str) -> Result<String, Refusal> {
        let opened = self.engine.open(url);
        self.publish_due(Verdict::Accepted);
        let opened = opened?;
        if let Some(pending) = self.pending.take() {
            let height = self.viewport.height as f64;
            let runner = self
                .engine
                .selected_runner()
                .expect("an opened engine has a runner");
            let data = runner.data();
            let state = OriginState::new(
                pending.declaration,
                pending.window,
                pending.key_index,
                pending.sets,
                height,
                pending.epoch,
                pending.draws,
            );
            data.capture = pending.capture;
            data.state = Some(Box::new(
                state
                    .with_window_links(pending.window_links)
                    .with_projected_order(pending.projected)
                    .with_paging(pending.paging),
            ));
            // The source is asked as the app opens, beside the window read of stored rows.
            self.ask_served();
        }
        Ok(opened)
    }
}

impl<A: Application + CapturesShown> ShownInputs for Collecting<A> {
    fn shown_identity(&mut self) -> ShownIdentity {
        self.engine.shown_identity()
    }

    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        self.engine
            .post_shown(identity, revision, generation, input)
    }
}

impl<A: Application> Calls for Collecting<A> {
    fn take_calls(&mut self) -> Vec<Call<Capability>> {
        if !A::CALLS {
            return Vec::new();
        }
        self.engine
            .take_calls()
            .into_iter()
            .map(
                |Call {
                     capability,
                     target,
                     source,
                     args,
                 }| Call {
                    capability: Capability::Engine(capability),
                    target,
                    source,
                    args,
                },
            )
            .collect()
    }
}

impl<A: Application> Collections for Collecting<A> {
    type CollectionCapability = CollectionCapability;

    fn collection_info(capability: &CollectionCapability) -> CapabilityInfo {
        CapabilityInfo {
            ticket: capability.ticket,
            session: capability.session,
            generation: capability.generation,
            owner: capability.owner,
            kind: Kind::OneShot,
        }
    }

    fn take_collection_work(&mut self) -> Vec<CollectionWork<CollectionCapability>> {
        let work = self
            .state_mut()
            .map(OriginState::take_work)
            .unwrap_or_default();
        let mut out = Vec::with_capacity(work.len());
        for item in work {
            let read = match item {
                OriginWork::Read { read, .. } => read,
                _ => 0,
            };
            let op = self.port_op(item);
            let id = match &op {
                CollectionOp::Edit(edit) => Some(edit.op),
                _ => None,
            };
            let capability = self.mint(op.kind(), id, read);
            out.push(CollectionWork { capability, op });
        }
        out.extend(self.take_replaces());
        // A page loop asks its next page when its commit is answered
        // ([`Collecting::page_answered`]); only the seed that asks before the commit stages
        // one by the time the work is taken.
        #[cfg(test)]
        self.ask_next_page();
        out
    }

    fn deliver_collection(
        &mut self,
        capability: &CollectionCapability,
        reply: CollectionReply,
    ) -> Verdict {
        if capability.session != self.session {
            return Verdict::WrongSession;
        }
        let construction = Construction {
            session: capability.session,
            generation: capability.generation,
            stamp: capability.stamp,
        };
        if let Err(verdict) =
            self.door
                .epoch
                .check_construction(self.session, &construction, |_| true)
        {
            return verdict;
        }
        let Some(&Issued {
            kind,
            op,
            read,
            spent,
        }) = self.door.issued.get(&capability.ticket)
        else {
            return Verdict::UnknownCapability;
        };
        if capability.owner != OWNER {
            return Verdict::OwnerGone;
        }
        if spent {
            return Verdict::Consumed;
        }
        let answered_op = match &reply {
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { op, .. }))
            | CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { op, .. }))
            | CollectionReply::Edited(EditDelivery::Reconcile { op }) => Some(*op),
            _ => None,
        };
        if kind != capability.kind || reply.kind() != kind || answered_op != op {
            return Verdict::ReplyRefused;
        }
        // A newer demand superseded this read: its ticket is retired, and its answer
        // changes nothing and fails nothing.
        if kind == CollectionKind::Read && self.state().is_some_and(|s| s.superseded(read)) {
            self.door
                .issued
                .get_mut(&capability.ticket)
                .expect("checked")
                .spent = true;
            return Verdict::Cancelled;
        }
        // A malformed answer, or one that does not fit the outstanding work, spends nothing.
        let Ok(answer) = self.answer(reply, read) else {
            return Verdict::ReplyRefused;
        };
        if self
            .state()
            .is_some_and(|state| state.fits(&answer).is_err())
        {
            return Verdict::ReplyRefused;
        }
        self.engine.selected_aborts();
        self.door
            .issued
            .get_mut(&capability.ticket)
            .expect("checked")
            .spent = true;
        if matches!(kind, CollectionKind::Replace | CollectionKind::Page) {
            self.replace_answered();
        }
        let verdict = self.deliver_origin(capability.ticket, answer);
        if kind == CollectionKind::Page {
            self.page_answered();
        }
        verdict
    }
}

// A module of its own: an impl here would renumber the derived ones above.
mod styled;

// A module of its own, for the same reason.
mod composed {
    use super::{Application, OriginSource};

    impl<A: Application> OriginSource<A> {
        /// The application source this origin composes with its collection's hooks.
        pub fn application(&self) -> &A {
            &self.application
        }
    }
}
