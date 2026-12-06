//! Virtual clock turns and runner-owned collection feedback (LLP 1172.025 A2a).
use super::*;
use exact_runner::{CollectionFeedback, RowMeasurement, MAX_CLOCK_MS};
use std::{cell::RefCell, rc::Rc};

#[doc(hidden)]
pub type ScrollRouterValue = exact_plan::Items;
type ClockSample = Box<dyn FnMut() -> f64>;
type Samples = Rc<RefCell<Option<Vec<f64>>>>;

#[derive(Clone, Copy, Default)]
pub(super) struct ScrollLayout(#[cfg(exact_native)] pub Option<((u64, u64, u64), Viewport)>);

#[cfg(not(exact_native))]
pub(super) type Scrolls = ScrollReports;
#[cfg(exact_native)]
pub(super) type Scrolls = Option<Box<ScrollReports>>;

#[derive(Default)]
pub(super) struct ScrollReports {
    pub(super) offsets: exact_kernel::id::IdMap<Node, f64>,
    #[cfg(exact_native)]
    pub(super) layout: ScrollLayout,
    pub(super) offsets_epoch: u64,
    pub(super) interactive: bool,
    #[cfg(test)]
    pub(super) retirement_visits: usize,
    #[cfg(test)]
    pub(super) force_retirement: bool,
}

impl ScrollReports {
    #[cold]
    #[inline(never)]
    fn retire(&mut self, kernel: &Kernel, since: u64) {
        let destroyed = kernel
            .receipts_since(since)
            .is_none_or(|mut receipts| receipts.any(|r| !r.destroyed.is_empty()));
        #[cfg(test)]
        let destroyed = destroyed || self.force_retirement;
        if !destroyed {
            return;
        }
        self.offsets.retain(|id, _| {
            #[cfg(test)]
            {
                self.retirement_visits += 1;
            }
            kernel.arena().slot_of(*id).is_some()
        });
        // Retirement walks the table's buckets, including those left by removed offsets.
        self.offsets.shrink_to_fit();
    }
}

impl<S: Answering> Interim<S> {
    /// Layout entries, root probes, computations, slot JSON writes and native preparations.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn take_scroll_work(&self) -> [usize; 5] {
        self.at.scroll_work.take()
    }

    /// The viewport and turn boundary read by the image report catalogue.
    #[doc(hidden)]
    pub fn scroll_publication_inputs(&self) -> (Viewport, u64, bool) {
        let scroll = self.last_record().is_some_and(|turn| {
            turn.verdict == Verdict::Accepted
                && match &turn.cause {
                    Cause::Event(Event::Scroll { .. }) => true,
                    Cause::Event(Event::Observed { record, .. }) => {
                        record.kind == exact_scene::Observed::Scroll as u32
                    }
                    _ => false,
                }
        });
        (self.viewport, self.next_turn_index(), scroll)
    }

    pub(super) fn report_layout(&self) -> ScrollLayout {
        #[cfg(exact_native)]
        if let Some(state) = &self.at.scrolls {
            return state.layout;
        }
        ScrollLayout::default()
    }

    #[cfg(exact_native)]
    pub(super) fn keep_report_layout(&mut self, layout: ScrollLayout) {
        if let Some(state) = &mut self.at.scrolls {
            state.layout = layout;
        }
    }

    fn scroll_offset(&self, node: Node) -> f64 {
        #[cfg(exact_native)]
        let offset = self.at.scrolls.as_ref().and_then(|s| s.offsets.get(&node));
        #[cfg(not(exact_native))]
        let offset = self.at.scrolls.offsets.get(&node);
        offset.copied().unwrap_or(0.0)
    }

    #[inline(never)]
    fn accept_scroll(&mut self, node: Node, offset: Option<f64>) {
        let kernel = self.runner.as_ref().expect("scroll has a runner").kernel();
        #[cfg(exact_native)]
        let state = self.at.scrolls.get_or_insert_with(Default::default);
        #[cfg(not(exact_native))]
        let state = &mut self.at.scrolls;
        if let Some(offset) = offset {
            state.offsets.insert(node, offset);
        } else {
            state.offsets.remove(&node);
        }
        let epoch = kernel.epoch();
        let since = std::mem::replace(&mut state.offsets_epoch, epoch);
        let changed = since != epoch;
        #[cfg(test)]
        let changed = changed || state.force_retirement;
        if changed && !state.offsets.is_empty() {
            state.retire(kernel, since);
        }
    }

    /// The immutable router value from which the route facts were projected.
    #[doc(hidden)]
    pub fn scroll_router_value(&self) -> Option<&ScrollRouterValue> {
        let slot = self.plan.router?;
        match self
            .runner
            .as_ref()?
            .slot(self.plan.str(self.plan.slot(slot).name))?
        {
            Value::Record(value) => Some(value),
            _ => None,
        }
    }

    /// One live hover binding suffices to observe installation of the hover reader.
    #[cfg(exact_native)]
    #[doc(hidden)]
    pub fn scroll_hover_witness(&self) -> Option<Node> {
        let hover = exact_plan::EventKind::Hover;
        if !self
            .plan
            .handlers
            .iter()
            .any(|handler| handler.event == hover)
        {
            return None;
        }
        self.runner
            .as_ref()?
            .handlers()
            .iter()
            .find(|(_, events)| events.contains(&hover))
            .map(|(node, _)| *node)
    }

    #[cfg(exact_native)]
    #[doc(hidden)]
    pub fn scroll_input_policy(&self, hover: Option<Node>) -> (bool, bool) {
        let field = self.selected_text().is_some();
        let hover = hover
            .and_then(|node| self.runner.as_ref()?.kernel().node(node))
            .is_some_and(|node| {
                self.native_input_flags()
                    .is_some_and(|flags| flags(&node, 0) & exact_scene::flag::NATIVEHOVER != 0)
            });
        (field, hover)
    }

    /// The lists and scroll views mounted now, in tree order: the nodes a scroll reaches,
    /// read from the kernel, so a walk finds them where the scene cannot be read.
    pub fn scrollable(&self) -> Vec<Node> {
        let Some(runner) = &self.runner else {
            return vec![];
        };
        let kernel = runner.kernel();
        let (mut stack, mut out) = (kernel.roots(), vec![]);
        stack.reverse();
        while let Some(id) = stack.pop() {
            let Some(n) = kernel.node(id) else { continue };
            if matches!(
                n.node_type,
                exact_kernel::NodeType::List | exact_kernel::NodeType::ScrollView
            ) {
                out.push(id);
            }
            stack.extend(n.children().into_iter().rev());
        }
        out
    }
    pub(super) fn input(&mut self, event: Event, within: bool) -> Verdict {
        self.route_input::<true>(event, within)
    }

    #[inline(always)]
    fn route_input<const CLOCK: bool>(&mut self, event: Event, within: bool) -> Verdict {
        match event {
            // A platform's scroll report, resolved inside the observation's turn: the list's
            // window and edges read it there, as they read a posted scroll in its own.
            Event::Scroll { node, motion, .. } if within => self.move_scroll(node, motion),
            Event::Clock { by_ms } if CLOCK => self.clock(by_ms, None),
            Event::Clock { .. } => Verdict::AppRefused,
            Event::Scroll { node, motion, .. } => self.scroll_turn(node, motion),
            // Cannot happen: `run` sends only scroll and clock, an observation resolves only
            // to a scroll, and a live clock's part sends only these.
            _ => unreachable!("input part receives only scroll and clock"),
        }
    }
    #[inline(never)]
    pub(super) fn scroll_turn(&mut self, node: Node, motion: ScrollMotion) -> Verdict {
        let verdict = self.turn(
            Cause::Event(Event::Scroll {
                node,
                motion,
                position: None,
            }),
            |me| {
                if let Some(runner) = &me.runner {
                    #[cfg(all(test, exact_native, debug_assertions))]
                    if me.at.input_seed == Facts::PUBLISH_BEFORE_SCROLL {
                        if me
                            .scene
                            .counted_input_oracle(runner.kernel(), &me.at.scene_facts())
                            .is_err()
                        {
                            return Verdict::Dropped;
                        }
                    }
                    if !layout::with_input_facts(runner, me.at.scene_facts(), |facts| {
                        me.scene.scroll_input(node, runner.kernel(), facts)
                    }) {
                        return Verdict::Dropped;
                    }
                }
                me.move_scroll(node, motion)
            },
        );
        if verdict == Verdict::Accepted {
            let mut layout = self.report_layout();
            let position = self
                .scroll_position(
                    node,
                    ScrollMotion::By(0.0),
                    self.scroll_offset(node),
                    &mut layout,
                )
                .ok();
            self.last_record_mut().expect("scroll turn").cause = Cause::Event(Event::Scroll {
                node,
                motion,
                position,
            });
        }
        verdict
    }
    fn move_scroll(&mut self, node: Node, motion: ScrollMotion) -> Verdict {
        let mut layout = self.report_layout();
        let mut committed_offset = None;
        let previous = self.scroll_offset(node);
        let result = self
            .scroll_position(node, motion, previous, &mut layout)
            .and_then(|position| {
                self.scroll(
                    node,
                    motion,
                    previous,
                    position,
                    &mut layout,
                    &mut committed_offset,
                )
            });
        if let Some(offset) = committed_offset {
            self.accept_scroll(node, offset);
        }
        #[cfg(exact_native)]
        if result.is_ok() {
            self.keep_report_layout(layout);
        }
        result.map_or_else(|verdict| verdict, |()| Verdict::Accepted)
    }

    #[inline(never)]
    fn scroll_position(
        &mut self,
        node: Node,
        motion: ScrollMotion,
        previous: f64,
        layout: &mut ScrollLayout,
    ) -> Result<ScrollPosition, Verdict> {
        let (extent, port, padding) = self.scroll_bounds(node, layout)?;
        let maximum = (extent + (padding[0] + padding[1]) - port).max(0.0);
        let offset = match motion {
            ScrollMotion::Start => 0.0,
            ScrollMotion::End => maximum,
            ScrollMotion::By(by) => previous + by,
            ScrollMotion::Offset(at) => at,
        };
        if !offset.is_finite() {
            return Err(Verdict::AppRefused);
        }
        Ok(ScrollPosition {
            offset: offset.clamp(0.0, maximum),
            maximum,
        })
    }

    fn scroll_bounds(
        &mut self,
        node: Node,
        layout: &mut ScrollLayout,
    ) -> Result<(f64, f64, [f64; 2]), Verdict> {
        self.scroll_layout_input(layout)
            .map_err(|_| Verdict::AppRefused)?;
        self.geometry(node, None)
    }

    #[inline(never)]
    fn geometry(
        &self,
        node: Node,
        report: Option<(f64, &mut Option<CollectionFeedback>)>,
    ) -> Result<(f64, f64, [f64; 2]), Verdict> {
        let r = self.runner.as_ref().ok_or(Verdict::Ended)?;
        let k = r.kernel();
        let n = k.node(node).ok_or(Verdict::AppRefused)?;
        if !matches!(
            n.node_type,
            exact_kernel::NodeType::List | exact_kernel::NodeType::ScrollView
        ) {
            return Err(Verdict::AppRefused);
        }
        let (bl, bt, br, bb) = k.resolved_border(n.key).ok_or(Verdict::AppRefused)?;
        let height = n.frame.height - bt - bb;
        let Some((axis, revision, sequence, extent, rows)) =
            r.collection_feedback_inputs(node, report.is_none())
        else {
            return Ok((f64::from(n.content.1), f64::from(height), [0.0; 2]));
        };
        let (left, top, right, bottom) = k.layout_padding(n.key).ok_or(Verdict::AppRefused)?;
        let width = n.frame.width - bl - br;
        let horizontal = axis == exact_runner::ListAxis::Horizontal;
        let (main, cross, padding, across) = if horizontal {
            (width, height, [left, right], top + bottom)
        } else {
            (height, width, [top, bottom], left + right)
        };
        let main = f64::from(main.max(0.0));
        let padding = padding.map(f64::from);
        let Some((offset, feedback)) = report else {
            return Ok((extent, main, padding));
        };
        let arena = k.arena();
        let mut measurements = Vec::with_capacity(rows.len());
        for (view, epoch) in rows {
            let slot = arena.slot_of(view).ok_or(Verdict::AppRefused)?;
            let frame = arena.frame(slot);
            measurements.push(RowMeasurement {
                view,
                epoch,
                size: f64::from(if horizontal {
                    frame.width
                } else {
                    frame.height
                }),
            });
        }
        *feedback = Some(CollectionFeedback {
            view: node,
            revision,
            scroll_sequence: sequence + 1,
            offset: offset - padding[0],
            port_main: main,
            port_cross: cross.max(0.0) as f64,
            cross: (cross - across).max(0.0) as f64,
            padding,
            measurements,
            focus_view: None,
            interaction_view: None,
        });
        Ok((extent, main, padding))
    }
    fn scroll(
        &mut self,
        node: Node,
        motion: ScrollMotion,
        previous: f64,
        position: ScrollPosition,
        layout: &mut ScrollLayout,
        committed_offset: &mut Option<Option<f64>>,
    ) -> Result<(), Verdict> {
        let mut offset = position.offset;
        let delta = offset - previous;
        // A report can mount a new window. Lay it out and report its actual rows
        // before returning; estimates alone cannot re-arm a measured edge.
        // The position read has already laid out the rows for each report.
        for step in 0..10000 {
            let mut report = None;
            self.geometry(node, Some((offset, &mut report)))?;
            let Some(feedback) = report else {
                *committed_offset = Some(Some(offset));
                return Ok(());
            };
            let before = feedback.padding[0];
            let fill = self.scroll_fill(delta, feedback.port_main, step);
            let r = self.runner.as_mut().expect("open");
            let (committed, error) = match r.collection_feedback_filled(feedback, fill) {
                Ok(advanced) => {
                    let error = advanced.error;
                    let committed = r.collection_scroll_settlement(node);
                    if let Some((Some(correction), _)) = committed {
                        offset = correction.offset + before;
                    }
                    // Feedback commits the window before dispatching its edge action.
                    *committed_offset = Some(committed.as_ref().map(|_| offset));
                    (committed, error)
                }
                Err(error) => (None, Some(error)),
            };
            if let Some(error) = error {
                self.at.refusal = Some(format!("{error:?}"));
                return Err(Verdict::CommitRefused);
            }
            let Some((_, measured)) = committed else {
                return Ok(());
            };
            let settled = self
                .scroll_position(
                    node,
                    match motion {
                        ScrollMotion::End => ScrollMotion::End,
                        _ => ScrollMotion::By(0.0),
                    },
                    offset,
                    layout,
                )?
                .offset;
            if measured && settled == offset {
                return Ok(());
            }
            offset = settled;
        }
        self.at.refusal =
            Some("collection geometry did not settle; reduce the edge action's work".into());
        Err(Verdict::AppRefused)
    }
    #[inline(never)]
    /// `refused` names why this clock input cannot move the session clock, if it cannot.
    pub(super) fn clock(&mut self, by_ms: Option<f64>, refused: Option<&'static str>) -> Verdict {
        let Some(r) = &self.runner else {
            return Verdict::Ended;
        };
        let now = r.now_ms();
        let end = by_ms
            .map(|by| now + by)
            .or_else(|| r.timer_due_ms())
            .unwrap_or(now);
        if refused.is_some() || !end.is_finite() || end < now || end > MAX_CLOCK_MS {
            return self.turn(Cause::Event(Event::Clock { by_ms }), |me| {
                me.at.refusal = refused.map(String::from);
                Verdict::AppRefused
            });
        }
        for _ in 0..10000 {
            let r = self.runner.as_ref().expect("open");
            let now = r.now_ms();
            let next = r
                .timer_due_ms()
                .filter(|due| *due <= end)
                .map(|due| due.max(now))
                .unwrap_or(end);
            let verdict = self.turn(
                Cause::Event(Event::Clock {
                    by_ms: Some(next - now),
                }),
                |me| {
                    let a = me.runner.as_mut().expect("open").advance_one_timed(next);
                    match a.error {
                        None => Verdict::Accepted,
                        Some(e) => {
                            me.at.refusal = Some(format!("{e:?}"));
                            Verdict::CommitRefused
                        }
                    }
                },
            );
            if verdict != Verdict::Accepted {
                return verdict;
            }
            let r = self.runner.as_ref().expect("open");
            if r.now_ms() >= end && r.timer_due_ms().is_none_or(|due| due > end) {
                return verdict;
            }
        }
        Verdict::AppRefused
    }

    pub(super) fn clock_steps(
        &mut self,
        end: f64,
        live: bool,
        posted_wake: bool,
        mut fire: impl FnMut(&mut Self, f64, ClockStep) -> Verdict,
    ) -> Verdict {
        let limit = if posted_wake {
            10000
        } else {
            exact_runner::TIMER_FIRE_LIMIT
        };
        for _ in 0..limit {
            let r = self.runner.as_ref().expect("open");
            let now = r.now_ms();
            let scheduled_ms = r.timer_due_ms().filter(|due| *due <= end);
            if scheduled_ms.is_none() && (!posted_wake || now >= end) {
                return Verdict::Accepted;
            }
            let next = if live {
                scheduled_ms.unwrap_or(end)
            } else {
                scheduled_ms.map_or(end, |due| due.max(now))
            };
            let step = ClockStep {
                scheduled_ms,
                by_ms: next.max(now) - now,
            };
            let verdict = fire(self, next, step);
            if verdict != Verdict::Accepted && (posted_wake || verdict != Verdict::CommitRefused) {
                return verdict;
            }
            if scheduled_ms.is_none() {
                return Verdict::Accepted;
            }
        }
        let runner = self.runner.as_ref().expect("open");
        if runner.timer_due_ms().is_none_or(|due| due > end)
            && (!posted_wake || runner.now_ms() >= end)
        {
            Verdict::Accepted
        } else if posted_wake {
            Verdict::AppRefused
        } else {
            Verdict::CommitRefused
        }
    }

    pub(super) fn clock_step(&mut self, cause: Cause<Firing<S>>, next: f64) -> Verdict {
        self.turn(cause, |me| {
            let a = me.runner.as_mut().expect("open").advance_one_timed(next);
            match a.error {
                None => Verdict::Accepted,
                Some(e) => {
                    me.at.refusal = Some(format!("{e:?}"));
                    Verdict::CommitRefused
                }
            }
        })
    }
}

