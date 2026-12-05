//! Interim [`Engine`] over the copied runner, retired by the shell (README).
#![forbid(unsafe_code)]
mod build;
mod canonical;
pub use canonical::{CanonicalInterim, CanonicalInterimOptions};
mod checked;
mod links;
pub use links::{
    checked_router, CheckedRouterRequest, Links, ReplyEntry, RouterSelection, SelectedRequests,
    SelectedRouter,
};
mod input;
#[cfg(test)]
mod input_identity_tests;
pub use input::{ScrollRouterValue, Selected};
mod posted;
mod publication;
mod record;
use posted::{ArrivalStamp, InputTime, RetainedTurn, Shown, ShownStamp, Stamp};
pub use posted::{Posted, PostedTransfer, TurnHead};
pub use publication::ImagePublicationOwner;
use publication::{PublicationClaim, Publisher};
pub use record::{Declaration, Detail, Place};
mod why;
pub use why::Exclusion;
#[cfg(test)]
mod token_tests;
#[cfg(test)]
mod why_tests;
pub use build::{Compiled, DEFAULT_VIEWPORT};
#[path = "host.rs"]
mod layout;
use exact_engine_api::*;
use exact_engine_host as host;
use exact_kernel::Kernel;
use exact_location::Reason;
use exact_plan::{Plan, Value};
use exact_runner::runner::{router::Routing, ControlValue, Event as Raw, RunnerError};
pub use exact_runner::runner::{ListFeedbackEntry, SeekDriver};
pub use exact_runner::LISTS_WITHOUT_SEEK;
use exact_runner::{
    agent, DataError, DataSource, FailureKind as RunnerFailure, Outcome, RequestOut, Response,
    Runner, RunnerLinks, RunnerSelection,
};
use exact_scene::{Facts, Tables};
pub use host::{Publish, RECEIPTS, ROW_PAIRS, WALK};
use input::Firing;
use serde_json::Value as Json;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
#[doc = "The links and publisher a host's registry selected; links alone publish from receipts.\nA registry's router link is [`checked_router`], as is the router of links given alone."]
pub struct Linked(pub Links, pub Publish);
impl From<Links> for Linked {
    fn from(links: Links) -> Self {
        Self(links, RECEIPTS)
    }
}
impl From<RunnerLinks> for Linked {
    fn from(links: RunnerLinks) -> Self {
        Links::from(links).into()
    }
}
/// A registry's links with interpreter and reply entries typed for its data source.
pub struct SelectedLinks<S: Answering = Declared> {
    router: Option<fn(&RouterSelection) -> SelectedRouter>,
    publish: Publish,
    runner: RunnerSelection<S>,
    replies: Option<ReplyLinks<S>>,
}

impl From<Linked> for SelectedLinks {
    #[inline(always)]
    fn from(linked: Linked) -> Self {
        Self::for_plan_inputs::<true>(linked)
    }
}

impl SelectedLinks {
    #[inline(always)]
    fn for_plan_inputs<const INPUTS: bool>(linked: Linked) -> Self {
        Self::with_replies(linked, INPUTS)
    }
}

impl<S: Answering> SelectedLinks<S> {
    #[inline(always)]
    fn for_answers(linked: Linked) -> Self {
        Self::with_replies(linked, true)
    }

    /// Open with the product registry, for constructors that inspect plan rows before boot.
    #[inline(always)]
    pub fn decode_plan(&self, bytes: &[u8]) -> Result<Plan, String> {
        self.runner
            .decode_plan(bytes)
            .map_err(|error| error.to_string())
    }

    #[inline(always)]
    fn with_replies(Linked(links, publish): Linked, clock_inputs: bool) -> Self {
        let (requests, replies) = match links.requests {
            Some(link) => (Some(link.protocol), Some(ReplyLinks::LINKED)),
            None => (None, None),
        };
        Self {
            router: links.router,
            publish,
            runner: RunnerSelection::with_reply_driver(
                links.runner,
                requests,
                clock_inputs.then(Runner::reply_driver),
            ),
            replies,
        }
    }
}

