//! Format-6 Contract sessions at the engine boundary.
#![forbid(unsafe_code)]

mod border;
mod carried;
mod data;
pub use data::{Capability, DataPath};
mod input;
mod journal;
#[cfg(exact_native)]
mod native;
mod publication;
#[cfg(not(exact_native))]
mod publisher;
mod refusal;
pub use refusal::ActionRefusal;
mod routing;
pub use routing::checked as session_routes;
#[cfg(exact_native)]
mod submit;

use exact_core::layout_seam::{Constraints, LayoutRefusalKey, SessionInputs};
use exact_core::style_ir::BodyFont;
use exact_core::{CoreFault, CoreVerdict, RefusalCause};
use exact_core_plan::{boot_linked, Links, Session};
use exact_engine_api::*;
use exact_location::Reason;
use exact_plan::Plan;
#[cfg(exact_native)]
use exact_scene::Producer;
use exact_scene::{Kind, Target};
use std::collections::VecDeque;

const QUEUE_BOUND: usize = 16;

/// The revision builder. A native product holds platform composition text in the tables it
/// publishes, so it compares whole projections; every other builds each revision from the
/// rows its turn changed.
#[cfg(exact_native)]
type Scene = Producer;
#[cfg(not(exact_native))]
type Scene = publisher::Publisher;

/// Whether a product's plan, by its links, can create, remove or move nodes after boot or
/// change its route: the engine's `EDITS` selection.
pub const fn edits(links: &Links) -> bool {
    links.regions.is_some() || links.routes.is_some()
}

/// Whether a product's plan, by its links, declares a router: the engine's `ROUTES`
/// selection. A plan with a region and no router can move nodes but never changes its route.
pub const fn routes(links: &Links) -> bool {
    links.routes.is_some()
}

/// The core's scene, layout and demand work counters.
pub type Counters = (
    exact_core::scene_delta::CoreCounters,
    exact_core::layout_seam::LayoutCounters,
    exact_core::demand::DemandCounters,
);

struct QueuedInput {
    arrival_ms: Option<f64>,
    event: Event,
    secure: bool,
    #[cfg(exact_native)]
    captured: bool,
}

/// `DATA` is the product's source selection, fixed at compile time: a product without
/// sources instantiates no source, fetch or reply code through any entry. `EDITS` is
/// whether the plan can create, remove or move a node after boot or change its route (it
/// has a region or a router, [`edits`]): a product without links no structural revision
/// builder and no index of keyed rows, and publishes rows updated in place alone from the
/// delta. `ROUTES` is whether the plan declares a router ([`routes`]): a product without
/// links no route code, whatever regions it has.
pub struct CoreEngine<
    'p,
    const DATA: bool = true,
    const EDITS: bool = true,
    const ROUTES: bool = true,
    const SELECT: u16 = { u16::MAX },
> {
    plan: &'p Plan,
    viewport: Constraints,
    viewport_points: Option<[f32; 2]>,
    /// The host's body font, which the session's roots are styled at.
    body: BodyFont,
    links: Links,
    measure: exact_core::layout_seam::MeasurePoints,
    /// The kernel text-style table column the host selected.
    column: usize,
    session: Option<Session<'p, DATA, SELECT>>,
    url: String,
    queue: VecDeque<QueuedInput>,
    #[cfg(exact_native)]
    receiver: submit::Receiver,
    /// The turns kept, oldest first; `forgotten` turns before them are dropped.
    turns: Vec<Turn>,
    forgotten: u64,
    /// Diagnostics by recorded turn index, in commit order.
    refused: Vec<(u64, refusal::Reason)>,
    /// The solver's or the style's refusal of the last resize, if it refused one.
    resize_refused: Option<LayoutRefusalKey>,
    clock: Option<Box<dyn FnMut() -> f64>>,
    scene: Scene,
    reply_epoch: Option<reply_authority::ReplyEpoch>,
    generation: u32,
    sites: publication::Sites<'p, SELECT>,
    numbers: exact_core::scene_names::NodeNumbers,
    last: Option<publication::Projection>,
    entries: routing::Entries,
    publication: exact_core::HostPublication,
    /// The entries of the scene the producer holds as acknowledged and of the one in
    /// flight, for the development counters.
    #[cfg(exact_native)]
    held: (u64, u64),
    #[cfg(test)]
    seed: Seed,
    /// Where set, each revision built from a delta's rows is compared with the revision the
    /// whole projection's comparison builds for the same turn, and each difference kept.
    #[cfg(test)]
    check: Option<(usize, Vec<String>)>,
}