/// A statically selected entry, measured beside the shared host's input callbacks.
/// Hosts with a concrete session type use the shared engine; this wrapper fixes its entry.
pub struct Selected<const INPUTS: bool>(Interim);
impl<const INPUTS: bool> std::ops::Deref for Selected<INPUTS> {
    type Target = Interim;
    fn deref(&self) -> &Interim {
        &self.0
    }
}
impl<const INPUTS: bool> std::ops::DerefMut for Selected<INPUTS> {
    fn deref_mut(&mut self) -> &mut Interim {
        &mut self.0
    }
}
impl<const INPUTS: bool> Selected<INPUTS> {
    pub fn from_plan_inputs<const ENABLED: bool>(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        assert_eq!(INPUTS, ENABLED);
        Interim::from_plan_inputs::<INPUTS>(plan, session, host, viewport, links).map(Self)
    }
    pub(super) fn dispatch_input(engine: &mut Interim, event: Event, within: bool) -> Verdict {
        if INPUTS {
            engine.input(event, within)
        } else {
            Verdict::AppRefused
        }
    }
}
impl<S: Answering> Interim<S> {
    pub(super) fn select_input<const INPUTS: bool>(input: Input<S>) -> SelectedInput<S> {
        (input, INPUTS.then_some(host::Host::select_scroll_admission))
    }