pub struct Declared;
impl DataSource for Declared {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}
#[doc = "The interim's data source: [`Declared`] for a plan whose sources the runner answers itself,\nor one for a plan with app sources (LLP 1172.005 E20). A host picks it by constructor, from\nthe plan ([`Interim::app_sources`]), so a host whose plan has none links no other."]
pub trait Answering: DataSource + Sized + TicketHistory + 'static {
    #[doc = "Whether this source issues calls; the hooks below run only where it does, so the engine\nover [`Declared`] compiles to what it was before them."]
    const CALLS: bool;
    #[doc(hidden)]
    type Clock: ClockStorage;
    #[doc(hidden)]
    const CAPTURES_SHOWN: bool = false;
    #[doc(hidden)]
    const LEGACY_CLOCK: bool = true;
    fn fresh() -> Self;
    /// Whether the runner's request is an app call this source asked; it is then released.
    fn issued(&mut self, out: &RequestOut, capability: &Capability) -> bool;
    /// Released calls in issue order, each carrying its original capability.
    fn released(&mut self) -> Vec<Call<Capability>>;
    /// What the runner parses for `reply` to `ticket`, or why the reply does not fit its work.
    fn land(&mut self, plan: &Plan, ticket: Ticket, reply: Reply) -> Result<Outcome, String>;
    #[doc = "Append resource writes to an empty vector. They follow the plan's slot writes in the record.\nA turn that was not accepted records none."]
    fn wrote(runner: &mut Runner<Self>, verdict: Verdict, writes: &mut Vec<Write>);
    #[doc = "The end of every committing public turn, after its record is written: a selected\nengine's turn decisions (`engine/interim/origin`). Every other source does nothing."]
    fn turn_recorded(_: &mut Interim<Self>, _: Verdict) {}
    /// Bit-exact projection of data-source state (LLP 1196 D1a); fail-closed by default.
    #[doc(hidden)]
    fn canonical_source(
        &self,
        _ticket_map: &BTreeMap<u64, u64>,
        _out: &mut Vec<u8>,
        opaque: &mut Vec<&'static str>,
        _boundary_violations: &mut Vec<&'static str>,
    ) {
        opaque.push("Answering.source");
    }
    /// An optional per-engine encoding counter for release-mode measurements.
    #[doc(hidden)]
    #[inline(always)]
    fn slot_encoding_counts(&self) -> Option<&std::cell::Cell<[usize; 2]>> {
        None
    }
}
impl Answering for Declared {
    const CALLS: bool = false;
    type Clock = Clockless;
    #[inline(always)]
    fn fresh() -> Self {
        Declared
    }
    #[inline(always)]
    fn issued(&mut self, _: &RequestOut, _: &Capability) -> bool {
        false
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        vec![]
    }
    fn land(&mut self, _: &Plan, _: Ticket, reply: Reply) -> Result<Outcome, String> {
        http(reply)
    }
    #[inline(always)]
    fn wrote(_: &mut Runner<Self>, _: Verdict, _: &mut Vec<Write>) {}
    #[inline(always)]
    fn canonical_source(
        &self,
        _: &BTreeMap<u64, u64>,
        _: &mut Vec<u8>,
        _: &mut Vec<&'static str>,
        _: &mut Vec<&'static str>,
    ) {
    }
}
pub fn http(reply: Reply) -> Result<Outcome, String> {
    let kind = |kind| match kind {
        FailureKind::Network => RunnerFailure::Network,
        FailureKind::Timeout => RunnerFailure::Timeout,
        FailureKind::Refused => RunnerFailure::Refused,
        FailureKind::Status | FailureKind::Decode => RunnerFailure::Unsupported,
    };
    Ok(match reply {
        Reply::Response {
            status,
            headers,
            body,
        } => Outcome::Response(Response {
            status,
            headers,
            body,
        }),
        Reply::Failed { kind: k, message } => Outcome::Failed {
            kind: kind(k),
            message,
        },
        Reply::Called(_) => return Err("an app call's answer was delivered to HTTP work".into()),
        Reply::Durable(_) => {
            return Err("a durable completion was delivered to HTTP work".into());
        }
        #[cfg(exact_canvas_draw)]
        Reply::Drawn(_) => return Err("a canvas draw's answer was delivered to HTTP work".into()),
    })
}
/// The engine over a plan with app sources, `S` issuing them as calls.
pub struct Calling<S: Answering>(Interim<S>);
impl<S: Answering> std::ops::Deref for Calling<S> {
    type Target = Interim<S>;
    fn deref(&self) -> &Interim<S> {
        &self.0
    }
}
impl<S: Answering> std::ops::DerefMut for Calling<S> {
    fn deref_mut(&mut self) -> &mut Interim<S> {
        &mut self.0
    }
}
impl<S: Answering> Calling<S> {
    /// The host's links are constants where this is called, and a product links only the
    /// entries they select, so the selection is made at the call.
    #[inline(always)]
    pub fn new(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Interim::calling(plan, session, host, viewport, links).map(Self)
    }
    fn interim(&mut self) -> &mut Interim<S> {
        &mut self.0
    }
    pub fn scrollable(&self) -> Vec<Node> {
        self.0.scrollable()
    }
    /// Construct from an app directory's source, as [`Interim::new`] does.
    pub fn from_app(app: &Path, session: u64) -> Result<Self, String> {
        Self::compiled(&Compiled::new(app)?, session)
    }
    /// Construct from an app compiled once, as [`Interim::compiled`] does.
    pub fn compiled(app: &Compiled, session: u64) -> Result<Self, String> {
        Interim::compiled_with_source(app, session).map(Self)
    }
    /// The data source, once the app is open.
    pub fn source(&self) -> Option<&S> {
        self.runner.as_ref().map(Runner::data_ref)
    }
}
impl<S: Answering> Calls for Calling<S> {
    fn take_calls(&mut self) -> Vec<Call<Capability>> {
        self.runner
            .as_mut()
            .map(|runner| runner.data().released())
            .unwrap_or_default()
    }
}
use replies::{ReplyBook, ReplyLinks};
#[derive(Clone, Debug)]
pub struct Capability {
    ticket: Ticket,
    session: u64,
    generation: u64,
    owner: u64,
    stamp: Option<reply_authority::ReplyStamp>,
}
const QUEUE_BOUND: usize = 16;
#[doc = "The plan's input part: a posted scroll or clock, or (`within` a turn) a scroll an\nobservation resolved to."]
type Input<S> = fn(&mut Interim<S>, Event, bool) -> Verdict;
type PrepareScroll = fn(&mut host::Host, bool);
type SelectedInput<S> = (Input<S>, Option<PrepareScroll>);

