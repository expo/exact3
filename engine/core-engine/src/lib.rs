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

mod border;
mod carried;
mod covered;
mod data;
pub use data::{Capability, DataPath};
#[cfg(feature = "ibex-carrier")]
pub mod ibex_carrier;
mod input;
mod journal;
#[cfg(exact_native)]
mod native;
mod publication;
#[cfg(not(exact_native))]
mod publisher;
mod refusal;
#[cfg_attr(exact_core_no_std, path = "stacking_absent.rs")]
mod stacking;
mod viewport;
pub use refusal::ActionRefusal;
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
use alloc::rc::Rc;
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
    plan: Rc<Plan>,
    viewport: Constraints,
    viewport_points: Option<[f32; 2]>,
    insets: [i32; 4],
    /// The host's body font, which the session's roots are styled at.
    body: BodyFont,
    links: Links,
    /// The plan as construction admitted it under `links`, which open boots.
    admitted: Admitted<DATA, SELECT>,
    measure: exact_core::layout_seam::MeasurePoints,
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
    /// The turns kept, oldest first; `forgotten` turns before them are dropped.
    turns: Vec<Turn>,
    forgotten: u64,
    /// Diagnostics by recorded turn index, in commit order.
    refused: Vec<(u64, refusal::Reason)>,
    /// The solver's refusal of the last resize, if one refused it.
    resize_refused: Option<LayoutRefusalKey>,
    clock: Option<Box<dyn FnMut() -> f64>>,
    scene: Scene,
    reply_epoch: Option<reply_authority::ReplyEpoch>,
    generation: u32,
    sites: publication::Sites<SELECT>,
    numbers: exact_core::scene_names::NodeNumbers,
    last: Option<publication::Projection>,
    entries: routing::Entries,
    covered: covered::Covered,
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
    /// A scroll is judged by the presented scene while a change waits behind it.
    PresentedScroll,
    /// A scroll is judged by the visits of every tab in one order, and not by the selected
    /// tab's stack.
    FlatTabs,
    /// A plan with no tab reads its route declarations to learn that it has none.
    ScannedRoutes,
    /// A scroll against a waiting change projects the live scene though one was kept.
    RepeatedCoverage,
    /// A scroll reads nothing of the rows a waiting change moves.
    BlindCoverage,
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
    pub column: exact_core_plan::StyleColumn,
}

/// The run style of a measured text before its own rows: the kernel's initial run style,
/// written out because building it from the style rows links the whole row table.
#[cfg(not(exact_core_no_std))]
fn measure_style() -> exact_kernel::TextStyle {
    exact_kernel::TextStyle {
        font_size: 16.,
        font_weight: 400,
        font_style: Default::default(),
        font_stretch: 100.,
        font_variations: Default::default(),
        font_optical_sizing: Default::default(),
        font_family: 0,
        line_height: None,
        letter_spacing: 0.,
        font_variant_numeric: 0,
        font_variant_ligatures: 0,
        font_features: Default::default(),
        bold_text: false,
    }
}

/// The paragraph of a measured text before its own rows: the kernel's initial paragraph,
/// with `strut` as its strut.
#[cfg(not(exact_core_no_std))]
fn measure_paragraph(strut: exact_kernel::TextStyle) -> exact_kernel::text::Paragraph {
    exact_kernel::text::Paragraph {
        markup: Default::default(),
        strut,
        direction: Default::default(),
        text_align: exact_kernel::TextAlign::Left,
        line_clamp: 0,
        text_overflow: Default::default(),
        overflow_wrap: Default::default(),
        white_space: Default::default(),
        text_wrap_style: Default::default(),
        text_indent: 0.,
        hyphens: Default::default(),
        text_box_trim: Default::default(),
        text_box_edge: Default::default(),
    }
}

#[cfg(not(exact_core_no_std))]
fn field_white_space(field: bool, authored: exact_kernel::WhiteSpace) -> exact_kernel::WhiteSpace {
    if field && !authored.model().preserves() {
        exact_kernel::WhiteSpace::PreWrap
    } else {
        authored
    }
}