    pub(super) fn host_input<const INPUTS: bool>() -> Input<S> {
        if S::Clock::SELECTED || !S::LEGACY_CLOCK {
            Self::captured_input::<INPUTS>
        } else if INPUTS {
            Self::input
        } else {
            |_, _, _| Verdict::AppRefused
        }
    }

    fn captured_input<const SCROLL: bool>(&mut self, event: Event, within: bool) -> Verdict {
        if let Event::Clock { by_ms } = event {
            if !S::Clock::SELECTED {
                return Verdict::AppRefused;
            }
            if let Some(clock) = self
                .replies
                .as_deref_mut()
                .and_then(|book| book.clock.arm_mut())
            {
                if let Some((arm, now_ms)) = clock.take_wake(by_ms) {
                    return self.fire_deadline(arm, now_ms);
                }
                if clock.live.is_some() {
                    if clock.selected {
                        return Verdict::AppRefused;
                    }
                    return self.live_clock_interval(by_ms);
                }
            }
            return self.clock(by_ms, None);
        }
        if SCROLL {
            self.route_input::<false>(event, within)
        } else {
            Verdict::AppRefused
        }
    }

    /// A live clock's input part: an interval moves the session clock to the host's reading;
    /// a settle to the next deadline would move it past that reading, so it is refused.
    fn live_input(&mut self, event: Event, within: bool) -> Verdict {
        if let Event::Clock { by_ms } = event {
            self.live_clock_interval(by_ms)
        } else {
            self.route_input::<false>(event, within)
        }
    }