type Edit<S> = fn(&mut Interim<S>, String, String) -> Result<Answered, Verdict>;
pub struct Interim<S: Answering = Declared> {
    app: PathBuf,
    replies: Option<Box<ReplyBook<S::Clock>>>,
    reply_links: Option<ReplyLinks<S>>,
    plan: Plan,
    links: RunnerSelection<S>,
    input: Input<S>,
    canonical: Option<host::Url>,
    map: Option<Box<build::Sites>>,
    edit: Option<Edit<S>>,
    measure: Box<dyn Fn() -> Box<dyn exact_kernel::TextMeasurer>>,
    viewport: Viewport,
    runner: Option<Runner<S>>,
    at: Ledger,
    turns: Vec<Option<RetainedTurn<S>>>,
    forgotten_prefix: usize,
    next_turn: u64,
    #[cfg(test)]
    transfer_visits: usize,
    #[cfg(test)]
    legacy_visits: usize,
    #[cfg(test)]
    seed_legacy_rescan: bool,
    #[cfg(test)]
    seed_second_transfer_scan: bool,
    slot_snapshot: slots::SlotSnapshot,
    #[cfg(any(debug_assertions, exact_slot_tests))]
    slot_work: slots::Work,
    scene: host::Host,
    declarations: record::Declarations,
    #[cfg(exact_native)]
    native_decision: exact_scene::NativeDecision,
    dialogs: Option<Box<dyn dialog_presentation::DialogCarrier<S>>>,
    publication: Option<Box<dyn PublicationClaim>>,
    #[cfg(all(exact_native, debug_assertions))]
    dialog_publisher_seed: Option<&'static str>,
    #[cfg(exact_canvas_draw)]
    draw_surfaces: Option<drawing::Selection>,
    #[cfg(all(exact_canvas_draw, exact_native, debug_assertions))]
    draw_native_visits: std::cell::Cell<[usize; 2]>,
    #[cfg(exact_native)]
    initial_insets: SafeAreaInsets,
    #[cfg(exact_native)]
    input_slots: input_slots::InputSlots<S>,
    #[cfg(exact_native)]
    native_given: native::Given,
}
#[derive(Default)]
struct Ledger {
    #[cfg(debug_assertions)]
    input_seed: exact_scene::InputSeed,
    files: Vec<PathBuf>,
    queue: VecDeque<Event>,
    issued: BTreeMap<Ticket, Verdict>,
    #[cfg(test)]
    reply_cost: [usize; 3],
    #[cfg(test)]
    request_collections: usize,
    work: Vec<Work<Capability>>,
    cancelled: Vec<Ticket>,
    url: String,
    top: u64,
    visits: Vec<(u64, String)>,
    routes: Vec<(u64, u32)>,
    #[cfg(exact_native)]
    presented: Option<presented_stack::Selection>,
    refusal: Option<String>,
    scrolls: input::Scrolls,
    row_reuse: bool,
    renewed_epoch: u64,
    #[cfg(debug_assertions)]
    scroll_work: std::cell::Cell<[usize; 5]>,
}
impl Interim<Declared> {
    /// Read the identity of work issued by the plain interim.
    pub fn info(capability: &Capability) -> CapabilityInfo {
        capability.info()
    }

    /// The optional links selected by a delivered plan, before construction.
    pub fn required_links(bytes: &[u8]) -> Result<Links, String> {
        Ok(Links::required(
            &Plan::decode(bytes).map_err(|e| e.to_string())?,
        ))
    }
    /// Construct from a delivered plan, without compiling or loading source files.
    pub fn from_plan(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::from_plan_inputs::<true>(plan, session, host, viewport, links)
    }
    /// The host's build chooses inputs from the plan before linking this constructor.
    #[inline(always)]
    pub fn from_plan_inputs<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::from_plan_selected::<INPUTS>(
            plan,
            session,
            host,
            viewport,
            SelectedLinks::for_plan_inputs::<INPUTS>(links.into()),
        )
    }

    /// Construct with the registry's typed selection, before the plan is opened.
    #[inline(always)]
    pub fn from_plan_selected<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: SelectedLinks,
    ) -> Result<Self, String> {
        Self::calling_with_input(
            plan,
            session,
            host,
            viewport,
            links,
            Self::select_input::<INPUTS>(Self::host_input::<INPUTS>()),
        )
    }
    /// Plans select the two input handlers at build time, like their app sources and router.
    pub fn required_inputs(bytes: &[u8]) -> Result<bool, String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        Ok(!plan.timers.is_empty() || has_scroll(&plan))
    }

    /// A styled platform receives every resolved run and paragraph fact.
    pub fn from_styled_plan(
        plan: &[u8],
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::from_styled_plan_inputs::<true>(plan, session, platform, viewport, links)
    }
    pub fn from_styled_plan_inputs<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::from_styled_plan_selected::<INPUTS>(
            plan,
            session,
            platform,
            viewport,
            SelectedLinks::for_plan_inputs::<INPUTS>(links.into()),
        )
    }

    /// Construct with the registry's typed selection, before the plan is opened.
    pub fn from_styled_plan_selected<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: SelectedLinks,
    ) -> Result<Self, String> {
        let platform: std::rc::Rc<dyn StyledPlatform> = platform.into();
        let plan = links.decode_plan(plan)?;
        Self::planned(
            plan,
            session,
            Box::new(move || Box::new(host::StyledMeasure(platform.clone()))),
            viewport,
            links,
            Self::select_input::<INPUTS>(Self::host_input::<INPUTS>()),
        )
    }
    #[doc = "The plan's app sources: rows no `fetches` or `modules` row answers and the runner does not\nown. A host with none constructs this engine; one with any, [`Calling`] over a source\nthat answers them as calls."]
    pub fn app_sources(bytes: &[u8]) -> Result<Vec<String>, String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        Ok(app_sources(&plan))
    }
    /// [`Interim::app_sources`] of the plan this engine runs.
    pub fn own_app_sources(&self) -> Vec<String> {
        app_sources(&self.plan)
    }
}
fn has_scroll(plan: &Plan) -> bool {
    plan.nodes.iter().any(|node| {
        matches!(
            exact_kernel::NodeType::from_wire(node.node_type),
            Some(exact_kernel::NodeType::List | exact_kernel::NodeType::ScrollView)
        )
    })
}

