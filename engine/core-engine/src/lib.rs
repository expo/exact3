//! Format-6 Contract sessions at the engine boundary.
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;

#[cfg(not(exact_core_no_std))]
pub mod app;
#[cfg(not(exact_core_no_std))]
pub use app::{ExactApp, NavSnapshot, WindowWaker, NAV_SNAPSHOT_SCHEMA};
mod border;
mod carried;
#[cfg(not(exact_core_no_std))]
mod clock_arm;
mod covered;
mod data;
pub use data::{Capability, DataPath};
#[cfg(all(
    feature = "development",
    not(exact_core_no_std),
    not(exact_core_product)
))]
mod canonical;
#[cfg(all(
    feature = "development",
    not(exact_core_no_std),
    not(exact_core_product)
))]
pub use canonical::{CanonicalCore, CanonicalCoreOptions};
#[cfg(all(
    feature = "development",
    not(exact_core_no_std),
    not(exact_core_product)
))]
mod development;
#[cfg(all(exact_native, not(exact_core_no_std)))]
mod dialogs;
#[cfg(not(exact_core_no_std))]
pub use clock_arm::PostedInputs;
#[cfg(all(
    feature = "development",
    not(exact_core_no_std),
    not(exact_core_product)
))]
pub use development::{
    Compiled, Declaration, Detail, Exclusion, Place, SelectionMount, SnapshotSource,
};
#[cfg(not(exact_core_no_std))]
pub use exact_core_plan::{
    app_sources, back_guards_required, dialog_commands_required, has_app_sources, never_wakes,
    ActionHook,
};
pub use exact_engine_api::DEFAULT_VIEWPORT;
#[cfg(all(exact_canvas_draw, feature = "canvas-draw", not(exact_core_no_std)))]
mod draw_records;
#[cfg(all(exact_canvas_draw, feature = "canvas-draw", not(exact_core_no_std)))]
mod draw_resources;
#[cfg(all(exact_canvas_draw, feature = "canvas-draw", not(exact_core_no_std)))]
mod drawing;
#[cfg(all(exact_canvas_draw, feature = "canvas-draw", not(exact_core_no_std)))]
pub use drawing::{requires_draws, CoreDrawing, DrawingCapability};
#[cfg(feature = "ibex-carrier")]
pub mod ibex_carrier;
#[cfg(not(exact_core_no_std))]
mod image_sizes;
#[cfg(not(exact_core_no_std))]
pub use image_sizes::{ImageNodeRow, VectorNodeRow};
mod input;
mod journal;
#[cfg(not(exact_core_no_std))]
mod lifecycle;
#[cfg(not(exact_core_no_std))]
pub use lifecycle::{CoreLifecycle, Lifecycle, LifecycleDialogs, LifecyclePublisher};
#[cfg(exact_native)]
mod native;
#[cfg(not(exact_core_no_std))]
mod origin_hooks;
mod publication;
#[cfg(not(exact_native))]
mod publisher;
mod refusal;
#[cfg(exact_native)]
mod reorder;
#[cfg_attr(exact_core_no_std, path = "stacking_absent.rs")]
mod stacking;
#[cfg(not(exact_core_no_std))]
mod uses;
mod viewport;
pub use refusal::ActionRefusal;
use viewport::{after, layout_refusal, release_room, sample};
mod routing;
pub use routing::checked as session_routes;
#[cfg(not(exact_core_no_std))]
mod sites;
#[cfg(not(exact_core_no_std))]
mod submit;
#[cfg(not(exact_core_no_std))]
mod terminal_companion;
#[cfg(not(exact_core_no_std))]
pub use terminal_companion::{TerminalCompanion, TerminalNodeMeta, TerminalSurfaceSample};

use alloc::collections::VecDeque;
use exact_core::layout_seam::{Constraints, LayoutRefusalKey, LayoutRetirement, SessionInputs};
use exact_core::style_ir::BodyFont;
use exact_core::{CoreFault, CoreVerdict, RefusalCause};
use exact_core_plan::{Admitted, IntoPlan, Links, Session};
use exact_engine_api::*;
use exact_location::Reason;
use exact_plan::Plan;
#[cfg(exact_native)]
use exact_scene::Producer;
use exact_scene::{Kind, Target};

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
    #[cfg(not(exact_core_no_std))]
    captured: bool,
    #[cfg(not(exact_core_no_std))]
    wake: Option<(ArmedDeadline, f64)>,
    #[cfg(not(exact_core_no_std))]
    arrival: Option<Arrival>,
    #[cfg(not(exact_core_no_std))]
    order: clock_arm::PostedOrder,
}