    fn live_clock_interval(&mut self, by_ms: Option<f64>) -> Verdict {
        if by_ms.is_none() {
            let why = "a live clock moves to the host's reading: post Clock with the reading less the deadline's now_ms, or capture the arm";
            return self.clock(None, Some(why));
        }
        self.clock(by_ms, None)
    }
}
// Only a host that lends a clock or reads a deadline instantiates these.
macro_rules! deadlines {
    ($($head:tt)*) => { $($head)* {
    #[inline]
    fn live_clock(&mut self, now_ms: Box<dyn FnMut() -> f64>) -> Verdict {
        self.lend_clock(now_ms)
    }

    #[inline]
    fn deadline(&self) -> Option<Deadline> {
        self.deadline_time()
    }

    #[inline]
    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.capture_arm()
    }

    #[inline]
    fn post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        self.queue_deadline(arm, now_ms)
    }
    } };
}
deadlines!(impl Deadlines for Interim);
deadlines!(impl<const CLOCK: bool, const SHOWN: bool> Deadlines for Interim<CapturedInputs<CLOCK, SHOWN>> where CapturedInputs<CLOCK, SHOWN>: Answering);

impl<S: Answering> Deadlines for Calling<S> {
    fn live_clock(&mut self, now_ms: Box<dyn FnMut() -> f64>) -> Verdict {
        self.interim().lend_clock(now_ms)
    }

    fn deadline(&self) -> Option<Deadline> {
        self.deadline_time()
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.interim().capture_arm()
    }

    fn post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        self.interim().queue_deadline(arm, now_ms)
    }
}

type WakeSlots = [Option<(ArmedDeadline, f64)>; QUEUE_BOUND];

/// Storage selected for a data source whose carrier captures deadline arms.
#[derive(Default)]
pub struct ClockArm {
    serial: u64,
    active: bool,
    selected: bool,
    wakes: Option<Box<WakeSlots>>,
    live: Option<Samples>,
    pub(super) before_open: Option<ClockSample>,
    pub(super) arrival: Option<Arrival>,
}

/// The plain engine has no deadline arm storage or settlement work.
pub trait ClockStorage: Default {
    const SELECTED: bool;
    type Firing: ClockRecord;
    type Arrival: crate::posted::ArrivalStamp;
    type Shown: crate::posted::ShownStamp;
    fn arm(&self) -> Option<&ClockArm>;
    fn arm_mut(&mut self) -> Option<&mut ClockArm>;
    fn shown(&self) -> Option<&ShownQueue>;
    fn shown_mut(&mut self) -> Option<&mut ShownQueue>;
}