/// Excess work a work check must refuse, done inside the path it checks.
#[cfg(test)]
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Seed {
    #[default]
    None,
    /// A blocked take walks the reader anyway.
    BlockedWalk,
    /// A property-only change is published by a full projection.
    FullProjection,
    /// Scroll resolution reads the target's subtree.
    ChildWalk,
    #[cfg(all(exact_native, debug_assertions))]
    RevisitComposition,
    /// A revision built from a delta's rows carries its removals, and a structural one its
    /// records, out of the comparison's order.
    #[cfg(not(exact_native))]
    Unordered,
    /// A revision built from a delta's rows leaves out its last side row.
    #[cfg(not(exact_native))]
    DropRow,
    /// A reply refused at commit drops the publisher's last projection.
    RefusalDropsProjection,
    /// A reply refused at commit forgets the root's place in the published-row index.
    #[cfg(not(exact_native))]
    RefusalForgetsRoot,
    /// A reply to a spent capability drops the publisher's last projection.
    #[cfg(not(exact_native))]
    SpentDropsProjection,
    /// A navigation keeps the URL and entries projected before it.
    StaleRoute,
    /// Back answers Accepted and leaves the router as it was.
    InertBack,
}

/// What a host supplies at construction: its viewport, the styled text measurement the
/// platform engine also receives, and the kernel text-style column its platform shows.
pub struct HostInputs {
    pub viewport: Viewport,
    pub platform: Box<dyn exact_scene::text::StyledPlatform>,
    pub column: exact_kernel::style::metrics::Column,
}

/// The kernel's request for one run of resolved text: the size, effective weight and line
/// height the core resolved, on the default style.
fn measure_points(
    platform: Box<dyn exact_scene::text::StyledPlatform>,
) -> exact_core::layout_seam::MeasurePoints {
    use exact_kernel::{text::Paragraph, AxisOffer, TextMeasureRequest, TextRun, TextStyle};
    let base = TextStyle::from_style(&Default::default());
    let plain = Paragraph::from_style(&Default::default());
    std::rc::Rc::new(move |r: &exact_core::layout_seam::TextRequest<'_>| {
        let style = TextStyle {
            font_size: r.size,
            font_weight: r.weight,
            font_style: exact_kernel::FontStyle::from_wire(r.face.slant).unwrap_or_default(),
            font_family: r.face.family,
            font_variant_numeric: r.face.numeric,
            line_height: r.leading,
            ..base
        };
        let direction = match r.direction {
            exact_core_plan::Direction::Ltr => exact_kernel::Direction::Ltr,
            exact_core_plan::Direction::Rtl => exact_kernel::Direction::Rtl,
        };
        let alignment = r
            .alignment
            .checked_sub(1)
            .and_then(exact_kernel::TextAlign::from_wire)
            .unwrap_or(exact_kernel::TextAlign::Start);
        let runs = [TextRun::new(r.text, style)];
        let m = platform.measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: Paragraph {
                strut: style,
                direction,
                text_align: alignment.physical(direction),
                white_space: if r.field {
                    exact_kernel::WhiteSpace::PreWrap
                } else {
                    plain.white_space
                },
                ..plain
            },
            width: if r.min_content {
                AxisOffer::MinContent
            } else if r.width.is_finite() {
                AxisOffer::Definite(r.width)
            } else {
                AxisOffer::MaxContent
            },
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        [m.width, m.height, m.baseline]
    })
}

/// The room a turn list keeps after a host forgets turns: what it holds, and at least as
/// many as a list that has held one turn has room for, so a list a backlog grew gives the
/// backlog's room back and one a host empties turn by turn reallocates nothing.
fn release_room<T>(list: &mut Vec<T>) {
    const KEPT: usize = 4;
    if list.capacity() > KEPT.max(list.len()) * 4 {
        list.shrink_to(KEPT);
    }
}

