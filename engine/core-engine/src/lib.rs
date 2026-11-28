//! Format-6 Contract sessions at the engine boundary.
#![forbid(unsafe_code)]

mod border;
mod data;
pub use data::{Capability, DataPath};
mod input;
mod journal;
#[cfg(exact_native)]
mod native;
mod publication;
mod routing;
#[cfg(exact_native)]
mod submit;

use exact_core::layout_seam::{Constraints, SessionInputs};
use exact_core_plan::{boot_product, Links, Session};
use exact_engine_api::*;
use exact_location::Reason;
use exact_plan::Plan;
use exact_scene::{Kind, Producer, Target};
use std::collections::VecDeque;

const QUEUE_BOUND: usize = 16;

/// The core's scene, layout and demand work counters.
pub type Counters = (
    exact_core::scene_delta::CoreCounters,
    exact_core::layout_seam::LayoutCounters,
    exact_core::demand::DemandCounters,
);

struct QueuedInput {
    event: Event,
    secure: bool,
    #[cfg(exact_native)]
    captured: bool,
}

/// `DATA` is the product's source selection, fixed at compile time: a product without
/// sources instantiates no source, fetch or reply code through any entry.
pub struct CoreEngine<'p, const DATA: bool = true> {
    plan: &'p Plan,
    viewport: Constraints,
    links: Links,
    measure: exact_core::layout_seam::MeasurePoints,
    /// The kernel text-style table column the host selected.
    column: usize,
    session: Option<Session<'p, DATA>>,
    url: String,
    queue: VecDeque<QueuedInput>,
    #[cfg(exact_native)]
    receiver: submit::Receiver,
    turns: Vec<Turn>,
    clock: Option<Box<dyn FnMut() -> f64>>,
    scene: Producer,
    reply_epoch: Option<reply_authority::ReplyEpoch>,
    generation: u32,
    sites: publication::Sites<'p>,
    numbers: exact_core::scene_names::NodeNumbers,
    last: Option<publication::Projection>,
    entries: routing::Entries,
    publication: exact_core::HostPublication,
    #[cfg(test)]
    seed: Seed,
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

impl<'p, const DATA: bool> CoreEngine<'p, DATA>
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
        let column = exact_kernel::style::relative::column_index(host.column);
        let admission = links.admit_selected::<DATA>(plan)?;
        admission.require_supported()?;
        // Each construction has its own document generation, so no receipt, observation or
        // wrapped input another construction issued is admitted here.
        let mut epoch = reply_authority::ReplyEpoch::default();
        let generation = epoch.construction(id).stamp.scene_generation()?;
        Ok(Self {
            plan,
            #[cfg(exact_native)]
            receiver: submit::Receiver::new(epoch.clone()),
            reply_epoch: exact_core_plan::needs_data(plan).then_some(epoch),
            viewport: constraints(host.viewport)
                .ok_or("use a representable viewport and 16-point body font")?,
            links,
            measure: measure_points(host.platform),
            column,
            session: None,
            url: String::new(),
            queue: VecDeque::new(),
            turns: Vec::new(),
            clock: None,
            scene: Producer::new(id, generation)?,
            generation,
            sites: publication::Sites::new(
                plan,
                &admission.used,
                links.styles.map(|unit| unit.parse),
                links.clips,
                links.regions,
            )?,
            numbers: Default::default(),
            last: None,
            entries: Default::default(),
            publication: Default::default(),
            #[cfg(test)]
            seed: Seed::None,
        })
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
        self.queue.push_back(QueuedInput {
            event,
            secure,
            #[cfg(exact_native)]
            captured: _captured,
        });
        Verdict::Queued
    }

    fn record(&mut self, cause: Cause, verdict: Verdict, writes: Vec<Write>) {
        let effects = self.work_events();
        self.turns.push(Turn {
            index: self.turns.len() as u64,
            cause,
            reads: Vec::new(),
            writes,
            verdict,
            released: effects.released,
            cancelled: effects.cancelled,
            url: self.url.clone(),
            arrival: None,
        });
    }
}

fn constraints(v: Viewport) -> Option<Constraints> {
    (v.font == 16.).then_some(())?;
    Constraints::from_points(v.width, v.height)
}

impl<const DATA: bool> Engine for CoreEngine<'_, DATA>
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
        let Some(next) = constraints(viewport) else {
            return Verdict::AppRefused;
        };
        if next == self.viewport {
            return Verdict::Accepted;
        }
        if let Some(session) = &mut self.session {
            let resized = session.resize_roots(&self.sites.roots, next);
            if resized.is_err() {
                return Verdict::CommitRefused;
            }
            self.publication.changed(false);
        }
        self.viewport = next;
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
                let _ = self
                    .sites
                    .project(session.core(), &self.entries, &mut numbers);
            }
            return Ok(None);
        }
        // Number a staged copy: a refused publication leaves the host numbers.
        let mut numbers = self.numbers.clone();
        let core = session.core();
        let delta = !self.publication.routed()
            && !self.publication.recovering()
            && self.sites.delta_only(&self.entries);
        #[cfg(test)]
        let delta = delta && self.seed != Seed::FullProjection;
        let updates = delta.then(|| core.pending_updates()).flatten();
        let projection = match (updates, &self.last) {
            (Some(updates), Some(last)) => {
                let frame = |row: &_| core.host_frame(row);
                self.sites
                    .update(core, &mut numbers, last, updates, frame)?
            }
            _ => self.sites.project(core, &self.entries, &mut numbers)?,
        };
        let tables = projection.tables.clone();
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
        session
            .taken(&mut self.publication, revision)
            .map_err(|e| format!("freeze published core epoch: {e:?}"))?;
        #[cfg(exact_native)]
        self.receiver.retire(retired);
        Ok(next)
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let routed = self.plan.router.is_some();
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
        let opened =
            boot_product::<DATA>(self.plan, inputs, self.viewport, &canonical, 0., self.links);
        let session = opened.map_err(|detail| {
            let cause = Cause::Open(canonical.clone());
            self.record(cause, Verdict::CommitRefused, Vec::new());
            Refusal {
                reason: Reason::Table,
                detail,
                fix: "repair the plan or launch URL, or regenerate its evaluator links",
            }
        })?;
        let (canonical, entries) = routing::projection(&session);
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
        self.turns
            .get(usize::try_from(from).unwrap_or(usize::MAX)..)
            .unwrap_or_default()
            .to_vec()
    }
}

impl<const DATA: bool> Deadlines for CoreEngine<'_, DATA>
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
        None
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        None
    }

    /// No admitted plan arms a deadline, so no arm can be admitted.
    fn post_deadline(&mut self, _: ArmedDeadline, _: f64) -> Verdict {
        Verdict::AppRefused
    }
}

#[cfg(test)]
mod failure_tests;
#[cfg(all(test, debug_assertions))]
mod work_tests;