pub(super) type Firing<S> = <<S as Answering>::Clock as ClockStorage>::Firing;

#[doc(hidden)]
pub trait ClockRecord: Clone {
    fn from_firing(firing: ClockFiring) -> Option<Self>;
    fn firing_mut(&mut self) -> &mut ClockFiring;
    fn into_firing(self) -> Box<ClockFiring>;
}

impl ClockRecord for std::convert::Infallible {
    fn from_firing(_: ClockFiring) -> Option<Self> {
        None
    }
    fn firing_mut(&mut self) -> &mut ClockFiring {
        match *self {}
    }
    fn into_firing(self) -> Box<ClockFiring> {
        match self {}
    }
}

impl ClockRecord for Box<ClockFiring> {
    fn from_firing(firing: ClockFiring) -> Option<Self> {
        Some(Box::new(firing))
    }
    fn firing_mut(&mut self) -> &mut ClockFiring {
        self
    }
    fn into_firing(self) -> Box<ClockFiring> {
        self
    }
}

/// An engine that has no captured receivers or clock causes in its retained turns.
#[doc(hidden)]
#[derive(Default)]
pub struct Clockless;

macro_rules! uncaptured_clock {
    ($storage:ty, $firing:ty) => {
        impl ClockStorage for $storage {
            const SELECTED: bool = false;
            type Firing = $firing;
            type Arrival = ();
            type Shown = ();
            fn arm(&self) -> Option<&ClockArm> {
                None
            }
            fn arm_mut(&mut self) -> Option<&mut ClockArm> {
                None
            }
            fn shown(&self) -> Option<&ShownQueue> {
                None
            }
            fn shown_mut(&mut self) -> Option<&mut ShownQueue> {
                None
            }
        }
    };
}
uncaptured_clock!(Clockless, std::convert::Infallible);
// The calling listener borrows the public turn record.
uncaptured_clock!((), Box<ClockFiring>);

impl ClockStorage for ClockArm {
    const SELECTED: bool = true;
    type Firing = Box<ClockFiring>;
    type Arrival = Arrival;
    type Shown = ();
    fn arm(&self) -> Option<&ClockArm> {
        Some(self)
    }
    fn arm_mut(&mut self) -> Option<&mut ClockArm> {
        Some(self)
    }
    fn shown(&self) -> Option<&ShownQueue> {
        None
    }
    fn shown_mut(&mut self) -> Option<&mut ShownQueue> {
        None
    }
}

impl ClockStorage for ShownQueue {
    const SELECTED: bool = false;
    type Firing = std::convert::Infallible;
    type Arrival = ();
    type Shown = Option<ShownIdentity>;
    fn arm(&self) -> Option<&ClockArm> {
        None
    }
    fn arm_mut(&mut self) -> Option<&mut ClockArm> {
        None
    }
    fn shown(&self) -> Option<&ShownQueue> {
        Some(self)
    }
    fn shown_mut(&mut self) -> Option<&mut ShownQueue> {
        Some(self)
    }
}

#[doc(hidden)]
#[derive(Default)]
pub struct ClockAndShown {
    clock: ClockArm,
    shown: ShownQueue,
}

impl ClockStorage for ClockAndShown {
    const SELECTED: bool = true;
    type Firing = Box<ClockFiring>;
    type Arrival = Arrival;
    type Shown = Option<ShownIdentity>;
    fn arm(&self) -> Option<&ClockArm> {
        Some(&self.clock)
    }
    fn arm_mut(&mut self) -> Option<&mut ClockArm> {
        Some(&mut self.clock)
    }
    fn shown(&self) -> Option<&ShownQueue> {
        Some(&self.shown)
    }
    fn shown_mut(&mut self) -> Option<&mut ShownQueue> {
        Some(&mut self.shown)
    }
}

// The queue reserves NaN payloads only for slots it actually holds. Raw inputs can
// supply the same bits, so reserve a slot whose tag cannot already precede the wake.
pub(super) const WAKE_TAG: u64 = 0x7ff8_0000_0000_0000;
const _: () = assert!(QUEUE_BOUND <= u32::BITS as usize);

fn wake_slot(by_ms: Option<f64>) -> Option<usize> {
    let slot = by_ms?.to_bits() ^ WAKE_TAG;
    (slot < QUEUE_BOUND as u64).then_some(slot as usize)
}