/// A layout refused by a solver or by the style, as a host reads it: the refusal's public
/// name and what the author does about it.
fn layout_refusal(key: LayoutRefusalKey) -> Refusal {
    Refusal {
        reason: Reason::Table,
        detail: key.key().into(),
        fix: key.fix(),
    }
}

impl<'p> CoreEngine<'p> {
    /// A delivered plan gets its evaluator and launch roots from the dynamic reader.
    pub fn new(plan: &'p Plan, id: u64, host: HostInputs) -> Result<Self, String> {
        Self::selected(plan, id, host, exact_core_link::DYNAMIC)
    }

    /// A built plan uses the evaluator and launch roots generated for it.
    pub fn selected(
        plan: &'p Plan,
        id: u64,
        host: HostInputs,
        links: Links,
    ) -> Result<Self, String> {
        Self::product(plan, id, host, links)
    }
}

impl<'p, const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<'p, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// A product built with its generated links; `DATA` is whether they select sources.
    pub fn product(
        plan: &'p Plan,
        id: u64,
        host: HostInputs,
        links: Links,
    ) -> Result<Self, String> {
        let links = Links {
            style_column: Some(host.column),
            ..links
        };
        let column = exact_kernel::style::relative::column_index(host.column);
        // A product without a router (`ROUTES` false) links no location check either.
        let routes = if ROUTES {
            links.routes.map(routing::checked)
        } else {
            None
        };
        let links = Links { routes, ..links };
        let admission = links.admit_linked::<DATA, SELECT>(plan)?;
        exact_core_plan::require_supported::<SELECT>(&admission)?;
        // The location table refuses a routes table it cannot open, as the current engine's
        // constructor does; a product without a router links neither.
        if links.routes.is_some() && plan.router.is_some() {
            exact_engine_host::canonical_url(plan, None).map_err(|e| e.to_string())?;
        }
        // Each construction has its own document generation, so no receipt, observation or
        // wrapped input another construction issued is admitted here.
        let mut epoch = reply_authority::ReplyEpoch::default();
        let generation = epoch.construction(id).stamp.scene_generation()?;
        Ok(Self {
            plan,
            #[cfg(exact_native)]
            receiver: submit::Receiver::new(epoch.clone()),
            reply_epoch: (DATA && exact_core_plan::uses_data(plan, &admission.used))
                .then_some(epoch),
            viewport_points: (DATA && admission.used.contains_key("resource.exactViewport"))
                .then_some([host.viewport.width, host.viewport.height]),
            viewport: constraints(host.viewport)
                .ok_or("use a representable viewport and body font")?,
            body: body_font(host.viewport).ok_or("use a body font on the 1/64-point grid")?,
            links,
            measure: measure_points(host.platform),
            column,
            session: None,
            url: String::new(),
            queue: VecDeque::new(),
            turns: Vec::new(),
            forgotten: 0,
            refused: Vec::new(),
            resize_refused: None,
            clock: None,
            scene: Scene::new(id, generation)?,
            generation,
            sites: publication::Sites::new(
                plan,
                &admission.used,
                links.clips,
                links.regions,
                links.columns,
            )?,
            numbers: Default::default(),
            last: None,
            entries: Default::default(),
            publication: Default::default(),
            #[cfg(exact_native)]
            held: (0, 0),
            #[cfg(test)]
            seed: Seed::None,
            #[cfg(test)]
            check: None,
        })
    }

    /// The work counted at the loops that can grow with a table: zero in a release build
    /// and before boot.
    pub fn table_work(&self) -> Option<exact_core::table_work::TableCounters> {
        Some(self.session.as_ref()?.core().table_work().read())
    }

    /// The session's development work counters: zero in a release build and before boot.
    pub fn work(&self) -> Option<Counters> {
        let core = self.session.as_ref()?.core();
        Some((
            core.counters(),
            core.layout_counters(),
            core.demand_counters(),
        ))
    }

    fn enqueue(&mut self, event: Event, secure: bool, _captured: bool) -> Verdict {
        if self.queue.len() == QUEUE_BOUND {
            return Verdict::QueueFull;
        }
        #[cfg(exact_native)]
        let secure = secure || self.secure(&event);
        let arrival_ms = if DATA
            && self.links.data.is_some_and(|links| links.has_schedule())
            && !matches!(event, Event::Clock { .. })
        {
            self.clock.as_mut().map(|sample| sample())
        } else {
            None
        };
        self.queue.push_back(QueuedInput {
            arrival_ms,
            event,
            secure,
            #[cfg(exact_native)]
            captured: _captured,
        });
        Verdict::Queued
    }

    /// The refusal of the last resize, by the solver's or the style's name and with its fix,
    /// if it was refused so: as `open` refuses the same layout at boot.
    pub fn resize_refusal(&self) -> Option<Refusal> {
        self.resize_refused.map(layout_refusal)
    }

    fn reason(&self, turn: u64) -> Option<&refusal::Reason> {
        let index = self
            .refused
            .binary_search_by_key(&turn, |(at, _)| *at)
            .ok()?;
        Some(&self.refused[index].1)
    }

    /// The diagnostic key for a recorded action or layout refusal.
    pub fn refusal(&self, turn: u64) -> Option<&'static str> {
        self.reason(turn).map(refusal::Reason::key::<SELECT>)
    }

    /// The mounted handler and its original refusal, for a host to display.
    pub fn action_refusal(&self, turn: u64) -> Option<&ActionRefusal> {
        match self.reason(turn)? {
            refusal::Reason::Action(action) => Some(action),
            refusal::Reason::Named(_) => None,
        }
    }

    /// The index the next recorded turn takes.
    fn recorded(&self) -> u64 {
        self.forgotten + self.turns.len() as u64
    }

    fn record(&mut self, cause: Cause, verdict: Verdict, writes: Vec<Write>) {
        let effects = self.work_events();
        let index = self.recorded();
        journal::record(
            &mut self.turns,
            index,
            &self.url,
            cause,
            verdict,
            writes,
            effects,
        );
    }
}