/// `DATA` is the product's source selection, fixed at compile time: a product without
/// sources instantiates no source, fetch or reply code through any entry. `EDITS` is
/// whether the plan can create, remove or move a node after boot or change its route (it
/// has a region or a router, [`edits`]): a product without links no structural revision
/// builder and no index of keyed rows, and publishes rows updated in place alone from the
/// delta. `ROUTES` is whether the plan declares a router ([`routes`]): a product without
/// links no route code, whatever regions it has.
pub struct CoreEngine<
    const DATA: bool = true,
    const EDITS: bool = true,
    const ROUTES: bool = true,
    const SELECT: u32 = { u32::MAX },
> {
    /// Shared with the session and the sites: the engine borrows nothing from its caller.
    plan: exact_core_plan::PlanRef,
    #[cfg(not(exact_core_no_std))]
    origin: Option<uses::PlanOrigin>,
    viewport: Constraints,
    dual_screen: bool,
    hinge: Option<exact_route::HingeRect>,
    rooted: bool,
    webpage_origin: Option<String>,
    window_intents: Vec<WindowIntent>,
    surface_messages: Vec<SurfaceMessage>,
    #[cfg(not(exact_core_no_std))]
    app: Option<alloc::sync::Arc<app::ExactApp>>,
    #[cfg(not(exact_core_no_std))]
    seen_auth_epoch: u64,
    #[cfg(not(exact_core_no_std))]
    is_primary_window: bool,
    viewport_points: Option<[f32; 2]>,
    insets: [i32; 4],
    host_facts: Option<Box<exact_core_plan::host_facts::HostFacts>>,
    /// The host's body font, which the session's roots are styled at.
    body: BodyFont,
    links: Links,
    /// The plan as construction admitted it under `links`, which open boots.
    admitted: Admitted<DATA, SELECT>,
    measure: exact_core::layout_seam::MeasurePoints,
    #[cfg(exact_tier2_text)]
    layout_driver_override:
        Option<Box<dyn FnMut() -> Box<dyn exact_core::layout_seam::LayoutDriver>>>,
    #[cfg(exact_tier2_text)]
    tier2_host_handle: Option<Box<dyn core::any::Any>>,
    /// The kernel text-style table column the host selected.
    column: usize,
    session: Option<Session<DATA, SELECT>>,
    /// The release queue of a session a launch booted and the routes table refused.
    closed: Option<LayoutRetirement>,
    url: String,
    queue: VecDeque<QueuedInput>,
    #[cfg(not(exact_core_no_std))]
    receiver: submit::Receiver,
    #[cfg(not(exact_core_no_std))]
    development_sites: Option<sites::DevelopmentSites>,
    #[cfg(all(
        feature = "development",
        not(exact_core_no_std),
        not(exact_core_product)
    ))]
    dev: Option<Box<development::DevState>>,
    /// The turns kept, oldest first; `forgotten` turns before them are dropped.
    turns: Vec<Turn>,
    forgotten: u64,
    /// Diagnostics by recorded turn index, in commit order.
    refused: Vec<(u64, refusal::Reason)>,
    /// The solver's refusal of the last resize, if one refused it.
    resize_refused: Option<LayoutRefusalKey>,
    clock: Option<Box<dyn FnMut() -> f64>>,
    boot_clock: f64,
    #[cfg(not(exact_core_no_std))]
    clock_arm: clock_arm::ClockArm,
    scene: Scene,
    reply_epoch: Option<reply_authority::ReplyEpoch>,
    generation: u32,
    sites: publication::Sites<SELECT>,
    numbers: exact_core::scene_names::NodeNumbers,
    last: Option<publication::Projection>,
    entries: routing::Entries,
    covered: covered::Covered,
    #[cfg(exact_native)]
    covered_headers: alloc::collections::BTreeSet<exact_core::SlotId>,
    publication: exact_core::HostPublication,
    /// The entries of the scene the producer holds as acknowledged and of the one in
    /// flight, for the development counters.
    #[cfg(exact_native)]
    held: (u64, u64),
    #[cfg(exact_native)]
    native_decision: exact_scene::NativeDecision,
    #[cfg(exact_native)]
    key_receiver_installed: bool,
    #[cfg(all(exact_native, not(exact_core_no_std)))]
    dialogs: dialogs::DialogState,
    #[cfg(not(exact_core_no_std))]
    image_intrinsics: alloc::collections::BTreeMap<(u32, u32), Option<(f32, f32)>>,
    #[cfg(not(exact_core_no_std))]
    platform_dark: bool,
    #[cfg(not(exact_core_no_std))]
    call_refusals: alloc::collections::BTreeMap<Ticket, String>,
    #[cfg(not(exact_core_no_std))]
    keep_finished: core::cell::Cell<bool>,
    #[cfg(not(exact_core_no_std))]
    settled_calls: core::cell::Cell<usize>,
    #[cfg(not(exact_core_no_std))]
    ticket_visits: core::cell::Cell<usize>,
    #[cfg(test)]
    seed: Seed,
    /// Where set, each revision built from a delta's rows is compared with the revision the
    /// whole projection's comparison builds for the same turn, and each difference kept.
    #[cfg(test)]
    check: Option<(usize, Vec<String>)>,
    /// The entries that coverage has been read from.
    #[cfg(all(test, not(exact_native)))]
    entries_read: core::cell::Cell<u64>,
    /// The route declarations that coverage has read.
    #[cfg(all(test, not(exact_native)))]
    declarations_read: core::cell::Cell<u64>,
    /// As `check`, of each scroll's coverage.
    #[cfg(test)]
    coverage: core::cell::RefCell<Option<(usize, Vec<String>)>>,
}