pub(super) fn wake_tag(event: &Event) -> u32 {
    match event {
        Event::Clock { by_ms } => wake_slot(*by_ms).map_or(0, |slot| 1 << slot),
        _ => 0,
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QueueSeed {
    ReuseRawTag,
    ScanTwice,
    SkipAdmission,
}

impl ClockArm {
    pub(super) fn has_wakes(&self) -> bool {
        self.wakes
            .as_deref()
            .is_some_and(|slots| slots.iter().any(Option::is_some))
    }

    /// The carrier's raw tags precede resident wakes once the queues join.
    /// Rekey any collision before returning the older events.
    pub(super) fn disambiguate_wakes(
        &mut self,
        carried_tags: u32,
        queue: &mut VecDeque<Event>,
        #[cfg(test)] visits: &mut usize,
    ) {
        let Some(wakes) = self.wakes.as_deref_mut() else {
            return;
        };
        let mut overlaps = wakes.iter().enumerate().fold(0, |mask, (slot, wake)| {
            mask | (u32::from(wake.is_some()) << slot)
        }) & carried_tags;
        if overlaps == 0 {
            return;
        }
        let mut used = queue.iter().fold(carried_tags, |mask, event| {
            #[cfg(test)]
            {
                *visits += 1;
            }
            mask | wake_tag(event)
        });
        for event in queue {
            #[cfg(test)]
            {
                *visits += 1;
            }
            let tag = wake_tag(event);
            if tag & overlaps == 0 {
                continue;
            }
            // The two queues fit together. Each overlap leaves one free slot.
            let next = used.trailing_ones() as usize;
            let old = tag.trailing_zeros() as usize;
            wakes[next] = wakes[old].take();
            *event = Event::Clock {
                by_ms: Some(f64::from_bits(WAKE_TAG | next as u64)),
            };
            used |= 1 << next;
            overlaps &= !tag;
            if overlaps == 0 {
                break;
            }
        }
    }

    fn take_wake(&mut self, by_ms: Option<f64>) -> Option<(ArmedDeadline, f64)> {
        self.wakes.as_deref_mut()?[wake_slot(by_ms)?].take()
    }

    #[inline(always)]
    pub(super) fn retire(&mut self) {
        self.active = false;
    }

    #[cfg(test)]
    pub(super) fn keep_retired_lease(&mut self, arm: ArmedDeadline) {
        assert_eq!(self.serial, arm.owner);
        assert!(!self.active);
        self.active = true;
    }

    fn capture_sample(&mut self, mut host: ClockSample) -> ClockSample {
        let capture = Samples::default();
        self.live = Some(capture.clone());
        self.retire();
        Box::new(move || {
            let read = host();
            if let Some(samples) = capture.borrow_mut().as_mut() {
                // The runner ignores an invalid sample and cannot move backwards.
                samples.push(clock_sample_or_zero(read));
            }
            read
        })
    }

    fn owner(&self) -> Option<u64> {
        self.active.then_some(self.serial)
    }

    fn lease(&mut self) -> u64 {
        if !self.active {
            self.serial = self
                .serial
                .checked_add(1)
                .expect("clock arm identities exhausted");
            self.active = true;
        }
        self.serial
    }
}

fn clock_sample_or_zero(read: f64) -> f64 {
    if (0. ..=MAX_CLOCK_MS).contains(&read) {
        read
    } else {
        0.
    }
}

impl<S: Answering> Interim<S> {
    pub(super) fn has_live_clock(&self) -> bool {
        self.replies
            .as_ref()
            .and_then(|book| book.clock.arm())
            .is_some_and(|clock| clock.live.is_some())
    }

    #[inline(always)]
    pub(super) fn retire_after_commit(&mut self, committed: bool) {
        if S::Clock::SELECTED && committed {
            if let Some(clock) = self.replies.as_mut().and_then(|book| book.clock.arm_mut()) {
                clock.retire();
            }
        }
    }

    #[inline(always)]
    pub(super) fn refuses_raw_clock(&self, event: &Event) -> bool {
        let clock = matches!(event, Event::Clock { .. });
        if !S::Clock::SELECTED {
            // Only the source-built constructor installs a trusted seek and records its source directory.
            return clock && !S::LEGACY_CLOCK && self.app.as_os_str().is_empty();
        }
        clock
            && self
                .replies
                .as_ref()
                .and_then(|book| book.clock.arm())
                .is_some_and(|clock| clock.selected && clock.live.is_some())
    }

    #[inline]
    pub(super) fn lend_clock(&mut self, mut sample: ClockSample) -> Verdict {
        if !S::Clock::SELECTED && !S::LEGACY_CLOCK {
            return Verdict::AppRefused;
        }
        let Some(runner) = self.runner.as_mut() else {
            if !S::Clock::SELECTED {
                return Verdict::Ended;
            }
            let book = self.replies.get_or_insert_with(Default::default);
            book.clock.arm_mut().expect("selected clock").before_open = Some(sample);
            return Verdict::Accepted;
        };
        if S::Clock::SELECTED {
            let book = self.replies.get_or_insert_with(Default::default);
            let clock = book.clock.arm_mut().expect("selected deadline receiver");
            sample = clock.capture_sample(sample);
        } else {
            self.input = Self::live_input;
            runner.select_wake_replies(self.reply_links.map(|replies| replies.driver));
        }
        runner.set_live_clock(Some(sample));
        Verdict::Accepted
    }

    #[inline(always)]
    pub(super) fn boot_with_lent_clock(
        &mut self,
        boot: impl FnOnce(&Self) -> Result<Runner<S>, RunnerError>,
    ) -> Result<Runner<S>, RunnerError> {
        if !S::Clock::SELECTED {
            return boot(self);
        }
        let Some(sample) = self
            .launch_clock()
            .and_then(|clock| clock.before_open.as_mut())
        else {
            return boot(self);
        };
        // The first settle reads the launch instant. Transfer the live closure only after boot.
        use exact_runner::time::{launching_with, Launch};
        let launch = Launch {
            clock: Some(clock_sample_or_zero(sample())),
            ..Launch::NONE
        };
        let mut runner = launching_with(launch, || boot(self))?;
        let clock = self.launch_clock().expect("selected boot clock");
        let sample = clock.before_open.take().expect("retained boot clock");
        // The host leases the deadline after Open, so capture retires no boot arm.
        runner.set_live_clock(Some(clock.capture_sample(sample)));
        Ok(runner)
    }

    #[inline(always)]
    fn launch_clock(&mut self) -> Option<&mut ClockArm> {
        self.replies.as_mut()?.clock.arm_mut()
    }

    #[inline]
    pub(super) fn deadline_time(&self) -> Option<Deadline> {
        let runner = self.runner.as_ref()?;
        Some(Deadline {
            at_ms: runner.timer_due_ms()?,
            now_ms: runner.now_ms(),
            tolerance_ms: runner.timer_tolerance_ms(),
        })
    }

    pub(super) fn capture_arm(&mut self) -> Option<ArmedDeadline> {
        if !S::Clock::SELECTED {
            return None;
        }
        let time = self.deadline_time();
        let book = self.replies.get_or_insert_with(Default::default);
        book.clock
            .arm_mut()
            .expect("captured deadlines are selected")
            .selected = true;
        self.lease_deadline(time)
    }

    pub(super) fn capture_due_arm(
        &mut self,
        arrival: f64,
        observation: &mut Option<f64>,
    ) -> Option<(ArmedDeadline, f64)> {
        let runner = self.runner.as_mut()?;
        let at_ms = runner.timer_due_ms().filter(|at| *at <= arrival)?;
        let now_ms = runner.now_ms();
        let live = runner.read_live_clock().unwrap_or(now_ms);
        *observation = Some(live);
        let cutoff = arrival.min(live);
        if at_ms > cutoff {
            return None;
        }
        let arm = self.lease_deadline(Some(Deadline {
            at_ms,
            now_ms,
            tolerance_ms: 0.,
        }));
        arm.map(|arm| (arm, cutoff))
    }

    fn lease_deadline(&mut self, time: Option<Deadline>) -> Option<ArmedDeadline> {
        let session = self.scene.session();
        let book = self.replies.get_or_insert_with(Default::default);
        let clock = book
            .clock
            .arm_mut()
            .expect("captured deadlines are selected");
        let Some(time) = time else {
            clock.retire();
            return None;
        };
        Some(ArmedDeadline {
            time,
            construction: book.epoch.construction(session),
            owner: clock.lease(),
        })
    }

    #[inline(never)]
    pub(super) fn queue_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        if !S::Clock::SELECTED {
            return Verdict::AppRefused;
        }
        #[cfg(test)]
        let check = self
            .replies
            .as_ref()
            .is_none_or(|book| book.queue_seed != Some(QueueSeed::SkipAdmission));
        #[cfg(not(test))]
        let check = true;
        if check {
            if let Err(verdict) = self.admit_wake(&arm, now_ms) {
                return verdict;
            }
        }
        if self.posted_len() >= QUEUE_BOUND {
            return Verdict::QueueFull;
        }
        let queued = self.at.queue.iter();
        let book = self.replies.as_deref_mut().expect("selected deadline book");
        #[cfg(test)]
        let queued = queued.clone().chain(
            (book.queue_seed == Some(QueueSeed::ScanTwice))
                .then_some(queued)
                .into_iter()
                .flatten(),
        );
        let used = queued.fold(0u32, |used, event| {
            #[cfg(test)]
            {
                book.queue_visits += 1;
                if book.queue_seed == Some(QueueSeed::ReuseRawTag) {
                    return used;
                }
            }
            used | wake_tag(event)
        });
        let slot = used.trailing_ones() as usize;
        let clock = book
            .clock
            .arm_mut()
            .expect("captured deadlines are selected");
        clock.wakes.get_or_insert_with(Default::default)[slot] = Some((arm, now_ms));
        let arrival = Arrival::try_from(now_ms).expect("an admitted wake has a finite reading");
        let arrival = Stamp::<S>::from_sample(arrival);
        self.push_posted(
            Event::Clock {
                by_ms: Some(f64::from_bits(WAKE_TAG | slot as u64)),
            },
            arrival,
            Default::default(),
            None,
            false,
        );
        Verdict::Queued
    }

    fn admit_wake(&self, arm: &ArmedDeadline, end: f64) -> Result<(), Verdict> {
        let book = self.construction(&arm.construction)?;
        self.check_wake(book, arm, end)
    }

    fn check_wake(
        &self,
        book: &ReplyBook<S::Clock>,
        arm: &ArmedDeadline,
        end: f64,
    ) -> Result<(), Verdict> {
        let clock = book.clock.arm().expect("captured deadlines are selected");
        #[cfg(test)]
        {
            let mut cost = book.input_cost.get();
            cost[1] += 1;
            if book.read_owner_twice {
                std::hint::black_box(clock.owner());
                cost[1] += 1;
            }
            book.input_cost.set(cost);
        }
        if book.compares(reply_authority::Comparison::Owner) && (clock.owner() != Some(arm.owner)) {
            return Err(Verdict::OwnerGone);
        }
        let now = self.runner.as_ref().ok_or(Verdict::Ended)?.now_ms();
        if !end.is_finite() || end < now || end < arm.time.at_ms || end > MAX_CLOCK_MS {
            return Err(Verdict::AppRefused);
        }
        Ok(())
    }

    fn fire_deadline(&mut self, arm: ArmedDeadline, end: f64) -> Verdict {
        let book = self
            .replies
            .as_deref()
            .expect("the wake belongs to this queue");
        if let Err(verdict) = self.check_wake(book, &arm, end) {
            return verdict;
        }
        let arrival = Some(Arrival::try_from(end).expect("admitted wake time"));
        self.drive_deadline(arm, end, arrival)
    }

    pub(super) fn drive_deadline(
        &mut self,
        arm: ArmedDeadline,
        end: f64,
        arrival: Option<Arrival>,
    ) -> Verdict {
        let samples = self
            .replies
            .as_ref()
            .and_then(|book| book.clock.arm())
            .and_then(|clock| clock.live.clone());
        self.clock_steps(
            end,
            samples.is_some(),
            arrival.is_some(),
            |me, cutoff_ms, step| {
                if let Some(samples) = &samples {
                    *samples.borrow_mut() = Some(Vec::new());
                }
                let firing = Firing::<S>::from_firing(ClockFiring {
                    arm,
                    now_ms: cutoff_ms,
                    step: Some(step),
                    live: None,
                    arrival,
                })
                .expect("a selected deadline records its firing");
                let from = me.next_turn_index();
                let verdict = me.clock_step(Cause::ClockFired(firing), cutoff_ms);
                me.retire_after_commit(verdict == Verdict::CommitRefused);
                if let Some(arrival) = arrival {
                    me.replay_arrival_from(from, arrival);
                }
                if let Some(samples) = &samples {
                    let now = me.runner.as_ref().expect("an open runner").now_ms();
                    let Some(Cause::ClockFired(firing)) =
                        me.last_record_mut().map(|turn| &mut turn.cause)
                    else {
                        unreachable!("the firing wrote its turn");
                    };
                    let firing = firing.firing_mut();
                    firing.now_ms = now;
                    firing.live = Some(LiveClockStep {
                        cutoff_ms,
                        samples: samples.borrow_mut().take().expect("recording live samples"),
                    });
                }
                verdict
            },
        )
    }

    /// Replay one journal step against the new runner's schedule. The old arm remains
    /// in the turn record as its provenance and is never offered to the live door.
    #[doc(hidden)]
    pub fn replay_clock_step(&mut self, firing: &ClockFiring) -> Verdict {
        if !S::Clock::SELECTED
            || self
                .replies
                .as_ref()
                .and_then(|book| book.clock.arm())
                .is_some_and(|clock| clock.live.is_some())
        {
            return Verdict::AppRefused;
        }
        if firing.arm.construction.session != self.scene.session() {
            return Verdict::WrongSession;
        }
        if self.runner.is_none() {
            return Verdict::Ended;
        }
        let cutoff = firing
            .live
            .as_ref()
            .map_or(firing.now_ms, |live| live.cutoff_ms);
        let Some(step) = firing.step else {
            return Verdict::AppRefused;
        };
        if firing
            .arrival
            .is_some_and(|at| !(0. ..=MAX_CLOCK_MS).contains(&at.ms()))
        {
            return Verdict::AppRefused;
        }
        let from = self.next_turn_index();
        let run = |me: &mut Self| {
            let runner = me.runner.as_ref().expect("an open runner");
            let scheduled = runner.timer_due_ms().filter(|due| *due <= cutoff);
            let by_ms = cutoff.max(runner.now_ms()) - runner.now_ms();
            // A presentation read can move the live clock between recorded
            // turns. The callback's tape still reproduces the observed time.
            let matches_elapsed = if firing.live.is_some() {
                (0. ..=by_ms).contains(&step.by_ms)
            } else {
                step.by_ms == by_ms
            };
            if scheduled != step.scheduled_ms || !matches_elapsed {
                return Verdict::StaleGeneration;
            }
            let record =
                Firing::<S>::from_firing(firing.clone()).expect("replay records its firing");
            me.clock_step(Cause::ClockFired(record), cutoff)
        };
        let Some(live) = &firing.live else {
            let verdict = run(self);
            if let Some(arrival) = firing.arrival {
                self.replay_arrival_from(from, arrival);
            }
            return verdict;
        };

        let observations = Rc::new(RefCell::new(live.samples.clone().into_iter()));
        let read = observations.clone();
        let extra_reads = Rc::new(std::cell::Cell::new(0));
        let extra = extra_reads.clone();
        self.runner
            .as_mut()
            .expect("an open runner")
            .set_live_clock(Some(Box::new(move || {
                read.borrow_mut().next().unwrap_or_else(|| {
                    extra.set(extra.get() + 1);
                    0.
                })
            })));
        // Seek mode clamps overdue deadlines to its takeover time. Compare in live mode.
        let verdict = run(self);
        let runner = self.runner.as_mut().expect("an open runner");
        runner.finish_clock_replay();
        let reproduced = observations.borrow().len() == 0
            && extra_reads.get() == 0
            && runner.now_ms() == firing.now_ms;
        if reproduced {
            if let Some(arrival) = firing.arrival {
                self.replay_arrival_from(from, arrival);
            }
            verdict
        } else {
            Verdict::StaleGeneration
        }
    }
}

/// Runner-owned sources with the captured input receivers selected by a carrier.
pub struct CapturedInputs<const CLOCK: bool, const SHOWN: bool>;

impl<const CLOCK: bool, const SHOWN: bool> DataSource for CapturedInputs<CLOCK, SHOWN> {
    #[inline(always)]
    fn selects_timer_index() -> bool {
        CLOCK
    }

    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        Declared.query(name, args)
    }
}