fn constraints(v: Viewport) -> Option<Constraints> {
    body_font(v)?;
    Constraints::from_points(v.width, v.height)
}

fn body_font(v: Viewport) -> Option<BodyFont> {
    BodyFont::from_points(v.font)
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16> Engine
    for CoreEngine<'_, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    type Capability = Capability;

    fn info(capability: &Capability) -> CapabilityInfo {
        capability.info()
    }

    fn post(&mut self, event: Event) -> Verdict {
        #[cfg(exact_native)]
        if self.receiver.captured && matches!(&event, Event::Shown { .. } | Event::Native { .. }) {
            return Verdict::WrongSession;
        }
        #[cfg(exact_native)]
        if self.sites.submit {
            if matches!(&event, Event::Submit { .. }) {
                return Verdict::WrongSession;
            }
            if matches!(&event, Event::Shown{input,..} if matches!(input.as_ref(), Event::Submit{..}))
            {
                return self.enqueue(event, false, false);
            }
        }
        if let Some(refused) = input::refused_at_posting(&event) {
            return refused;
        }
        self.enqueue(event, false, false)
    }

    fn run(&mut self) -> Verdict {
        let Some(queued) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
        #[cfg(exact_native)]
        let mut event = match self.admit_shown_input(queued.event, queued.captured) {
            Ok(event) => event,
            Err(verdict) => return verdict,
        };
        #[cfg(not(exact_native))]
        let mut event = queued.event;
        if self.session.is_none() && matches!(event, Event::Clock { .. }) {
            return Verdict::Ended;
        }
        if DATA {
            if let Some(arrival) = queued.arrival_ms {
                self.live_due(arrival);
            }
            if let Event::Clock { by_ms } = event {
                if let Some(verdict) = self.clock_due(by_ms) {
                    return verdict;
                }
            }
        }
        let input = if let Event::Shown {
            revision,
            generation,
            input,
        } = &mut event
        {
            let node = match **input {
                Event::Press { node } | Event::Text { node, .. } => node,
                _ => return Verdict::Dropped,
            };
            let target = exact_scene::Target::new(*revision, node, *generation);
            if self
                .displayed(target, exact_scene::Snapshot::accepts_target)
                .is_none()
            {
                return Verdict::Dropped;
            }
            input.as_mut()
        } else {
            &mut event
        };
        let secure = queued.secure || self.secure(input);
        let mut writes = Vec::new();
        let verdict = self.dispatch(input, &mut writes);
        if secure {
            input::mask(&mut event, &mut writes);
        }
        self.record(Cause::Event(event), verdict, writes);
        verdict
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.drain();
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        match question {
            Question::Find { test_id } => session
                .target(&test_id)
                .map(|id| self.numbers.number(id))
                .transpose()
                .map(Answered::Node)
                .map_err(|_| Verdict::AppRefused),
            Question::Text { node } => self.texts(node).map(Answered::Texts),
            Question::Sources => Ok(Answered::Texts(Vec::new())),
            Question::Site { .. } | Question::SetToken { .. } => Err(Verdict::AppRefused),
        }
    }

    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        self.deliver_reply(capability, reply)
    }

    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.released_http()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.cancelled_work()
    }

    /// Queued input runs first; a refused sample then leaves the viewport and publication.
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.drain();
        self.resize_refused = None;
        let Some(next) = constraints(viewport) else {
            return Verdict::AppRefused;
        };
        let body = body_font(viewport).expect("an admitted body font");
        let points = [viewport.width, viewport.height];

        if next == self.viewport
            && body == self.body
            && self.viewport_points.is_none_or(|old| points == old)
        {
            return Verdict::Accepted;
        }
        if let Some(session) = &mut self.session {
            let resized = session.resize_sample(&self.sites.roots, next, body, points);
            if let Err(error) = resized {
                let exact_core_plan::ActionError::Core(e) = error else {
                    return Verdict::AppRefused;
                };
                if let CoreVerdict::Refused(RefusalCause::Fault(CoreFault::LayoutRefused(key))) = e
                {
                    self.resize_refused = Some(key);
                }
                return Verdict::CommitRefused;
            }
            // The host sample issues work outside an input turn. Its carrier queues are
            // drained normally; the next action records only its own effects.
            if DATA && self.viewport_points.is_some() {
                self.work_events();
            }
            self.publication.changed(false);
        }
        self.viewport_points = self.viewport_points.map(|_| points);
        self.viewport = next;
        self.body = body;
        Verdict::Accepted
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.settle(shown, true)
    }

    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.settle(shown, false)
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let Some(session) = &mut self.session else {
            return Ok(None);
        };
        if !self.publication.ready(session.core()) {
            #[cfg(test)]
            if self.seed == Seed::BlockedWalk {
                let mut numbers = self.numbers.clone();
                let _ = self.sites.project::<EDITS>(
                    &session.style_reader(),
                    &self.entries,
                    &mut numbers,
                );
            }
            return Ok(None);
        }
        #[cfg(exact_native)]
        return self.walk(true);
        #[cfg(not(exact_native))]
        {
            let next = self.delta(true)?;
            let revision = next.as_ref().map(|r| r.header.revision);
            let session = self.session.as_mut().expect("a booted session");
            session
                .taken(&mut self.publication, revision)
                .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
            Ok(next)
        }
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        // Boot refuses a router the product does not link (`ROUTES` false), so such a
        // product opens no route and links no route code.
        let routed = ROUTES && self.plan.router.is_some();
        let canonical = match (routed, url) {
            (true, _) => exact_engine_host::canonical_url(self.plan, Some(url))?,
            (false, "/") => url.into(),
            _ => {
                return Err(Refusal {
                    reason: Reason::UnknownRoute,
                    detail: url.into(),
                    fix: "open / for a plan without routes",
                })
            }
        };
        if self.session.is_some() {
            if routed {
                let mut writes = Vec::new();
                let verdict = self.go(&canonical, &mut writes);
                self.record(Cause::Open(canonical), verdict, writes);
                if verdict != Verdict::Accepted {
                    return Err(Refusal {
                        reason: Reason::Table,
                        detail: format!("{verdict:?}"),
                        fix: verdict.fix(),
                    });
                }
            }
            return Ok(self.url.clone());
        }
        let mut inputs = SessionInputs::with_column(self.scene.session(), self.column)
            .expect("kernel font column");
        inputs.measure = Some(self.measure.clone());
        inputs.body = self.body;
        inputs.viewport_points = self.viewport_points;
        let opened = boot_linked::<DATA, SELECT>(
            self.plan,
            inputs,
            self.viewport,
            &canonical,
            0.,
            self.links,
        );
        let session = opened.map_err(|detail| {
            let cause = Cause::Open(canonical.clone());
            self.record(cause, Verdict::CommitRefused, Vec::new());
            match LayoutRefusalKey::named(&detail) {
                Some(key) => layout_refusal(key),
                None => Refusal {
                    reason: Reason::Table,
                    detail,
                    fix: "repair the plan or launch URL, or regenerate its evaluator links",
                },
            }
        })?;
        // A launch the table spells is installed; one it refuses is refused before the
        // session is, so a host is never told a URL the table did not give.
        let Some((canonical, entries)) =
            routing::projection::<DATA, ROUTES, SELECT>(self.plan, &session)
        else {
            self.record(
                Cause::Open(canonical.clone()),
                Verdict::CommitRefused,
                Vec::new(),
            );
            return Err(Refusal {
                reason: Reason::Table,
                detail: format!("{canonical} launches at a location the table refuses"),
                fix: "open a URL the routes table spells",
            });
        };
        let writes = journal::initial_writes(self.plan, &session);
        self.entries = entries;
        self.session = Some(session);
        self.url = canonical.clone();
        self.publication.changed(false);
        self.record(Cause::Open(canonical.clone()), Verdict::Accepted, writes);
        Ok(canonical)
    }

    fn url(&self) -> String {
        self.url.clone()
    }

    fn turns(&self, from: u64) -> Vec<Turn> {
        let from = from.saturating_sub(self.forgotten);
        self.turns
            .get(usize::try_from(from).unwrap_or(usize::MAX)..)
            .unwrap_or_default()
            .to_vec()
    }

    fn next_turn_index(&self) -> u64 {
        self.recorded()
    }

    fn forget_turns(&mut self, before: u64) {
        let kept = self.turns.len().saturating_sub(1) as u64;
        let drop = before.saturating_sub(self.forgotten).min(kept);
        self.turns.drain(..drop as usize);
        self.forgotten += drop;
        let forgotten = self.forgotten;
        self.refused.retain(|(at, _)| *at >= forgotten);
        release_room(&mut self.turns);
        release_room(&mut self.refused);
        if let Some(session) = &mut self.session {
            session.forget_outcomes();
        }
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16> Deadlines
    for CoreEngine<'_, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn live_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        if self.session.is_none() {
            return Verdict::Ended;
        }
        self.clock = Some(clock);
        Verdict::Accepted
    }

    fn deadline(&self) -> Option<Deadline> {
        self.issued_deadline()
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        None
    }

    /// Mutation deadlines resume through a posted clock interval.
    fn post_deadline(&mut self, _: ArmedDeadline, _: f64) -> Verdict {
        Verdict::AppRefused
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<'_, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Whether the pending delta alone can build the revision. Outside a native catalogue
    /// a route change publishes the router's entries beside the delta's rows.
    fn delta_allowed(&self, allowed: bool) -> bool {
        #[cfg(test)]
        let allowed = allowed && self.seed != Seed::FullProjection;
        let routed = cfg!(exact_native) && self.publication.routed();
        allowed && !routed && !self.publication.recovering()
    }

    /// A revision from the whole projection, compared against the producer's tables.
    #[cfg(exact_native)]
    fn walk(&mut self, allowed: bool) -> Result<Option<Revision>, String> {
        let allowed = self.delta_allowed(allowed);
        let session = self.session.as_ref().expect("a booted session");
        // Number a staged copy: a refused publication leaves the host numbers.
        let mut numbers = self.numbers.clone();
        let core = &session.style_reader();
        let delta = allowed && self.sites.delta_only(&self.entries);
        let updates = delta.then(|| core.pending_updates()).flatten();
        let projection = match (updates, &self.last) {
            (Some(updates), Some(last)) => {
                let frame = |row: &_| core.host_frame(row);
                self.sites
                    .update(core, &mut numbers, last, updates, frame)?
            }
            _ => self
                .sites
                .project::<EDITS>(core, &self.entries, &mut numbers)?,
        };
        let tables = projection.tables.clone();
        let (entries, bytes) = publication::extent(&tables);
        core.table_work().count(|c| {
            c.bytes_copied += 2 * bytes;
            c.entries_compared += entries + self.held.0;
        });
        self.held.1 = entries;
        #[cfg(exact_native)]
        let (tables, retired) = {
            let mut tables = tables;
            #[cfg(all(test, debug_assertions))]
            if self.seed == Seed::RevisitComposition {
                self.receiver.hold_text(&mut tables, &numbers, session);
            }
            let retired = self.receiver.hold_text(&mut tables, &numbers, session);
            (tables, retired)
        };
        let next = self.scene.walked(tables)?;
        self.numbers = numbers;
        self.last = Some(projection);
        let revision = next.as_ref().map(|r| r.header.revision);
        let session = self.session.as_mut().expect("a booted session");
        session
            .taken(&mut self.publication, revision)
            .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
        self.receiver.retire(retired);
        Ok(next)
    }

    /// A revision built from the pending delta's rows: from the rows it updates when it only
    /// updates rows in place, from its records and child lists when it creates, removes or
    /// moves nodes or the route changes, and from a diff of the whole projection where only
    /// a walk can publish it.
    #[cfg(not(exact_native))]
    fn delta(&mut self, allowed: bool) -> Result<Option<Revision>, String> {
        let allowed = self.delta_allowed(allowed);
        let session = self.session.as_ref().expect("a booted session");
        let core = &session.style_reader();
        let based = allowed && self.scene.based() && self.last.is_some();
        let change = based.then(|| match EDITS {
            true => core.pending_change(),
            false => core
                .pending_updates()
                .map(|updated| exact_core::scene_delta::PendingChange {
                    updated,
                    ..Default::default()
                }),
        });
        let change = change.flatten();
        // A row that has, or is held as having, a key or back action is the structural
        // builder's, which updates the keyed index: one whose key is cleared included.
        let keyed = |row: &exact_core::scene_delta::TextNode| {
            let held = self.numbers.held(row.id);
            let last = self.last.as_ref();
            publication::navigates(row)
                || held.is_some_and(|n| last.is_some_and(|l| l.keyed.holds(n)))
        };
        let structural = EDITS
            && change.as_ref().is_some_and(|c| {
                !(c.created.is_empty() && c.removed.is_empty() && c.parents.is_empty())
                    || self.publication.routed()
                    || c.updated.iter().any(keyed)
            });
        let (change, last) = match (change, &self.last) {
            (Some(change), Some(last)) if structural => {
                let rows = &self.entries.rows;
                let built = (self.sites).structure(core, &self.numbers, last, change, rows)?;
                (None, built.map(|b| (b, last)))
            }
            (change, _) => (change, None),
        };
        if let Some((mut built, last)) = last {
            {
                #[allow(unused_mut)]
                let mut change = built.change();
                #[cfg(test)]
                if self.seed == Seed::Unordered {
                    change.items.reverse();
                }
                let next = self.scene.change(&last.tables.roots, change)?;
                #[cfg(test)]
                let held =
                    (self.check.is_some()).then(|| (last.tables.clone(), self.numbers.clone()));
                let last = self.last.as_mut().expect("the last projection");
                built.install(core, &mut self.numbers, last)?;
                #[cfg(test)]
                if let Some((held, before)) = held {
                    let updated = self.last.as_ref().unwrap().tables.clone();
                    self.compare_publication(&held, before, next.as_ref(), &updated);
                }
                return Ok(next);
            }
        }
        let updates = change.filter(|_| !structural).map(|c| c.updated);
        if let (Some(updates), Some(last)) = (updates, &self.last) {
            #[cfg(test)]
            let before = self.numbers.clone();
            let frame = |row: &_| core.host_frame(row);
            let staged =
                self.sites
                    .update_in_place(core, &mut self.numbers, last, updates, frame, EDITS)?;
            if let Some(mut staged) = staged {
                #[cfg(test)]
                match self.seed {
                    Seed::Unordered => staged.removals.reverse(),
                    Seed::DropRow => staged.drop_last_row(),
                    _ => {}
                }
                let change = publisher::Change {
                    items: staged.items.iter().map(|(_, item)| item).collect(),
                    rows: std::mem::take(&mut staged.rows),
                    removals: std::mem::take(&mut staged.removals),
                };
                let next = self.scene.change(&last.tables.roots, change)?;
                #[cfg(test)]
                let held = (self.check.is_some()).then(|| (last.tables.clone(), before.clone()));
                let last = self.last.as_mut().expect("the last projection");
                staged.install(last);
                #[cfg(test)]
                if let Some((held, before)) = held {
                    let updated = self.last.as_ref().unwrap().tables.clone();
                    self.compare_publication(&held, before, next.as_ref(), &updated);
                }
                return Ok(next);
            }
        }
        // Number a staged copy: a refused publication leaves the host numbers.
        let mut numbers = self.numbers.clone();
        let projection = self
            .sites
            .project::<EDITS>(core, &self.entries, &mut numbers)?;
        let (entries, _) = publication::extent(&projection.tables);
        let held = self.last.as_ref().map(|l| &l.tables);
        core.table_work().count(|c| {
            c.entries_compared += entries + held.map_or(0, |t| publication::extent(t).0);
            c.whole_projections += u64::from(self.scene.based() && held.is_some());
        });
        let next = self.scene.make(held, &projection.tables)?;
        self.numbers = numbers;
        self.last = Some(projection);
        Ok(next)
    }
}