pub use data::SurfaceMessage;

/// What a host supplies at construction: its viewport, the styled text measurement the
/// platform engine also receives, and the kernel text-style column its platform shows.
pub struct HostInputs {
    pub viewport: Viewport,
    pub platform: Box<dyn exact_scene::text::StyledPlatform>,
    pub column: exact_core_plan::StyleColumn,
}

impl CoreEngine {
    /// A delivered plan gets its evaluator and launch roots from the dynamic reader.
    #[cfg(all(not(exact_core_no_std), not(exact_core_product)))]
    pub fn new(plan: impl IntoPlan, id: u64, host: HostInputs) -> Result<Self, String> {
        use exact_core_plan::{tabs, TABS};
        let plan = plan.into_plan();
        let links = exact_core_link::dynamic(host.column);
        // Whether it declares a tab is its routes' to say, once.
        let property_mask = links.property_mask & !TABS | tabs(&plan);
        let links = Links {
            property_mask,
            ..links
        };
        Self::selected(plan, id, host, links)
    }

    /// A built plan uses the evaluator and launch roots generated for it.
    pub fn selected(
        plan: impl IntoPlan,
        id: u64,
        host: HostInputs,
        links: Links,
    ) -> Result<Self, String> {
        Self::product(plan, id, host, links)
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Take the release queue of the open layout session when the product closes,
    /// after that of a launch the routes table refused.
    pub fn take_layout_retirement(&mut self) -> Option<LayoutRetirement> {
        let open = self
            .session
            .as_mut()
            .and_then(Session::take_layout_retirement);
        after(self.closed.take(), open)
    }

    /// A product built with its generated links; `DATA` is whether they select sources.
    pub fn product(
        plan: impl IntoPlan,
        id: u64,
        host: HostInputs,
        links: Links,
    ) -> Result<Self, String> {
        let shared = plan.into_plan();
        let plan = &*shared;
        let links = Links {
            style_column: Some(host.column),
            ..links
        };
        let column = exact_core_plan::vocab::column_index(host.column);
        // A product without a router (`ROUTES` false) links no location check either.
        let routes = if ROUTES {
            links.routes.map(routing::checked)
        } else {
            None
        };
        let links = Links { routes, ..links };
        let admitted = Admitted::<DATA, SELECT>::new(shared.clone(), links)?;
        let used = admitted.used();
        // The location table refuses a routes table it cannot open, as the current engine's
        // constructor does; a product without a router links neither.
        if links.routes.is_some() && plan.router.is_some() {
            exact_engine_host::canonical_url(plan, None).map_err(|e| e.to_string())?;
        }
        // Each construction has its own document generation, so no receipt, observation or
        // wrapped input another construction issued is admitted here.
        let mut epoch = reply_authority::ReplyEpoch::default();
        let generation = epoch.construction(id).stamp.scene_generation()?;
        let scene = Scene::new(id, generation)?;
        // Only a plan that can create, remove or move a node, or change its route, leaves
        // several deltas of nodes behind the shown snapshot: only its product links the fold.
        #[cfg(not(exact_native))]
        let scene = match EDITS || ROUTES {
            true => scene.fold_behind(),
            false => scene,
        };
        let choices = SELECT & links.property_mask;
        if ROUTES && choices & exact_core_plan::TABS == 0 && exact_core_plan::tabs(plan) != 0 {
            return Err("routes.tab: regenerate the product links with its tabs".into());
        }
        let sample = sample(host.viewport)
            .map_err(LayoutRefusalKey::key)?
            .ok_or("use a representable viewport and body font")?;
        Ok(Self {
            plan: shared.clone(),
            #[cfg(not(exact_core_no_std))]
            origin: None,
            #[cfg(not(exact_core_no_std))]
            receiver: submit::Receiver::new(epoch.clone()),
            #[cfg(not(exact_core_no_std))]
            development_sites: None,
            #[cfg(all(
                feature = "development",
                not(exact_core_no_std),
                not(exact_core_product)
            ))]
            dev: None,
            reply_epoch: (DATA && exact_core_plan::uses_data(plan, used)).then_some(epoch),
            viewport_points: (DATA && used.contains_key("resource.exactViewport"))
                .then_some([host.viewport.width, host.viewport.height]),
            viewport: sample.0,
            dual_screen: false,
            hinge: None,
            rooted: false,
            webpage_origin: None,
            window_intents: Vec::new(),
            surface_messages: Vec::new(),
            #[cfg(not(exact_core_no_std))]
            app: None,
            #[cfg(not(exact_core_no_std))]
            seen_auth_epoch: 0,
            #[cfg(not(exact_core_no_std))]
            is_primary_window: true,
            insets: [0; 4],
            host_facts: None,
            body: sample.1,
            links,
            measure: viewport::measure_points(host.platform),
            #[cfg(exact_tier2_text)]
            layout_driver_override: None,
            #[cfg(exact_tier2_text)]
            tier2_host_handle: None,
            column,
            session: None,
            closed: None,
            url: String::new(),
            queue: VecDeque::new(),
            turns: Vec::new(),
            forgotten: 0,
            refused: Vec::new(),
            resize_refused: None,
            clock: None,
            boot_clock: 0.,
            #[cfg(not(exact_core_no_std))]
            clock_arm: clock_arm::ClockArm::default(),
            scene,
            generation,
            sites: publication::Sites::new(shared.clone(), used, links)?,
            admitted,
            numbers: Default::default(),
            last: None,
            entries: Default::default(),
            covered: Default::default(),
            #[cfg(exact_native)]
            covered_headers: Default::default(),
            publication: Default::default(),
            #[cfg(exact_native)]
            held: (0, 0),
            #[cfg(exact_native)]
            native_decision: exact_scene::NativeDecision::default(),
            #[cfg(exact_native)]
            key_receiver_installed: false,
            #[cfg(all(exact_native, not(exact_core_no_std)))]
            dialogs: dialogs::DialogState::default(),
            #[cfg(not(exact_core_no_std))]
            image_intrinsics: Default::default(),
            #[cfg(not(exact_core_no_std))]
            platform_dark: false,
            #[cfg(not(exact_core_no_std))]
            call_refusals: Default::default(),
            #[cfg(not(exact_core_no_std))]
            keep_finished: Default::default(),
            #[cfg(not(exact_core_no_std))]
            settled_calls: Default::default(),
            #[cfg(not(exact_core_no_std))]
            ticket_visits: Default::default(),
            #[cfg(test)]
            seed: Seed::None,
            #[cfg(test)]
            check: None,
            #[cfg(all(test, not(exact_native)))]
            entries_read: Default::default(),
            #[cfg(all(test, not(exact_native)))]
            declarations_read: Default::default(),
            #[cfg(test)]
            coverage: Default::default(),
        })
    }

    /// Install a per-session Tier-2 layout driver factory and opaque host handle
    /// (for example the session's font catalogue) used when opening this engine.
    #[cfg(exact_tier2_text)]
    pub fn set_tier2_layout_factory(
        &mut self,
        factory: Box<dyn FnMut() -> Box<dyn exact_core::layout_seam::LayoutDriver>>,
        host_handle: Box<dyn core::any::Any>,
    ) {
        self.layout_driver_override = Some(factory);
        self.tier2_host_handle = Some(host_handle);
    }

    /// Borrow the session-local Tier-2 host handle installed by the platform adapter.
    #[cfg(exact_tier2_text)]
    pub fn tier2_host_handle(&self) -> Option<&dyn core::any::Any> {
        self.tier2_host_handle.as_deref()
    }

    /// Boot under `styles`, admitted with them as a product built with them is.
    #[cfg(test)]
    fn restyle(&mut self, styles: &'static exact_core_plan::StyleUnit) {
        self.links.styles = Some(styles);
        self.admitted = Admitted::new(self.plan.clone(), self.links).expect("the plan is admitted");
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
        #[cfg(not(exact_core_no_std))]
        {
            self.push_input(
                event,
                secure,
                _captured,
                None,
                clock_arm::PostedOrder::Arrival,
            )
        }
        #[cfg(exact_core_no_std)]
        {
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
            });
            Verdict::Queued
        }
    }

    /// Configure whether initial `open()` boots via `Router::launch_rooted` (secondary
    /// windows without parent or sibling tab history, `LLP 1212.003` D1).
    pub fn set_rooted(&mut self, rooted: bool) {
        self.rooted = rooted;
    }

    /// Boot a secondary window rooted solely at `url` via `Router::launch_rooted`
    /// (`LLP 1212.003` D1).
    pub fn open_rooted(&mut self, url: &str) -> Result<String, Refusal> {
        self.rooted = true;
        self.open(url)
    }

    /// Enable dynamic `Entry.backGuarded` computation on route entries (LLP 1212 D3).
    pub fn select_back_guards(&mut self) -> Result<(), String> {
        self.sites.back_guards = true;
        Ok(())
    }

    /// Preserve portable symbol roles and `app.forma` `icon|...` tokens in `ImageSource.kind = 2`
    /// for path-drawing hosts instead of collapsing to Apple SF Symbol names (`LLP 1224.000` D2).
    pub fn set_portable_symbols(&mut self, enabled: bool) {
        #[cfg(exact_canvas_images)]
        {
            self.sites.portable_symbols = enabled;
        }
        #[cfg(not(exact_canvas_images))]
        {
            let _ = enabled;
        }
    }

    /// The refusal of the last resize, by the solver's name and with its fix, if it was
    /// refused so: as `open` refuses the same layout at boot.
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
            refusal::Reason::Named(_) | refusal::Reason::Message(_) => None,
        }
    }

    /// The index the next recorded turn takes.
    fn recorded(&self) -> u64 {
        self.forgotten + self.turns.len() as u64
    }

    fn record(&mut self, cause: Cause, verdict: Verdict, writes: Vec<Write>) {
        self.record_with_arrival(cause, verdict, writes, None);
    }

    fn record_with_arrival(
        &mut self,
        cause: Cause,
        verdict: Verdict,
        writes: Vec<Write>,
        arrival: Option<Arrival>,
    ) {
        let effects = self.work_events();
        let index = self.recorded();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let write_count = writes.len();
        journal::record_with_arrival(
            &mut self.turns,
            index,
            &self.url,
            cause,
            verdict,
            writes,
            effects,
            arrival,
        );
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.record_dev_detail(index, None, None, write_count);
        #[cfg(not(exact_core_no_std))]
        if matches!(verdict, Verdict::Accepted | Verdict::CommitRefused) {
            self.clock_arm.commit_arrival(arrival);
            self.retire_clock_arm();
        }
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> Engine
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    type Capability = Capability;

    fn info(capability: &Capability) -> CapabilityInfo {
        capability.info()
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.sync_auth_fence();
        #[cfg(not(exact_core_no_std))]
        {
            let is_shown = matches!(&event, Event::Shown { .. });
            #[cfg(exact_native)]
            let is_shown = is_shown || matches!(&event, Event::Native { .. });
            if self.receiver.captured && is_shown {
                return Verdict::WrongSession;
            }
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
        #[cfg(not(exact_core_no_std))]
        if self.refuses_raw_clock(&event) {
            return Verdict::AppRefused;
        }
        if let Some(refused) = self.refused_at_posting(&event) {
            return refused;
        }
        self.enqueue(event, false, false)
    }

    #[cfg(not(exact_core_no_std))]
    fn post_worker(&mut self, event: Event, arrival: Option<Arrival>) -> Result<Verdict, Event> {
        self.post_worker_input(event, arrival)
    }

    fn run(&mut self) -> Verdict {
        self.sync_auth_fence();
        #[cfg_attr(exact_core_no_std, allow(unused_mut))]
        let Some(mut queued) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
        #[cfg(not(exact_core_no_std))]
        if let Some((arm, end)) = queued.wake {
            return self.fire_deadline(arm, end);
        }
        #[cfg(not(exact_core_no_std))]
        let mut event = match self.admit_shown_input(queued.event, queued.captured) {
            Ok(event) => event,
            Err(verdict) => return verdict,
        };
        #[cfg(exact_core_no_std)]
        let mut event = queued.event;
        if self.session.is_none() && matches!(event, Event::Clock { .. }) {
            return Verdict::Ended;
        }
        #[cfg(not(exact_core_no_std))]
        let due_verdict = if queued.arrival.is_some() {
            self.settle_timed_arrival(&mut queued.arrival, queued.order)
        } else {
            Verdict::Accepted
        };
        #[cfg(exact_core_no_std)]
        let due_verdict = Verdict::Accepted;
        if DATA || const { SELECT & exact_core_plan::TIMERS != 0 } {
            if let Some(arrival) = queued.arrival_ms {
                self.live_due(arrival);
            }
            if let Event::Clock { by_ms } = event {
                if let Some(verdict) = self.clock_due(by_ms) {
                    #[cfg(not(exact_core_no_std))]
                    self.finish_timed_arrival(false);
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
                _ => {
                    #[cfg(not(exact_core_no_std))]
                    self.finish_timed_arrival(false);
                    return Verdict::Dropped;
                }
            };
            let target = exact_scene::Target::new(*revision, node, *generation);
            if self
                .displayed(target, exact_scene::Snapshot::accepts_target)
                .is_none()
            {
                #[cfg(not(exact_core_no_std))]
                self.finish_timed_arrival(false);
                return Verdict::Dropped;
            }
            input.as_mut()
        } else {
            &mut event
        };
        let secure = queued.secure || self.secure(input);
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let dev_aimed = self.dev_aim_input(input);
        let mut writes = Vec::new();
        let verdict = self.dispatch(input, &mut writes);
        #[cfg(not(exact_core_no_std))]
        self.finish_timed_arrival(verdict == Verdict::Accepted);
        if secure {
            input::mask(&mut event, &mut writes);
        }
        #[cfg(not(exact_core_no_std))]
        let arrival = queued.arrival;
        #[cfg(exact_core_no_std)]
        let arrival = None;
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let turn_index = self.recorded();
        self.record_with_arrival(Cause::Event(event), verdict, writes, arrival);
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        if let Some((target, handler, old)) = dev_aimed {
            self.patch_dev_detail(turn_index, target, handler, old, secure);
        }
        if due_verdict != Verdict::Accepted {
            due_verdict
        } else {
            verdict
        }
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.drain();
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        match question {
            Question::Find { test_id } => session
                .target(&test_id)
                .map(|id| session.reader().number(id).ok_or(Verdict::AppRefused))
                .transpose()
                .map(Answered::Node),
            Question::Text { node } => self.texts(node).map(Answered::Texts),
            #[cfg(not(exact_core_no_std))]
            Question::Sources => {
                #[cfg(all(feature = "development", not(exact_core_product)))]
                if self.dev.is_some() {
                    return Ok(Answered::Texts(self.dev_sources()));
                }
                Ok(Answered::Texts(
                    self.development_sites
                        .as_ref()
                        .map_or_else(Vec::new, sites::DevelopmentSites::sources),
                ))
            }
            #[cfg(exact_core_no_std)]
            Question::Sources => Ok(Answered::Texts(Vec::new())),
            #[cfg(not(exact_core_no_std))]
            Question::Site { node } => {
                #[cfg(all(feature = "development", not(exact_core_product)))]
                if self.dev.is_some() {
                    return self
                        .dev_site(node)
                        .map(Answered::Site)
                        .ok_or(Verdict::AppRefused);
                }
                let id = self
                    .numbers
                    .resolve(&session.reader(), node)
                    .ok_or(Verdict::AppRefused)?;
                let (_, site) = self
                    .sites
                    .site(session.core(), id)
                    .ok_or(Verdict::AppRefused)?;
                let decl = self
                    .origin
                    .as_ref()
                    .map_or(site.declaration, |o| o.node(site.declaration).0 .0);
                self.development_sites
                    .as_mut()
                    .and_then(|sites| sites.node_site(decl))
                    .map(Answered::Site)
                    .ok_or(Verdict::AppRefused)
            }
            #[cfg(exact_core_no_std)]
            Question::Site { .. } => Err(Verdict::AppRefused),
            #[cfg(all(
                feature = "development",
                not(exact_core_no_std),
                not(exact_core_product)
            ))]
            Question::SetToken { name, value } => self.edit_design_token(name, value),
            #[cfg(not(all(
                feature = "development",
                not(exact_core_no_std),
                not(exact_core_product)
            )))]
            Question::SetToken { .. } => Err(Verdict::AppRefused),
        }
    }

    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        self.sync_auth_fence();
        self.deliver_reply(capability, reply)
    }

    #[cfg(not(exact_core_no_std))]
    fn replay_delivery(
        &mut self,
        capability: &Capability,
        reply: Reply,
        arrival: Option<Arrival>,
    ) -> Verdict {
        self.sync_auth_fence();
        self.replay_delivered(capability, reply, arrival)
    }

    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.released_http()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.cancelled_work()
    }

    /// Queued input runs first; a refused sample then leaves the viewport and publication.
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        let result = self.resize_viewport::<false>(viewport, None);
        if result == Verdict::Idle {
            Verdict::Accepted
        } else {
            result
        }
    }

    #[cfg(not(exact_core_no_std))]
    fn resize_recorded(&mut self, vp: Viewport, at: Option<Arrival>) -> (Verdict, Option<Arrival>) {
        self.resize_recorded_viewport(vp, at)
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.settle(shown, true)
    }

    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.settle(shown, false)
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        let dialog_ready = self.has_pending_dialog_commands() && !self.publication.in_flight();
        #[cfg(not(all(exact_native, not(exact_core_no_std))))]
        let dialog_ready = false;
        let Some(session) = &mut self.session else {
            return Ok(None);
        };
        if !self.publication.ready(session.core()) && !dialog_ready {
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
        return self.walk_native(true);
        #[cfg(not(exact_native))]
        {
            let next = self.delta(true)?;
            let revision = next.as_ref().map(|r| r.header.revision);
            let session = self.session.as_mut().expect("a booted session");
            session
                .taken(&mut self.publication, revision)
                .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
            if ROUTES {
                self.covered.forget();
            }
            // The delta frozen above released its records. Only a plan that mounts rows
            // after boot publishes a revision of many: its product gives back here, in a
            // take whose work is the revision's size, what that revision grew their pools
            // to, and acknowledging stays constant work.
            if EDITS && revision.is_some() {
                session.release_records();
            }
            Ok(next)
        }
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        // Boot refuses a router the product does not link (`ROUTES` false), so such a
        // product opens no route and links no route code.
        let routed = ROUTES && self.plan.router.is_some();
        let canonical = match (routed, url) {
            (true, _) => exact_engine_host::canonical_url(&self.plan, Some(url))?,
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
        inputs.insets = self.insets;
        #[cfg(exact_tier2_text)]
        if let Some(make) = self.layout_driver_override.as_mut() {
            inputs.driver_instance = Some(make());
        }
        let launch_rooted = (ROUTES && self.rooted).then_some(exact_core_plan::LAUNCH_ROOTED);
        let split_geom = routing::viewport_geometry(self.viewport, self.dual_screen, self.hinge);
        let opened = self.admitted.boot_with_options(
            inputs,
            self.viewport,
            &canonical,
            self.boot_clock,
            launch_rooted,
            split_geom,
            self.host_facts.as_deref().cloned(),
        );
        let mut session = opened.map_err(|detail| {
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
        let Some((canonical, entries)) = routing::projection::<DATA, ROUTES, SELECT>(
            &self.plan,
            &session,
            self.viewport,
            self.dual_screen,
            self.hinge,
        ) else {
            // The refused session's layout is the closing host's to release in steps.
            self.closed = after(self.closed.take(), session.take_layout_retirement());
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
        let writes = journal::initial_writes(&self.plan, &session);
        // A product without a router holds no entry, so it has none to replace.
        self.entries = entries;
        if ROUTES {
            self.covered.clear();
            #[cfg(exact_native)]
            self.covered_headers.clear();
        }
        self.session = Some(session);
        #[cfg(not(exact_core_no_std))]
        {
            self.image_intrinsics.clear();
            self.call_refusals.clear();
            self.settled_calls.set(0);
        }
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.sync_dialog_open();
        #[cfg(not(exact_core_no_std))]
        self.install_before_open_clock();
        self.url = canonical.clone();
        self.sync_window_target();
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
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.forget_dev_details(forgotten);
        release_room(&mut self.turns);
        release_room(&mut self.refused);
        if let Some(session) = &mut self.session {
            session.forget_outcomes();
        }
    }

    fn retire_step(&mut self) -> bool {
        if self.session.is_some() {
            let retired = self.take_layout_retirement();
            self.session = None;
            self.closed = retired;
        }
        if let Some(queue) = self.closed.as_mut() {
            if !queue() {
                return false;
            }
            self.closed = None;
        }
        true
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> Deadlines
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn live_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        #[cfg(not(exact_core_no_std))]
        {
            return self.lend_clock(clock);
        }
        #[cfg(exact_core_no_std)]
        {
            if self.session.is_none() {
                return Verdict::Ended;
            }
            self.clock = Some(clock);
            Verdict::Accepted
        }
    }

    fn deadline(&self) -> Option<Deadline> {
        self.issued_deadline()
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        #[cfg(not(exact_core_no_std))]
        {
            return self.capture_arm();
        }
        #[cfg(exact_core_no_std)]
        None
    }

    /// Mutation deadlines resume through a posted clock interval or armed deadline wake.
    fn post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        #[cfg(not(exact_core_no_std))]
        {
            return self.queue_deadline(arm, now_ms);
        }
        #[cfg(exact_core_no_std)]
        {
            let _ = (arm, now_ms);
            Verdict::AppRefused
        }
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Whether the pending delta alone can build the revision.
    fn delta_allowed(&self, allowed: bool) -> bool {
        #[cfg(test)]
        let allowed = allowed && self.seed != Seed::FullProjection;
        #[cfg(exact_native)]
        if self.sites.snap || self.sites.reorder {
            return false;
        }
        allowed && !self.publication.recovering()
    }

    /// A revision built from the pending delta's rows (in place or structurally, updating
    /// the kept native chrome and dialogs beside the projection), or from a whole projection
    /// where only a walk can publish it, then compared against the producer's tables.
    #[cfg(exact_native)]
    fn walk_native(&mut self, allowed: bool) -> Result<Option<Revision>, String> {
        let allowed = self.delta_allowed(allowed);
        let session = self.session.as_ref().expect("a booted session");
        // Number a staged copy: a refused publication leaves the host numbers.
        let mut numbers = self.numbers.clone();
        let core = &session.style_reader();
        let change = (allowed && self.last.is_some()).then(|| match EDITS {
            true => core.pending_change(),
            false => core
                .pending_updates()
                .map(|updated| exact_core::scene_delta::PendingChange {
                    updated,
                    ..Default::default()
                }),
        });
        let change = change.flatten();
        let keyed = |row: &exact_core::scene_delta::TextNode| {
            let held = numbers.held(row.id);
            let last = self.last.as_ref();
            publication::navigates(row)
                || held.is_some_and(|n| last.is_some_and(|l| l.keyed.holds(n)))
        };
        let structural = EDITS
            && change.as_ref().is_some_and(|c| {
                !(c.created.is_empty() && c.removed.is_empty() && c.parents.is_empty())
                    || self.publication.routed()
                    || (self.sites.back_guards
                        && !self.entries.rows.is_empty()
                        && c.updated.iter().any(|r| {
                            r.properties
                                .string(exact_core::scene_delta::StringProperty::Id)
                                .is_some()
                                || r.properties
                                    .string(exact_core::scene_delta::StringProperty::NavigationBack)
                                    .is_some()
                        }))
                    || c.updated.iter().any(keyed)
            });
        let stacking = match (&change, &self.last) {
            (Some(c), Some(last)) if structural => {
                self.sites.structure_keeps_stacking(core, last, c, &numbers)
            }
            _ => None,
        };
        let projection = match (change, &self.last, stacking) {
            (Some(change), Some(last), Some(fresh_stacking)) if structural => {
                let removed_slots = change.removed.clone();
                match self
                    .sites
                    .structure(core, &numbers, last, change, &self.entries.rows)?
                {
                    Some(built) => {
                        let mut next = last.clone();
                        core.table_work()
                            .count(|c| c.bytes_copied += publication::extent(&last.tables).1);
                        built.install(core, &mut numbers, &mut next, &self.entries.pushed)?;
                        self.sites.update_stacking_inputs(
                            &mut next,
                            &removed_slots,
                            fresh_stacking,
                        );
                        next
                    }
                    None => self
                        .sites
                        .project::<EDITS>(core, &self.entries, &mut numbers)?,
                }
            }
            (Some(change), Some(last), _)
                if !structural && self.sites.keeps_stacking(core, last, &change.updated) =>
            {
                let frame = |row: &_| core.host_frame(row);
                self.sites.update(
                    core,
                    &mut numbers,
                    last,
                    change.updated,
                    frame,
                    &self.entries,
                )?
            }
            _ => self
                .sites
                .project::<EDITS>(core, &self.entries, &mut numbers)?,
        };
        #[cfg(exact_native)]
        if SELECT & exact_core_plan::NATIVE_BAR != 0 && self.sites.navigation {
            let reader = session.reader();
            let next_covered: alloc::collections::BTreeSet<exact_core::SlotId> = projection
                .tables
                .sides
                .covered
                .keys()
                .filter_map(|&node| numbers.resolve(&reader, node as u32))
                .collect();
            if next_covered != self.covered_headers {
                let leaving: Vec<exact_core::SlotId> = self
                    .covered_headers
                    .difference(&next_covered)
                    .copied()
                    .collect();
                let entering: Vec<exact_core::SlotId> = next_covered
                    .difference(&self.covered_headers)
                    .copied()
                    .collect();
                self.covered_headers = next_covered;
                if let Some(session) = &mut self.session {
                    let _ = session.set_covered_headers(&leaving, &entering);
                }
                return self.walk_native(allowed);
            }
        }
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
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.resolve_dialog_commands(&numbers);
        let next = self.scene.walked(tables)?;
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        let next = match next {
            Some(rev) => Some(rev),
            None if self.has_resolved_dialog_commands() => self.scene.effect_revision().ok(),
            None => None,
        };
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.bind_dialog_revision(next.as_ref());
        self.numbers = numbers;
        self.last = Some(projection);
        let revision = next.as_ref().map(|r| r.header.revision);
        let session = self.session.as_mut().expect("a booted session");
        session
            .taken(&mut self.publication, revision)
            .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
        if ROUTES {
            self.covered.forget();
        }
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
                    || (self.sites.back_guards
                        && !self.entries.rows.is_empty()
                        && c.updated.iter().any(|r| {
                            r.properties
                                .string(exact_core::scene_delta::StringProperty::Id)
                                .is_some()
                                || r.properties
                                    .string(exact_core::scene_delta::StringProperty::NavigationBack)
                                    .is_some()
                        }))
                    || c.updated.iter().any(keyed)
            });
        let stacking = match (&change, &self.last) {
            (Some(c), Some(last)) if structural => {
                self.sites
                    .structure_keeps_stacking(core, last, c, &self.numbers)
            }
            _ => None,
        };
        let (change, last) = match (change, &self.last, stacking) {
            (Some(change), Some(last), Some(fresh_stacking)) if structural => {
                let removed_slots = change.removed.clone();
                let rows = &self.entries.rows;
                let built = (self.sites).structure(core, &self.numbers, last, change, rows)?;
                (
                    None,
                    built.map(|b| (b, last, removed_slots, fresh_stacking)),
                )
            }
            (change, _, _) => (change, None),
        };
        if let Some((mut built, last, removed_slots, fresh_stacking)) = last {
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
                self.sites
                    .update_stacking_inputs(last, &removed_slots, fresh_stacking);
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
                    rows: core::mem::take(&mut staged.rows),
                    removals: core::mem::take(&mut staged.removals),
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
mod seed_tests;
#[cfg(test)]
pub(crate) use seed_tests::Seed;
#[cfg(test)]
mod failure_tests;
#[cfg(test)]
mod initial_tests;
// The generated sequences seed the structural builder, which the native carrier lacks.
#[cfg(all(test, not(exact_native)))]
mod fuzz_tests;
#[cfg(test)]
mod kept_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(all(test, debug_assertions))]
mod work_tests;