macro_rules! declared_answers {
    ($clock:ty, $shown:expr; $($head:tt)*) => { $($head)* {
    const CALLS: bool = false;
    type Clock = $clock;
    const CAPTURES_SHOWN: bool = $shown;
    const LEGACY_CLOCK: bool = false;
    #[inline(always)]
    fn fresh() -> Self {
        Self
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
    } };
}
declared_answers!(ClockAndShown, true; impl Answering for CapturedInputs<true, true>);
declared_answers!(ClockArm, false; impl Answering for CapturedInputs<true, false>);
declared_answers!(ShownQueue, true; impl Answering for CapturedInputs<false, true>);
declared_answers!(Clockless, false; impl Answering for CapturedInputs<false, false>);

/// An engine source selected with the captured shown-input receiver.
pub trait CapturesShown: Answering {}
impl<const CLOCK: bool> CapturesShown for CapturedInputs<CLOCK, true> where
    CapturedInputs<CLOCK, true>: Answering
{
}
impl<const CLOCK: bool, const SHOWN: bool> Interim<CapturedInputs<CLOCK, SHOWN>>
where
    CapturedInputs<CLOCK, SHOWN>: Answering,
{
    /// Construct from a plan with the captured receivers named by the source type.
    #[inline(always)]
    pub fn from_captured_plan<const INPUTS: bool>(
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
            Self::select_input::<INPUTS>(Self::host_input::<INPUTS>()),
        )
    }
}