fn app_sources(plan: &Plan) -> Vec<String> {
    let names = plan.sources.iter().map(|s| plan.str(s.name));
    let app = |n: &&str| {
        plan.fetch_named(n).is_none()
            && plan.module_named(n).is_none()
            && !exact_plan::runner_owned_source(n)
    };
    names.filter(app).map(String::from).collect()
}
impl<S: Answering> Interim<S> {
    fn input_event(&mut self, event: Event, within: bool) -> Verdict {
        (self.input)(self, event, within)
    }
    #[inline(always)]
    fn interim(&mut self) -> &mut Self {
        self
    }
    #[inline(always)]
    fn calling(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::calling_with_input(
            plan,
            session,
            host,
            viewport,
            SelectedLinks::for_answers(links.into()),
            Self::select_input::<true>(Self::host_input::<true>()),
        )
    }
    #[inline(always)]
    fn calling_with_input(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: SelectedLinks<S>,
        input: SelectedInput<S>,
    ) -> Result<Self, String> {
        let plan = links.decode_plan(plan)?;
        let host: std::rc::Rc<dyn Platform> = host.into();
        Self::planned(
            plan,
            session,
            Box::new(move || Box::new(host::Measure(host.clone()))),
            viewport,
            links,
            input,
        )
    }
    fn planned(
        plan: Plan,
        session: u64,
        measure: Box<dyn Fn() -> Box<dyn exact_kernel::TextMeasurer>>,
        viewport: Viewport,
        links: SelectedLinks<S>,
        (input, prepare_scroll): SelectedInput<S>,
    ) -> Result<Self, String> {
        let SelectedLinks {
            router,
            publish,
            runner,
            replies,
        } = links;
        let router = links::resolve_router(router, &plan);
        let links = runner.with_router(router.as_ref().map(|selected| selected.factory), &plan)?;
        if !host::valid(viewport) {
            return Err("supply a positive finite viewport and font".into());
        }
        let canonical = router
            .as_ref()
            .filter(|_| plan.router.is_some())
            .map(|router| router.canonical_url);
        if let Some(url) = canonical {
            url(&plan, None).map_err(|e| e.to_string())?;
        }
        let mut scene = host::Host::unrouted(session, publish)?;
        #[cfg(exact_native)]
        let native_navigation = build::has_native_navigation(&plan);
        #[cfg(not(exact_native))]
        let native_navigation = false;
        if let Some(select) = router.as_ref().and_then(|router| router.input_bindings) {
            select(&mut scene);
        } else if native_navigation {
            scene.use_walk_coverage();
        }
        if let Some(prepare) = prepare_scroll.filter(|_| has_scroll(&plan)) {
            if let Some(install) = router.and_then(|router| router.mounted_scroll_bindings) {
                install(&mut scene);
            }
            prepare(&mut scene, native_navigation);
        }
        Ok(Self {
            canonical,
            input,
            app: PathBuf::new(),
            replies: None,
            reply_links: replies,
            plan,
            links,
            map: None,
            edit: None,
            measure,
            viewport,
            runner: None,
            at: Ledger::default(),
            turns: Vec::new(),
            forgotten_prefix: 0,
            next_turn: 0,
            #[cfg(test)]
            transfer_visits: 0,
            #[cfg(test)]
            legacy_visits: 0,
            #[cfg(test)]
            seed_legacy_rescan: false,
            #[cfg(test)]
            seed_second_transfer_scan: false,
            slot_snapshot: Default::default(),
            #[cfg(any(debug_assertions, exact_slot_tests))]
            slot_work: Default::default(),
            scene,
            declarations: Default::default(),
            #[cfg(exact_native)]
            native_decision: Default::default(),
            dialogs: None,
            publication: None,
            #[cfg(all(exact_native, debug_assertions))]
            dialog_publisher_seed: None,
            #[cfg(exact_canvas_draw)]
            draw_surfaces: None,
            #[cfg(all(exact_canvas_draw, exact_native, debug_assertions))]
            draw_native_visits: Default::default(),
            #[cfg(exact_native)]
            initial_insets: SafeAreaInsets::default(),
            #[cfg(exact_native)]
            input_slots: Default::default(),
            #[cfg(exact_native)]
            native_given: Default::default(),
        })
    }
    /// The settled kernel, for a comparison that reads what each node holds.
    #[doc(hidden)]
    pub fn kernel(&self) -> Option<&Kernel> {
        self.runner.as_ref().map(Runner::kernel)
    }
    /// The runner's retained journal lines, for a comparison of what each engine journals.
    #[doc(hidden)]
    pub fn journal_lines(&self) -> Vec<String> {
        let lines = self
            .runner
            .as_ref()
            .map(|r| r.journal().map(String::from).collect());
        lines.unwrap_or_default()
    }
    pub fn walk(&self) -> Result<Option<Tables>, String> {
        let facts = Facts {
            visits: &self.at.visits,
            routes: &self.at.routes,
            ..Facts::default()
        };
        let Some(runner) = &self.runner else {
            return Ok(None);
        };
        #[cfg(exact_native)]
        let pressed = self.native_pressed();
        #[cfg(exact_native)]
        let input_flags = self.input_slots.flags(runner);
        #[cfg(exact_native)]
        let facts = Facts {
            pressed: Some(&|id| pressed.contains(&id)),
            input_flags: input_flags.as_ref().map(|read| read as _),
            ..presented_stack::facts(&self.at, facts)
        };
        let reading = self.dialogs.as_deref().and_then(|carrier| {
            carrier
                .hooks()
                .back_projection
                .map(|project| project(runner, carrier, &self.scene, &facts))
        });
        let read = |node, outlet| {
            reading
                .as_ref()
                .is_some_and(|reader| reader.enabled(node, outlet))
        };
        let facts = Facts {
            back_guard: reading.as_ref().map(|_| &read as &dyn Fn(u32, u32) -> bool),
            ..facts
        };
        self.scene.walk(runner.kernel(), &facts).map(Some)
    }
    /// The links a runner of this session is built with: under a native host, with its check
    /// of each commit's tree.
    fn runner_links(&self) -> RunnerSelection<S> {
        #[cfg(exact_native)]
        return self.links.with_tree_check(self.native_tree_check());
        #[cfg(not(exact_native))]
        self.links
    }
    #[inline(always)]
    fn turn(&mut self, cause: Cause<Firing<S>>, act: impl FnOnce(&mut Self) -> Verdict) -> Verdict {
        self.refresh_slots(true);
        let (target, handler) = self.aimed(&cause);
        self.at.refusal = None;
        let verdict = act(self);
        self.finish_turn(cause, verdict, target, handler)
    }

    #[doc = "Collect the runner's committed effects. The route and its presentation are\npublished from the same accepted change."]
    fn effects(&mut self, delivered: Option<Ticket>) -> (Vec<Ticket>, Vec<Ticket>) {
        if let Some(links) = self.reply_links {
            return (links.collect)(self, delivered);
        }
        self.retain_routes();
        (Vec::new(), Vec::new())
    }