#[cfg(test)]
impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<'_, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Compare a revision built from a delta's rows with the one the comparison of a whole
    /// projection with the acknowledged tables builds for the same turn, byte for byte, the
    /// tables updated in place with the projection, and the host numbers installed with the
    /// ones the projection issues from `before`, the numbers held before the take.
    #[cfg(not(exact_native))]
    fn compare_publication(
        &mut self,
        held: &exact_scene::Tables,
        before: exact_core::scene_names::NodeNumbers,
        built: Option<&Revision>,
        updated: &exact_scene::Tables,
    ) {
        let session = self.session.as_ref().expect("a booted session");
        let mut numbers = before;
        // The comparison's own projection is the check's work, not the engine's.
        let counted = session.core().table_work().read();
        let projection =
            self.sites
                .project::<EDITS>(&session.style_reader(), &self.entries, &mut numbers);
        session.core().table_work().count(|c| *c = counted);
        let projection = match projection {
            Ok(p) => p,
            Err(e) => {
                return self
                    .check
                    .as_mut()
                    .unwrap()
                    .1
                    .push(format!("projection: {e}"))
            }
        };
        let header = built.map_or_else(Default::default, |r| r.header);
        let compared = publisher::Publisher::compared(header, held, &projection.tables);
        let bytes = |r: Option<&Revision>| r.map(|r| serde_json::to_vec(r).unwrap());
        let (checked, found) = self.check.as_mut().unwrap();
        *checked += 1;
        match compared {
            Err(e) => found.push(format!("comparison: {e}")),
            Ok(compared) if bytes(compared.as_ref()) != bytes(built) => found.push(format!(
                "revision {}: built from rows {built:?}, compared {compared:?}",
                header.revision
            )),
            Ok(_) => {}
        }
        if *updated != projection.tables {
            found.push(format!(
                "revision {}: in place differs from rebuild",
                header.revision
            ));
        }
        if numbers != self.numbers {
            found.push(format!(
                "revision {}: host numbers built from rows {:?}, projected {numbers:?}",
                header.revision, self.numbers
            ));
        }
    }
}

#[cfg(test)]
mod failure_tests;
// The generated sequences seed the structural builder, which the native carrier lacks.
#[cfg(all(test, not(exact_native)))]
mod fuzz_tests;
#[cfg(test)]
mod kept_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(all(test, debug_assertions))]
mod work_tests;