/// The kernel's request for one run of resolved text: the size, effective weight and line
/// height the core resolved, on the default style.
#[cfg(not(exact_core_no_std))]
fn measure_points(
    platform: Box<dyn exact_scene::text::StyledPlatform>,
) -> exact_core::layout_seam::MeasurePoints {
    use exact_kernel::{text::Paragraph, AxisOffer, TextMeasureRequest, TextRun, TextStyle};
    let base = measure_style();
    let plain = measure_paragraph(base);
    alloc::rc::Rc::new(move |r: &exact_core::layout_seam::TextRequest<'_>| {
        let style = TextStyle {
            font_size: r.size,
            font_weight: r.weight,
            font_style: exact_kernel::FontStyle::from_wire(r.face.slant).unwrap_or_default(),
            font_family: r.face.family,
            font_variant_numeric: r.face.numeric,
            line_height: r.leading,
            letter_spacing: f32::from_bits(r.typography.spacing),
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
                line_clamp: r.typography.clamp,
                text_overflow: if r.typography.overflow != 0 {
                    exact_kernel::TextOverflow::from_wire(r.typography.overflow).unwrap_or_default()
                } else if r.text_overflow == 1 {
                    exact_kernel::TextOverflow::Ellipsis
                } else {
                    plain.text_overflow
                },
                white_space: field_white_space(
                    r.field,
                    if r.typography.whitespace != 0 {
                        exact_kernel::WhiteSpace::from_wire(r.typography.whitespace)
                            .unwrap_or_default()
                    } else {
                        match r.white_space {
                            1 => exact_kernel::WhiteSpace::Nowrap,
                            2 => exact_kernel::WhiteSpace::Pre,
                            3 => exact_kernel::WhiteSpace::PreWrap,
                            4 => exact_kernel::WhiteSpace::PreLine,
                            _ => plain.white_space,
                        }
                    },
                ),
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

#[cfg(exact_core_no_std)]
fn measure_points(
    platform: Box<dyn exact_scene::text::StyledPlatform>,
) -> exact_core::layout_seam::MeasurePoints {
    use exact_scene::text::{AxisOffer, Measurement, ResolvedStyle, TextRun};
    alloc::rc::Rc::new(move |r: &exact_core::layout_seam::TextRequest<'_>| {
        let runs = [TextRun::new(r.text, ResolvedStyle { font_size: r.size })];
        let m = platform.measure(&Measurement {
            runs: &runs,
            width: if r.min_content {
                AxisOffer::MinContent
            } else if r.width.is_finite() {
                AxisOffer::Definite(r.width)
            } else {
                AxisOffer::MaxContent
            },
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

/// A layout refused by a solver, as a host reads it: the refusal's public name and what
/// the author does about it.
fn layout_refusal(key: LayoutRefusalKey) -> Refusal {
    Refusal {
        reason: Reason::Table,
        detail: key.key().into(),
        fix: key.fix(),
    }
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

/// One release queue polled after another is empty.
fn after(
    first: Option<LayoutRetirement>,
    then: Option<LayoutRetirement>,
) -> Option<LayoutRetirement> {
    match (first, then) {
        (Some(mut first), Some(mut then)) => Some(Box::new(move || first() && then())),
        (first, then) => first.or(then),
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
            receiver: submit::Receiver::new(epoch.clone()),
            #[cfg(not(exact_core_no_std))]
            development_sites: None,
            reply_epoch: (DATA && exact_core_plan::uses_data(plan, used)).then_some(epoch),
            viewport_points: (DATA && used.contains_key("resource.exactViewport"))
                .then_some([host.viewport.width, host.viewport.height]),
            viewport: sample.0,
            insets: [0; 4],
            body: sample.1,
            links,
            measure: measure_points(host.platform),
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
            scene,
            generation,
            sites: publication::Sites::new(shared.clone(), used, links)?,
            admitted,
            numbers: Default::default(),
            last: None,
            entries: Default::default(),
            covered: Default::default(),
            publication: Default::default(),
            #[cfg(exact_native)]
            held: (0, 0),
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
            #[cfg(not(exact_core_no_std))]
            captured: _captured,
        });
        Verdict::Queued
    }

    /// Enable dynamic `Entry.backGuarded` computation on route entries (LLP 1212 D3).
    pub fn select_back_guards(&mut self) -> Result<(), String> {
        self.sites.back_guards = true;
        Ok(())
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
            refusal::Reason::Named(_) => None,
        }
    }

    /// Install the delivered plan's development site table; release products omit this call.
    #[cfg(not(exact_core_no_std))]
    pub fn development_sites(&mut self, bytes: &[u8]) -> Result<(), String> {
        let table = sites::DevelopmentSites::read(bytes, &self.plan.encode())?;
        self.development_sites = Some(table);
        Ok(())
    }

    /// Visit each live node's `(slot, host_id, test_id)` when the session or epoch moved past
    /// `since`, returning the new `(session_id, epoch)`.
    #[cfg(not(exact_core_no_std))]
    pub fn test_identifiers(
        &self,
        since: Option<(u64, u64)>,
        mut f: impl FnMut(u32, u32, &str),
    ) -> Option<(u64, u64)> {
        let session = self.session.as_ref()?;
        let reader = session.reader();
        let state = (self.scene.session(), reader.epoch());
        if since == Some(state) {
            return None;
        }
        session.for_each_test_identifier(|id, name| {
            if let Some(number) = reader.number(id) {
                f(id.slot, number, name);
            }
        });
        Some(state)
    }

    /// Whether a text edit for this displayed field target is waiting in the input queue.
    #[cfg(not(exact_core_no_std))]
    pub fn field_edit_queued(&self, target: Target) -> bool {
        let live_matches = || {
            self.session.as_ref().is_none_or(|session| {
                self.numbers
                    .resolve(&session.reader(), target.node)
                    .is_none_or(|id| id.generation == target.generation)
            })
        };
        self.queue.iter().any(|item| match &item.event {
            Event::Shown {
                generation, input, ..
            } => matches!(
                input.as_ref(),
                Event::Text { node, .. } if *node == target.node && *generation == target.generation
            ),
            Event::Text { node, .. } => *node == target.node && live_matches(),
            Event::Observed { record, .. } => {
                record.node == target.node
                    && record.node_generation == target.generation
                    && matches!(
                        exact_scene::Observed::of(record.kind),
                        Some(exact_scene::Observed::Value | exact_scene::Observed::Composition)
                    )
            }
            _ => false,
        })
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

/// A host's sample as the session takes it: its viewport and its body font. `None` is a
/// viewport that is not representable or a body of zero; a body outside the range of
/// a font size is the range's refusal.
fn sample(v: Viewport) -> Result<Option<(Constraints, BodyFont)>, LayoutRefusalKey> {
    let Some(space) = Constraints::from_points(v.width, v.height) else {
        return Ok(None);
    };
    match BodyFont::at(v.font) {
        Ok(body) => Ok(body.map(|body| (space, body))),
        Err(CoreFault::LayoutRefused(key)) => Err(key),
        Err(_) => Ok(None),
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
        if let Some(refused) = input::refused_at_posting(&event) {
            return refused;
        }
        self.enqueue(event, false, false)
    }

    fn run(&mut self) -> Verdict {
        let Some(queued) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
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
        if DATA || const { SELECT & exact_core_plan::TIMERS != 0 } {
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
                .map(|id| session.reader().number(id).ok_or(Verdict::AppRefused))
                .transpose()
                .map(Answered::Node),
            Question::Text { node } => self.texts(node).map(Answered::Texts),
            #[cfg(not(exact_core_no_std))]
            Question::Sources => Ok(Answered::Texts(
                self.development_sites
                    .as_ref()
                    .map_or_else(Vec::new, sites::DevelopmentSites::sources),
            )),
            #[cfg(exact_core_no_std)]
            Question::Sources => Ok(Answered::Texts(Vec::new())),
            #[cfg(not(exact_core_no_std))]
            Question::Site { node } => {
                let id = self
                    .numbers
                    .resolve(&session.reader(), node)
                    .ok_or(Verdict::AppRefused)?;
                let (_, site) = self
                    .sites
                    .site(session.core(), id)
                    .ok_or(Verdict::AppRefused)?;
                self.development_sites
                    .as_mut()
                    .and_then(|sites| sites.node_site(site.declaration))
                    .map(Answered::Site)
                    .ok_or(Verdict::AppRefused)
            }
            #[cfg(exact_core_no_std)]
            Question::Site { .. } => Err(Verdict::AppRefused),
            Question::SetToken { .. } => Err(Verdict::AppRefused),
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
        let result = self.resize_viewport::<false>(viewport, None);
        if result == Verdict::Idle {
            Verdict::Accepted
        } else {
            result
        }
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
        let opened = self.admitted.boot(inputs, self.viewport, &canonical, 0.);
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
        let Some((canonical, entries)) =
            routing::projection::<DATA, ROUTES, SELECT>(&self.plan, &session, self.viewport)
        else {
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
        }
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
        if self.sites.snap {
            return false;
        }
        allowed && !self.publication.recovering()
    }

    /// A revision built from the pending delta's rows (in place or structurally, updating
    /// the kept native chrome and dialogs beside the projection), or from a whole projection
    /// where only a walk can publish it, then compared against the producer's tables.
    #[cfg(exact_native)]
    fn walk(&mut self, allowed: bool) -> Result<Option<Revision>, String> {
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
impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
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
mod initial_tests {
    use exact_kernel::{text::Paragraph, ControlKind, NodeType, PropList, TextStyle};

    /// What a product writes out instead of linking is what the kernel answers.
    #[test]
    fn the_written_initial_values_are_the_kernels() {
        let base = super::measure_style();
        assert_eq!(base, TextStyle::from_style(&Default::default()));
        assert_eq!(
            super::measure_paragraph(base),
            Paragraph::from_style(&Default::default())
        );
        assert_eq!(
            Some(super::publication::UNNAMED_CONTROL),
            ControlKind::of(NodeType::Control, &PropList::new())
        );
    }

    /// Each written value is compared: changed, it is not the kernel's.
    #[test]
    fn a_changed_initial_value_is_refused() {
        let kernel = TextStyle::from_style(&Default::default());
        let mut base = super::measure_style();
        base.font_stretch += 1.;
        assert_ne!(base, kernel);
        let mut plain = super::measure_paragraph(kernel);
        plain.line_clamp += 1;
        assert_ne!(plain, Paragraph::from_style(&Default::default()));
    }

    #[test]
    fn engine_retire_step_releases_open_session_incrementally() {
        use exact_engine_api::{Engine, Metrics, StyledPlatform, Viewport};
        struct Fixed;
        impl StyledPlatform for Fixed {
            fn measure(&self, _r: &exact_scene::text::Measurement<'_>) -> Metrics {
                Metrics {
                    width: 40.,
                    height: 16.,
                    baseline: 12.,
                }
            }
        }
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
        let plan =
            exact_plan::Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap();
        let mut engine = super::CoreEngine::new(
            &plan,
            1,
            super::HostInputs {
                viewport: Viewport {
                    width: 390.,
                    height: 844.,
                    font: 16.,
                },
                platform: Box::new(Fixed),
                column: exact_core_plan::StyleColumn::Web,
            },
        )
        .unwrap();
        engine.open("/").unwrap();
        assert!(engine.session.is_some());
        let mut steps = 0usize;
        while !engine.retire_step() {
            steps += 1;
            assert!(steps < 10_000);
        }
        assert!(engine.session.is_none());
        assert!(engine.closed.is_none());
        assert!(engine.retire_step());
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