    fn retain_routes(&mut self) {
        let at = &mut self.at;
        if let Some(runner) = self.runner.as_mut() {
            let changed = runner.take_router_change();
            let routes_changed = changed.is_some();
            if let Some(change) = changed {
                (at.url, at.top) = (change.location(), change.top);
                (at.visits, at.routes) = (change.visits, change.routes);
                #[cfg(exact_native)]
                presented_stack::commit(at, &self.plan, runner);
            }
            let facts = Facts {
                routes_changed,
                ..at.scene_facts()
            };
            layout::retain_input(&mut self.scene, runner, &facts);
        }
    }
    fn texts(&self, node: Node) -> Result<Vec<String>, Verdict> {
        let kernel = self.runner.as_ref().ok_or(Verdict::Ended)?.kernel();
        let (mut stack, mut out) = (vec![node], vec![]);
        while let Some(id) = stack.pop() {
            if let Some(n) = kernel.node(id) {
                for prop in [exact_kernel::PropId::Text, exact_kernel::PropId::Value] {
                    out.extend(
                        n.props
                            .str(prop)
                            .map(|v| agent::shown_value(n.props, v).into()),
                    );
                }
                stack.extend(n.children().into_iter().rev());
            }
        }
        Ok(out)
    }
    fn site(&mut self, node: Node) -> Option<Site> {
        let runner = self.runner.as_ref()?;
        let at = build::At::Node(runner.site_of(node)?.0 .0 as usize);
        let source = self.map.as_ref()?.at(at, &mut self.at.files)?;
        let style: Json = serde_json::from_str(&agent::node(runner, node)).ok()?;
        let tokens = style["style"]
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v["token"]["text"].as_str()?.into())))
            .collect();
        Some(Site { source, tokens })
    }
}
#[inline(never)]
fn json(value: &Value) -> String {
    record::slot_value(value, agent::untyped_json)
}
fn committed<T>(cause: &mut Option<String>, result: Result<T, RunnerError>) -> Verdict {
    match result {
        Ok(_) => Verdict::Accepted,
        Err(e) => {
            *cause = Some(format!("{e:?}"));
            Verdict::CommitRefused
        }
    }
}
impl<S: Answering> Interim<S> {
    fn post_worker_input(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
    ) -> Result<Verdict, Event> {
        if !S::Clock::SELECTED {
            return Err(event);
        }
        Ok(self.post_input(event, InputTime::Worker(arrival)))
    }

    fn post_input(&mut self, event: Event, time: InputTime) -> Verdict {
        #[cfg(exact_native)]
        if matches!(&event, Event::Submit { .. }) {
            return self
                .input_slots
                .submit
                .map_or(Verdict::AppRefused, |receive| {
                    receive(input_slots::field_submit::Input::Raw)
                });
        }
        if self.refuses_raw_shown(&event) {
            return Verdict::WrongSession;
        }
        if self.refuses_raw_clock(&event) {
            return Verdict::AppRefused;
        }
        self.enqueue_input(event, None, time, false)
    }
    fn run_posted(
        &mut self,
        input: impl FnOnce(&mut Self, Event, bool) -> Verdict,
        publisher: Publisher,
    ) -> Verdict {
        self.run_posted_input::<true>(input, publisher)
            .unwrap_or(Verdict::OutOfOrder)
    }

    fn drain_posted(
        &mut self,
        input: impl Fn(&mut Self, Event, bool) -> Verdict + Copy,
    ) -> Result<(), Verdict> {
        loop {
            let queued = self.posted_len();
            let verdict = self
                .run_posted_input::<true>(input, Publisher::Ordinary)
                .ok_or(Verdict::OutOfOrder)?;
            if verdict == Verdict::Idle {
                return Ok(());
            }
            if S::Clock::SELECTED && self.posted_len() == queued {
                return Err(verdict);
            }
        }
    }

    // A blocked publisher leaves the event queued. A dispatched verdict may be a refusal.
    fn run_posted_input<const DRIVE: bool>(
        &mut self,
        input: impl FnOnce(&mut Self, Event, bool) -> Verdict,
        publisher: Publisher,
    ) -> Option<Verdict> {
        let _owner = match &self.publication {
            Some(claim) => Some(claim.admit_input(
                publisher,
                &self.at.queue,
                self.dialog_publisher_seeded("input owner"),
            )?),
            None => None,
        };
        let dispatch = |engine: &mut Self, observation| {
            engine.dispatch_next_posted(input, publisher, _owner, observation)
        };
        Some(if DRIVE && S::Clock::SELECTED {
            self.with_due_work(dispatch)
        } else {
            dispatch(self, None)
        })
    }

    #[inline(always)]
    fn dispatch_next_posted(
        &mut self,
        input: impl FnOnce(&mut Self, Event, bool) -> Verdict,
        publisher: Publisher,
        _owner: Option<Publisher>,
        observation: Option<f64>,
    ) -> Verdict {
        #[cfg(exact_native)]
        let mut shown_secure = false;
        let (event, arrival) = match self.pop_posted::<true>(
            observation,
            #[cfg(exact_native)]
            &mut shown_secure,
            #[cfg(exact_native)]
            _owner,
        ) {
            Some(Ok(event)) => event,
            Some(Err(verdict)) => return verdict,
            None => return Verdict::Idle,
        };
        if S::Clock::SELECTED && matches!(event, Event::Clock { .. }) {
            let from = self.next_turn_index();
            let verdict = input(self, event, false);
            self.record_arrival_from(from, arrival);
            return verdict;
        }
        self.with_posted_arrival(arrival, |engine| {
            engine.dispatch_posted(
                event,
                input,
                #[cfg(exact_native)]
                shown_secure,
                #[cfg(exact_native)]
                None,
                publisher,
            )
        })
    }