#[cfg(debug_assertions)]
impl<S: Answering> Interim<S> {
    /// Measure the position read separately from collection feedback in the report checks.
    #[doc(hidden)]
    pub fn probe_scroll_position(&mut self, node: Node) -> Result<ScrollPosition, Verdict> {
        let mut layout = self.report_layout();
        self.scroll_position(
            node,
            ScrollMotion::By(0.0),
            self.scroll_offset(node),
            &mut layout,
        )
    }

    #[doc(hidden)]
    pub fn probe_scroll_bounds(&mut self, node: Node) -> Result<(f64, [f64; 2]), Verdict> {
        let mut layout = self.report_layout();
        let (_, port, padding) = self.scroll_bounds(node, &mut layout)?;
        Ok((port, padding))
    }

    #[doc(hidden)]
    pub fn probe_scroll_snapshot(&self, node: Node) -> Option<exact_runner::CollectionSnapshot> {
        self.runner.as_ref()?.collection(node)
    }
}

#[cfg(test)]
#[path = "scroll_checks.rs"]
mod scroll_checks;

impl ClockArm {
    pub(super) fn posted_owner(&self, event: &Event) -> Option<u64> {
        let Event::Clock { by_ms } = event else {
            return None;
        };
        self.wakes.as_deref()?[wake_slot(*by_ms)?].map(|(arm, _)| arm.owner)
    }
}
pub(super) use deadlines;