    #[cfg_attr(exact_native, inline(never))]
    fn dispatch_posted(
        &mut self,
        event: Event,
        input: impl FnOnce(&mut Self, Event, bool) -> Verdict,
        #[cfg(exact_native)] shown_secure: bool,
        #[cfg(exact_native)] companion: Option<&dyn CompanionInput<S>>,
        publisher: Publisher,
    ) -> Verdict {
        if matches!(event, Event::Clock { .. } | Event::Scroll { .. }) {
            return input(self, event, false);
        }
        #[cfg(exact_native)]
        let mut legacy_generation = 0;
        #[cfg(exact_native)]
        if matches!(event, Event::Observed { .. }) {
            if let Some(observe) = self
                .input_slots
                .fields
                .as_ref()
                .and_then(|fields| fields.observation())
            {
                if let Some(verdict) = observe(
                    self,
                    &event,
                    shown_secure,
                    companion,
                    &mut legacy_generation,
                ) {
                    return verdict;
                }
            }
        }
        #[cfg(exact_native)]
        let shown_secure = shown_secure || self.delivery_is_private(&event);
        #[cfg(exact_native)]
        if matches!(&event, Event::Native { kind, .. } if input_slots::reader(*kind)) {
            return self.run_reader(event, shown_secure);
        }
        let (cause, event) = match event {
            Event::Shown {
                revision,
                generation,
                input,
            } => {
                let Some(runner) = &self.runner else {
                    return Verdict::Dropped;
                };
                let recorded = Event::Shown {
                    revision,
                    generation,
                    input: input.clone(),
                };
                match layout::shown(self, runner, revision, generation, *input) {
                    Ok(event) => (recorded, event),
                    Err(verdict) => return verdict,
                }
            }
            event => (event.clone(), event),
        };
        #[cfg(exact_native)]
        let event = match (event, self.selected_text()) {
            (Event::Text { node, text }, Some(receive)) => {
                return receive(self, cause, node, text, shown_secure);
            }
            (event, _) => event,
        };
        #[cfg(exact_native)]
        let mut cause = cause;
        #[cfg(exact_native)]
        if shown_secure {
            self.mask_private_record(record::PrivateRecord::Cause(&mut cause));
        } else if let Event::Observed { record, value } = &mut cause {
            self.mask_lost_field_observation(record, value);
        }
        #[cfg(exact_native)]
        let mut edited = None;
        let verdict = self.posted_turn(Cause::Event(cause), |me| {
            let event = match event {
                Event::Observed { record, value } => {
                    #[cfg(exact_native)]
                    if record.kind == exact_scene::Observed::Navigation as u32 {
                        if let Some(carrier) = &me.dialogs {
                            if let Some(verdict) =
                                (carrier.hooks().image_navigation)(me, publisher, record, &value)
                            {
                                return verdict;
                            }
                        }
                    }
                    let Some(runner) = &me.runner else {
                        return Verdict::Dropped;
                    };
                    #[cfg(exact_native)]
                    let record = if legacy_generation == 0 {
                        record
                    } else {
                        Observation {
                            generation: legacy_generation,
                            ..record
                        }
                    };
                    match layout::with_input_facts(runner, me.at.scene_facts(), |facts| {
                        me.scene.observed(record, &value, runner.kernel(), facts)
                    }) {
                        Ok(Some(e)) => {
                            #[cfg(exact_native)]
                            if matches!(&e, Event::Back) {
                                if let Some(carrier) = &me.dialogs {
                                    return (carrier.hooks().attempt_navigation)(
                                        me,
                                        publisher,
                                        record.revision,
                                        record.interaction,
                                    );
                                }
                            }
                            #[cfg(exact_native)]
                            if matches!(&e, Event::Text { .. }) {
                                edited = Some((record.node, record.node_generation));
                            }
                            e
                        }
                        Ok(None) => return Verdict::Accepted,
                        Err(v) => return v,
                    }
                }
                e => e,
            };
            #[cfg(exact_native)]
            if let Event::Native {
                target,
                kind,
                request,
                value,
            } = event
            {
                return me.native_event(publisher, target, kind, request, value);
            }
            if matches!(&event, Event::Back) {
                if let Some(back) = me.dialogs.as_ref().and_then(|carrier| carrier.hooks().back) {
                    if let Some(verdict) = back(me, publisher) {
                        return verdict;
                    }
                }
            }
            let Some(runner) = me.runner.as_mut() else {
                return Verdict::Ended;
            };
            match event {
                #[cfg(exact_native)]
                Event::Native { .. } => unreachable!("native input enters its optional door"),
                Event::Press { node } => {
                    committed(&mut me.at.refusal, runner.dispatch(node, Raw::Press))
                }
                Event::Text { node, text } => {
                    let raw = Raw::Input(ControlValue::Text(text));
                    committed(&mut me.at.refusal, runner.dispatch(node, raw))
                }
                Event::Back => committed(&mut me.at.refusal, runner.host_back(me.at.top)),
                e @ (Event::Scroll { .. } | Event::Clock { .. }) => input(me, e, true),
                Event::Shown { .. } | Event::Observed { .. } => unreachable!(),
                #[cfg(exact_native)]
                Event::Submit { .. } => Verdict::AppRefused,
            }
        });
        #[cfg(exact_native)]
        if shown_secure {
            self.mask_private_record(record::PrivateRecord::Writes);
        }
        #[cfg(exact_native)]
        if let (Verdict::Accepted, Some((node, generation)), Some(fields)) =
            (verdict, edited, &mut self.input_slots.fields)
        {
            fields.applied(node, generation);
        }
        verdict
    }
}
impl<S: Answering> Interim<S> {
    fn acknowledge_scene_revision(
        &mut self,
        publisher: Publisher,
        shown: Acknowledgement,
    ) -> Verdict {
        if !self.accepts_publisher(publisher, "acknowledge") {
            return Verdict::OutOfOrder;
        }
        self.scene.acknowledge(shown)
    }

    fn refuse_scene_revision(&mut self, shown: Acknowledgement, publisher: Publisher) -> Verdict {
        if !self.accepts_publisher(publisher, "refuse") {
            return Verdict::OutOfOrder;
        }
        let verdict = self.scene.refuse(shown);
        if verdict == Verdict::Accepted {
            self.settle_dialog_publication(
                publisher,
                shown,
                dialog_presentation::DialogReceipt::Refused,
            );
            #[cfg(exact_native)]
            if let Some(receive) = self.input_slots.submit {
                receive(input_slots::field_submit::Input::Refused(
                    self,
                    shown.revision,
                ));
            }
        }
        verdict
    }

    fn take_scene_revision(&mut self, publisher: Publisher) -> Result<Option<Revision>, String> {
        if let Some(claim) = &self.publication {
            claim.admit_take(publisher, self.dialog_publisher_seeded("take"))?;
        }
        if self.scene.in_flight() {
            return Ok(None);
        }
        self.stamp_borrowed_posted();
        self.publication_layout()?;
        let revision = if let Some(carrier) = &self.dialogs {
            (carrier.hooks().publish)(self, publisher)
        } else {
            self.next_scene_revision(None)
        };
        #[cfg(exact_native)]
        if revision.is_ok() {
            self.field_publication_taken();
        }
        revision
    }

    fn next_scene_revision(
        &mut self,
        guarded: Option<dialog_presentation::GuardedNext<S>>,
    ) -> Result<Option<Revision>, String> {
        let me = self;
        let facts = me.at.scene_facts();
        #[cfg(all(exact_native, not(exact_canvas_draw)))]
        let pressed = me.native_pressed();
        #[cfg(all(exact_native, not(exact_canvas_draw)))]
        let facts = Facts {
            pressed: Some(&|id| pressed.contains(&id)),
            ..presented_stack::facts(&me.at, facts)
        };
        #[cfg(all(exact_native, exact_canvas_draw))]
        let bulk = me.draw_surfaces.is_none().then(|| me.native_pressed());
        #[cfg(all(exact_native, exact_canvas_draw))]
        let pressed = |id| match &bulk {
            Some(pressed) => pressed.contains(&id),
            None => me.runner.as_ref().is_some_and(|runner| {
                runner
                    .handlers_of(id)
                    .contains(&exact_plan::EventKind::Press)
            }),
        };
        #[cfg(all(exact_native, exact_canvas_draw))]
        let facts = Facts {
            pressed: Some(&pressed),
            ..presented_stack::facts(&me.at, facts)
        };
        #[cfg(exact_native)]
        let input_flags = me
            .runner
            .as_ref()
            .and_then(|runner| me.input_slots.flags(runner));
        #[cfg(exact_native)]
        let facts = Facts {
            input_flags: input_flags
                .as_ref()
                .map(|read| read as &exact_scene::InputFlags<'_>),
            ..facts
        };
        let Some(runner) = me.runner.as_ref() else {
            return Ok(None);
        };
        if let Some(guarded) = guarded {
            let carrier = me
                .dialogs
                .as_deref()
                .expect("the Back publisher was selected");
            return guarded(runner, carrier, &mut me.scene, &facts);
        }
        me.scene.next(runner.kernel(), &facts)
    }
}

macro_rules! clock_journal {
    ($input:expr) => {
        fn replay_delivery(
            &mut self,
            capability: &Capability,
            reply: Reply,
            arrival: Option<Arrival>,
        ) -> Verdict {
            Interim::replay_delivery(self.interim(), capability, reply, arrival)
        }

        fn resize_recorded(
            &mut self,
            viewport: Viewport,
            recorded: Option<Arrival>,
        ) -> (Verdict, Option<Arrival>) {
            if let Err(blocked) = self.drain_posted($input) {
                return (blocked, None);
            }
            self.interim().resize_at_recorded_key(viewport, recorded)
        }
    };
}

macro_rules! engine {
    ($input:path $(, $journal:ident)?; $($head:tt)*) => { $($head)* {
    type Capability = Capability;
    fn info(capability: &Capability) -> CapabilityInfo {
        capability.info()
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.post_input(event, InputTime::Host(None))
    }
    fn post_worker(&mut self, event: Event, arrival: Option<Arrival>) -> Result<Verdict, Event> {
        self.post_worker_input(event, arrival)
    }
    fn run(&mut self) -> Verdict {
        self.run_posted($input, Publisher::Ordinary)
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.drain_posted($input)?;
        let kernel = self.runner.as_ref().ok_or(Verdict::Ended)?.kernel();
        Ok(match question {
            Question::Find { test_id } => {
                let key = kernel.find_first_by_test_id(&test_id);
                Answered::Node(key.and_then(|k| kernel.node_by_key(k)).map(|n| n.id))
            }
            Question::Text { node } => Answered::Texts(self.texts(node)?),
            Question::Site { node } => Answered::Site(self.site(node).ok_or(Verdict::AppRefused)?),
            Question::Sources => {
                let name =
                    |f: &PathBuf| f.strip_prefix(&self.app).unwrap_or(f).display().to_string();
                Answered::Texts(self.at.files.iter().map(name).collect())
            }
            Question::SetToken { name, value } => {
                return self.edit.ok_or(Verdict::AppRefused)?(self, name, value)
            }
        })
    }
    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        self.deliver_recorded(capability, reply, |_| {})
            .unwrap_or_else(|refused| self.record_delivery(capability.ticket, refused, None))
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.released_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        std::mem::take(&mut self.at.cancelled)
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        if let Err(blocked) = self.drain_posted($input) {
            return blocked;
        }
        if !host::valid(viewport) {
            return Verdict::AppRefused;
        }
        self.interim().apply_resize(viewport)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.interim().acknowledge_dialog_scene(
            Publisher::Ordinary, shown, dialog_presentation::DialogReceipt::Silent,
        ).map_or_else(|verdict| verdict, |_| Verdict::Accepted)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.interim().refuse_scene_revision(shown, Publisher::Ordinary)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.interim().take_scene_revision(Publisher::Ordinary)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        if self.plan.router.is_none() && url == "/" && self.runner.is_some() {
            return Ok(self.at.url.clone());
        }
        let canonical = match self.canonical {
            Some(url_entry) => url_entry(&self.plan, Some(url))?,
            None if url == "/" => url.into(),
            None => {
                return Err(Refusal {
                    reason: Reason::UnknownRoute,
                    detail: url.into(),
                    fix: "open / for a plan without routes",
                })
            }
        };
        let url = canonical.as_str();
        let mut refused = None;
        let verdict = self.turn(Cause::Open(url.into()), |me| match me.runner.as_mut() {
            Some(runner) => committed(&mut me.at.refusal, runner.host_go(url)),
            None => {
                let booted = me.boot_with_lent_clock(|me| {
                    #[cfg(exact_canvas_draw)]
                    return me.boot_runner(url);
                    #[cfg(not(exact_canvas_draw))]
                    let kernel = Kernel::new((me.measure)());
                    #[cfg(all(not(exact_canvas_draw), exact_native))]
                    let kernel = me.boot_with_insets(kernel);
                    // Fresh boot keeps deadline restoration out of this link.
                    #[cfg(not(exact_canvas_draw))]
                    Runner::boot_fresh_with_delivery_linked(
                        me.runner_links(),
                        me.plan.clone(),
                        Answering::fresh(),
                        kernel,
                        vec![],
                        Default::default(),
                        exact_runner::Viewport::sized(
                            me.viewport.width as f64,
                            me.viewport.height as f64,
                        ),
                        url,
                    )
                });
                // A session whose first tree is refused does not open, and says why.
                if let Err(e) = &booted {
                    me.at.refusal = Some(format!("{e:?}"));
                    refused.clone_from(&me.at.refusal);
                }
                me.runner = booted
                    .map(|mut runner| {
                        if me.at.row_reuse {
                            runner.set_row_reuse(true);
                        }
                        me.at.renewed_epoch = runner.kernel().epoch();
                        runner.observing_assignments()
                    })
                    .ok();
                #[cfg(all(test, exact_native))]
                me.seed_late_check();
                #[cfg(exact_native)]
                if let (Some(carrier), Some(runner)) = (&me.dialogs, &mut me.runner) {
                    if carrier.publication().commands_selected() {
                        (carrier.hooks().enable)(runner);
                    }
                }
                if me.runner.is_some() && me.plan.router.is_none() {
                    me.at.url = "/".into();
                }
                me.runner
                    .as_ref()
                    .map_or(Verdict::CommitRefused, |_| Verdict::Accepted)
            }
        });
        match verdict {
            Verdict::Accepted => Ok(self.at.url.clone()),
            v => Err(Refusal {
                reason: Reason::Table,
                detail: refused.map_or(format!("{v:?}"), |why| format!("{v:?}: {why}")),
                fix: v.fix(),
            }),
        }
    }
    fn url(&self) -> String {
        self.at.url.clone()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.posted_turns(from)
    }
    fn next_turn_index(&self) -> u64 {
        Interim::next_turn_index(self)
    }
    fn forget_turns(&mut self, before: u64) {
        self.forget_records(before);
    }
    $($journal!($input);)?
} };
}
engine!(Interim::input_event; impl Engine for Interim);
engine!(Interim::input_event, clock_journal; impl<S: Answering> Engine for Calling<S>);
engine!(Interim::input_event, clock_journal; impl<const CLOCK: bool, const SHOWN: bool> Engine for Interim<CapturedInputs<CLOCK, SHOWN>> where CapturedInputs<CLOCK, SHOWN>: Answering);
#[cfg(exact_native)]
mod viewport;

engine!(Selected::<INPUTS>::dispatch_input; impl<const INPUTS: bool> Engine for Selected<INPUTS>);

mod image_access;
mod observe;

mod development;

#[cfg(test)]
#[path = "../tests/completions/identity.rs"]
mod completion_identity;

mod dialog_commands;
mod dialog_presentation;
#[cfg(exact_native)]
mod native;
pub use dialog_commands::{back_guards_required, dialog_commands_required};
#[doc(hidden)]
pub use dialog_presentation::CompanionDialogs;
#[cfg(exact_native)]
#[doc(hidden)]
pub use dialog_presentation::{DialogDelta, DialogScene};
// The copied runner reads eagerly without tracking dependencies. The checked router supplies
// the canonical URL its commit was admitted with. Committed results retain the refusal cause.
// Both engines share the dispatch body; observations resolve to their input before dispatch.

#[cfg(exact_vectors)]
mod vector_access;

#[cfg(exact_native)]
mod presented_stack;

mod calling_host;

#[cfg(any(test, exact_app_calls))]
extern crate self as exact_engine_interim;
#[cfg(any(test, exact_app_calls))]
#[cfg_attr(not(exact_app_calls), allow(dead_code))]
#[path = "../../calls/src/source.rs"]
mod app_sources_catalogue;
#[cfg(exact_app_calls)]
pub use app_sources_catalogue::{captured::CapturedAppSources, AppSources};

mod ticket_history;
pub use ticket_history::TicketHistory;

#[cfg(exact_canvas_draw)]
mod drawing;
#[cfg(exact_canvas_draw)]
pub use drawing::{requires_draws, Drawing, DrawingCapability};

#[cfg(exact_native)]
mod input_slots;
#[cfg(exact_native)]
#[doc(hidden)]
pub use input_slots::KeyBound;
mod replies;
mod shown_input;
pub use input::{CapturedInputs, CapturesShown};
#[doc(hidden)]
pub use input::{ClockAndShown, ClockArm, ClockRecord, ClockStorage, Clockless};
#[cfg(exact_native)]
#[doc(hidden)]
pub use input_slots::field_completion::DisplayedNode;
#[cfg(exact_native)]
#[doc(hidden)]
pub use shown_input::CompanionInput;
#[doc(hidden)]
pub use shown_input::ShownQueue;

pub use build::never_wakes;
#[cfg(all(test, exact_native))]
mod cover_tests;
#[cfg(all(test, exact_native))]
mod native_tests;
#[cfg(test)]
mod wake_tests;

#[cfg(all(test, any(debug_assertions, exact_slot_tests)))]
mod slot_tests;
mod slots;

mod field_edit_queue;

impl<S: Answering> Interim<S> {
    /// Retire presentation effects reconstructed from historical input.
    #[doc(hidden)]
    pub fn finish_journal_replay(&mut self) -> bool {
        let Some(carrier) = &self.dialogs else {
            return false;
        };
        (carrier.hooks().discard)(self);
        true
    }
}

mod agenda;
#[cfg(test)]
mod posted_sequence_tests;

mod typed_input;

mod lifecycle;
pub use lifecycle::Lifecycle;
#[doc(hidden)]
pub use lifecycle::{LifecycleCore, LifecycleDialogs, LifecyclePublisher};

#[cfg(test)]
mod row_pairs_tests;
mod selected;

mod kept;
pub use kept::KeptDeclared;
