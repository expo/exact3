//! Selected Canvas 2D engine. The ordinary interim owns the kernel and its committed
//! surface updates. This adapter adds the draw door and the combined publication.
use super::*;

#[path = "draw_records.rs"]
mod records;
use records::DrawRecords;

#[cfg(exact_app_calls)]
#[path = "draw_resources.rs"]
mod resources;
#[cfg(exact_app_calls)]
use resources::Resources;

impl<S: Answering> Interim<S> {
    pub(super) fn boot_runner(&self, url: &str) -> Result<Runner<S>, RunnerError> {
        let kernel = Kernel::new((self.measure)());
        #[cfg(exact_native)]
        let kernel = self.boot_with_insets(kernel);
        let mut viewport =
            exact_runner::Viewport::sized(self.viewport.width as f64, self.viewport.height as f64);
        if let Some(selection) = &self.draw_surfaces {
            viewport.preferences.dark = selection.dark;
            return Runner::boot_with_canvas_draws(
                self.runner_links(),
                self.plan.clone(),
                S::fresh(),
                kernel,
                viewport,
                url,
                &selection.drawers,
            );
        }
        Runner::boot_fresh_with_delivery_linked(
            self.runner_links(),
            self.plan.clone(),
            S::fresh(),
            kernel,
            vec![],
            Default::default(),
            viewport,
            url,
        )
    }
}

pub(super) struct Selection {
    drawers: std::collections::BTreeSet<String>,
    dark: bool,
    #[cfg(exact_native)]
    pub(super) native_blocks: bool,
    #[cfg(exact_app_calls)]
    resources: Resources,
}

#[cfg(exact_app_calls)]
impl Selection {
    pub(super) fn issued(&mut self, ticket: Ticket, target: &str) {
        self.resources.issued(ticket, target);
    }

    pub(super) fn settled(&mut self, ticket: Ticket) {
        self.resources.settled(ticket);
    }
}

/// Authority for HTTP, app calls or a draw on this selected engine.
#[derive(Clone, Debug)]
pub struct DrawingCapability(Door);

#[derive(Clone, Debug)]
enum Door {
    Ordinary(Capability, DrawStamp),
    Draw(DrawIdentity),
}

/// Select at build time from the plan's surface rows and the data module's drawer roster.
pub fn requires_draws(plan: &Plan, drawers: &[&str]) -> bool {
    plan.surfaces
        .iter()
        .any(|surface| drawers.contains(&plan.str(surface.name)))
}

pub struct Drawing<S: Answering = Declared> {
    pub(crate) core: Calling<S>,
    incarnation: DrawIncarnation,
    scale: f64,
    draws: DrawRecords,
    since_layout: Option<(u64, u64)>,
    scene: Option<SceneHead>,
    issued: u64,
    shown: Option<PublicationStamp>,
    #[cfg(exact_native)]
    previous: Option<PublicationStamp>,
    flight: Option<Flight>,
    whole: bool,
    refused_whole: Option<DrawInputStamp>,
    #[cfg(all(test, exact_canvas_images))]
    image_size_work: [usize; 2],
    #[cfg(all(test, exact_canvas_images))]
    seed_image_size_scan: bool,
    #[cfg(all(test, exact_canvas_images))]
    mount_checks: std::cell::Cell<usize>,
    #[cfg(all(test, exact_canvas_images))]
    seed_split_canvas_mount: bool,
}

type DrawInputStamp = (u64, u64, u64);

struct SceneHead {
    header: exact_scene::Header,
    roots: Vec<Node>,
}

#[derive(Clone, Copy)]
struct PublicationStamp {
    outer: u64,
    inner: u64,
}

#[derive(Clone, Copy)]
struct Flight {
    stamp: PublicationStamp,
    scene: Option<Acknowledgement>,
    whole_at: Option<DrawInputStamp>,
}

impl<S: Answering> std::ops::Deref for Drawing<S> {
    type Target = Interim<S>;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl<S: Answering> std::ops::DerefMut for Drawing<S> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

impl<S: Answering> Drawing<S> {
    /// The development listener reads the call journal from the engine that owns it.
    #[cfg(exact_app_calls)]
    pub fn calling(&self) -> &Calling<S> {
        &self.core
    }

    /// Attach the selected path before boot. Names come from the selected data module.
    /// The session owner supplies a fresh incarnation for each open or restore.
    pub fn new(
        mut core: Calling<S>,
        incarnation: DrawIncarnation,
        drawers: &[&str],
        scale: f64,
    ) -> Result<Self, String> {
        if core.scene.session() != incarnation.session() {
            return Err(
                "take the drawing incarnation from the session that owns this engine".into(),
            );
        }
        if core.runner.is_some() || !requires_draws(&core.plan, drawers) {
            return Err(
                "select Canvas 2D before boot, for a plan that names a registered drawer".into(),
            );
        }
        if !scale.is_finite() || scale <= 0. {
            return Err("supply a positive finite Canvas 2D scale".into());
        }
        core.draw_surfaces = Some(Selection {
            drawers: drawers.iter().map(|name| (*name).to_owned()).collect(),
            dark: false,
            #[cfg(exact_app_calls)]
            resources: Resources::new(&core.plan, drawers),
            #[cfg(exact_native)]
            native_blocks: core.plan.router.is_some()
                || core.plan.bindings.iter().any(|binding| {
                    use exact_kernel::PropId::{NavigationKey, Popover, SemanticTag};
                    binding.kind == exact_plan::BindingKind::Prop
                        && (binding.id == NavigationKey as u16
                            || binding.id == SemanticTag as u16
                            || binding.id == Popover as u16)
                }),
        });
        core.claim_canvas_publication()?;
        Ok(Self {
            core,
            incarnation,
            scale,
            draws: DrawRecords::default(),
            since_layout: None,
            scene: None,
            issued: 0,
            shown: None,
            #[cfg(exact_native)]
            previous: None,
            flight: None,
            whole: false,
            refused_whole: None,
            #[cfg(all(test, exact_canvas_images))]
            image_size_work: [0; 2],
            #[cfg(all(test, exact_canvas_images))]
            seed_image_size_scan: false,
            #[cfg(all(test, exact_canvas_images))]
            mount_checks: std::cell::Cell::new(0),
            #[cfg(all(test, exact_canvas_images))]
            seed_split_canvas_mount: false,
        })
    }

    /// Acknowledge the applied canvas publication and release its scene's dialog commands once.
    #[cfg(exact_native)]
    pub fn acknowledge_canvas_dialogs(
        &mut self,
        shown: &CanvasAcknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        self.settle_canvas(shown, |core, stamp| {
            core.interim().acknowledge_dialog_scene(
                Publisher::Canvas,
                stamp,
                dialog_presentation::DialogReceipt::Applied,
            )
        })
    }

    #[cfg(exact_native)]
    #[doc(hidden)]
    pub fn finish_journal_replay(&mut self) -> bool {
        if !self.core.finish_journal_replay() {
            return false;
        }
        self.flight = None;
        self.shown = None;
        self.previous = None;
        self.refused_whole = None;
        self.draws.repaint();
        true
    }

    fn settle_canvas<T: Default>(
        &mut self,
        shown: &CanvasAcknowledgement,
        settle: impl FnOnce(&mut Calling<S>, Acknowledgement) -> Result<T, Verdict>,
    ) -> Result<T, Verdict> {
        let shown = shown.for_incarnation(&self.incarnation)?;
        if shown.session == self.core.scene.session()
            && shown.generation == self.scene_generation()
            && self
                .shown
                .is_some_and(|stamp| shown.revision == stamp.outer)
        {
            return Ok(T::default());
        }
        let flight = self.check_ack(shown)?;
        let result = flight
            .scene
            .map_or_else(|| Ok(T::default()), |scene| settle(&mut self.core, scene))?;
        self.flight = None;
        #[cfg(exact_native)]
        if self.core.dialogs.is_some() {
            self.previous = self.shown;
        }
        self.shown = Some(flight.stamp);
        Ok(result)
    }

    /// Follow the window's appearance unless the app asks for a scheme.
    pub fn set_platform_dark(&mut self, dark: bool) -> Result<bool, String> {
        let core = self.core.interim();
        let selection = core
            .draw_surfaces
            .as_mut()
            .expect("selected drawing engine");
        let Some(runner) = core.runner.as_mut() else {
            selection.dark = dark;
            return Ok(false);
        };
        let mut preferences = runner.viewport().preferences;
        if preferences.dark == dark {
            return Ok(false);
        }
        preferences.dark = dark;
        let receipt = runner
            .set_preferences(preferences)
            .map_err(|error| format!("canvas appearance refused: {error:?}"))?;
        selection.dark = dark;
        core.finish_host_commit(receipt.is_some());
        self.committed_inputs();
        Ok(true)
    }

    pub fn draw_surface(&self, node: Node) -> Option<&str> {
        let key = self.core.runner.as_ref()?.kernel().node(node)?.key;
        self.draws.surface(key)
    }

    /// Drain the GPU surface updates from accepted runner commits.
    pub fn take_surface_updates(&mut self) -> Vec<exact_runner::SurfaceUpdate> {
        self.core
            .runner
            .as_mut()
            .map_or_else(Vec::new, Runner::take_surface_updates)
    }

    /// Retry at most the number of slots the session's drawer can accept.
    pub fn draw_queue_room(&mut self, room: usize) {
        self.draws.queue_room(room);
    }

    /// Whether the current flight carries drawings against an unchanged scene.
    #[cfg(exact_canvas_images)]
    pub fn waiting_on_canvas_mount(&self) -> bool {
        #[cfg(test)]
        {
            self.mount_checks.update(|count| count + 1);
            if self.seed_split_canvas_mount {
                return false;
            }
        }
        self.draws.mounting()
            && self
                .core
                .runner
                .as_ref()
                .is_some_and(|runner| runner.kernel().has_type(exact_kernel::NodeType::Image))
    }

    pub fn drawing_only(&self) -> bool {
        self.flight.is_some_and(|flight| flight.scene.is_none())
    }

    fn input_stamp(&self) -> Option<DrawInputStamp> {
        let kernel = self.core.runner.as_ref()?.kernel();
        Some((
            kernel.incarnation(),
            kernel.epoch(),
            kernel.publication_serial(),
        ))
    }

    fn waits_after_refusal(&mut self) -> bool {
        let Some(refused) = self.refused_whole else {
            return false;
        };
        #[cfg(exact_native)]
        let command_pending = self.core.has_dialog_commands_pending();
        #[cfg(not(exact_native))]
        let command_pending = false;
        if self.input_stamp() == Some(refused) && !command_pending {
            return true;
        }
        self.refused_whole = None;
        self.draws.repaint();
        false
    }

    fn committed_inputs(&mut self) {
        if let Some(runner) = self.core.interim().runner.as_mut() {
            self.draws.observe(runner);
        }
        #[cfg(exact_app_calls)]
        if let Some(selection) = &mut self.core.draw_surfaces {
            self.draws
                .wake(std::mem::take(&mut selection.resources.ready));
        }
    }

    #[cfg(all(test, exact_app_calls, debug_assertions))]
    fn seed_resource_draw_bypass(&mut self) {
        self.core
            .draw_surfaces
            .as_mut()
            .unwrap()
            .resources
            .seed_bypass = true;
    }

    fn prepare_layout(&mut self) -> Result<(), String> {
        let Some(runner) = &self.core.runner else {
            return Ok(());
        };
        let kernel = runner.kernel();
        let stamp = (kernel.incarnation(), kernel.epoch());
        if self.since_layout != Some(stamp) {
            self.core.interim().layout()?;
            self.committed_inputs();
            let kernel = self
                .core
                .runner
                .as_ref()
                .expect("laid out an open session")
                .kernel();
            self.since_layout = Some((kernel.incarnation(), kernel.epoch()));
        }
        Ok(())
    }

    fn refresh(&mut self) -> Result<(), String> {
        self.prepare_layout()?;
        if let Some(runner) = &self.core.runner {
            self.draws.laid_out(runner);
        }
        Ok(())
    }

    fn draw_reply(&mut self, identity: &DrawIdentity, reply: Reply) -> Verdict {
        let ticket = draw_ticket(identity);
        if identity.session != self.core.scene.session() {
            return self
                .core
                .record_delivery(ticket, Verdict::WrongSession, None);
        }
        if identity.incarnation != *self.incarnation.stamp() {
            return self
                .core
                .record_delivery(ticket, Verdict::StaleGeneration, None);
        }
        let node = self
            .core
            .runner
            .as_ref()
            .and_then(|r| r.kernel().node(identity.node));
        let key = match node {
            None => return self.core.record_delivery(ticket, Verdict::OwnerGone, None),
            Some(node) if node.key.generation != identity.generation => {
                return self
                    .core
                    .record_delivery(ticket, Verdict::StaleGeneration, None);
            }
            Some(node) => node.key,
        };
        if let Err(verdict) = self.draws.check(key, identity.version) {
            return self.core.record_delivery(ticket, verdict, None);
        }
        if let Err(why) = self.prepare_layout() {
            return self
                .core
                .record_delivery(ticket, Verdict::CommitRefused, Some(why));
        }
        if let Err(verdict) = self.draws.check(key, identity.version) {
            return self.core.record_delivery(ticket, verdict, None);
        }
        let runner = self.core.runner.as_ref().expect("checked a live canvas");
        if let Err(verdict) = self.draws.check_layout(key, runner) {
            return self.core.record_delivery(ticket, verdict, None);
        }
        #[cfg(exact_app_calls)]
        if let Some(selection) = &self.core.draw_surfaces {
            if let Err(verdict) = self.draws.check_resources(key, &selection.resources) {
                return self.core.record_delivery(ticket, verdict, None);
            }
        }
        let verdict = self.draws.deliver_checked(key, reply);
        self.core.record_delivery(ticket, verdict, None)
    }

    fn drain_events(&mut self) -> Result<(), Verdict> {
        loop {
            let queued = self.core.posted_len();
            let verdict = self.run();
            if verdict == Verdict::Idle {
                return Ok(());
            }
            if S::Clock::SELECTED && self.core.posted_len() == queued {
                return Err(verdict);
            }
        }
    }

    fn scene_generation(&self) -> u32 {
        #[cfg(exact_native)]
        if let Some(scene) = &self.scene {
            return scene.header.generation;
        }
        1
    }

    fn check_ack(&self, shown: Acknowledgement) -> Result<Flight, Verdict> {
        if shown.session != self.core.scene.session() {
            return Err(Verdict::WrongSession);
        }
        if shown.generation != self.scene_generation() {
            return Err(Verdict::StaleGeneration);
        }
        self.flight
            .filter(|flight| shown.revision == flight.stamp.outer)
            .ok_or(Verdict::OutOfOrder)
    }

    /// Change keys (receipt, layout and page scheme), argument updates, boxes, due
    /// visits, requests, replies and drawing rows.
    #[cfg(debug_assertions)]
    pub fn draw_counts(&self) -> [usize; 7] {
        self.draws.counts
    }

    /// Retained visits for expired commit history, expired layout history, repaint,
    /// native layout nodes, native handler sites and native listener rows.
    #[cfg(debug_assertions)]
    pub fn draw_visits(&self) -> [usize; 6] {
        let [commit, layout, repaint] = self.draws.visits;
        #[cfg(exact_native)]
        let [nodes, sites, listeners] = {
            let [nodes, listeners] = self.core.draw_native_visits.get();
            let sites = self
                .core
                .runner
                .as_ref()
                .map_or(0, Runner::canvas_native_handler_sites);
            [nodes, sites, listeners]
        };
        #[cfg(not(exact_native))]
        let [nodes, sites, listeners] = [0; 3];
        [commit, layout, repaint, nodes, sites, listeners]
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed_retained_draw_scan(&mut self) {
        self.draws.seed_scan = true;
    }
}

fn draw_ticket(identity: &DrawIdentity) -> Ticket {
    u64::MAX - identity.version
}

impl<S: Answering> Engine for Drawing<S> {
    type Capability = DrawingCapability;

    fn info(capability: &Self::Capability) -> CapabilityInfo {
        match &capability.0 {
            Door::Ordinary(capability, _) => Calling::<S>::info(capability),
            Door::Draw(identity) => CapabilityInfo {
                ticket: draw_ticket(identity),
                session: identity.session,
                generation: u64::from(identity.generation),
                owner: u64::from(identity.node),
                kind: exact_model::Kind::OneShot,
            },
        }
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.core.post(event)
    }

    fn post_worker(&mut self, event: Event, arrival: Option<Arrival>) -> Result<Verdict, Event> {
        self.core.post_worker(event, arrival)
    }

    fn run(&mut self) -> Verdict {
        // A publication stays addressable while shown or in flight.
        let translate = |revision| {
            self.shown
                .filter(|stamp| stamp.outer == revision)
                .or_else(|| {
                    self.flight
                        .map(|flight| flight.stamp)
                        .filter(|stamp| stamp.outer == revision)
                })
                .map(|stamp| stamp.inner)
        };
        let clock = matches!(self.core.at.queue.front(), Some(Event::Clock { .. }));
        #[cfg(exact_native)]
        let dialog_input = if self.core.dialog_commands_selected() {
            use exact_scene::NativeEvent::{Activate, Close};
            let at = self.core.at.queue.front().and_then(|event| {
                let (event, captured) = match event {
                    Event::Shown { input, .. } => (input.as_ref(), true),
                    event => (event, false),
                };
                let Event::Native {
                    target,
                    kind: kind @ (Activate | Close),
                    ..
                } = event
                else {
                    return None;
                };
                let outer = target.revision;
                let current = translate(outer);
                let previous = self.previous.filter(|stamp| stamp.outer == outer);
                let inner = current.or_else(|| previous.map(|stamp| stamp.inner));
                let superseded = current.is_none()
                    || (captured
                        && self.flight.is_some_and(|flight| {
                            flight.stamp.outer != outer && Some(flight.stamp.inner) == inner
                        }));
                let predecessor = *kind == Close
                    || (superseded
                        && inner.is_some_and(|inner| {
                            self.core.canvas_invocation_at(inner, target.node)
                        }));
                let inner = inner.filter(|_| !superseded || predecessor);
                Some((inner, predecessor))
            });
            if let Some((inner, predecessor)) = at {
                if let Some(Event::Native { target, .. }) = self.core.at.queue.front_mut() {
                    target.revision = inner.unwrap_or(0);
                }
                predecessor
            } else {
                false
            }
        } else {
            false
        };
        #[cfg(exact_native)]
        let translate_dialog = |outer| {
            translate(outer).or_else(|| {
                self.previous
                    .filter(|stamp| dialog_input && stamp.outer == outer)
                    .map(|stamp| stamp.inner)
            })
        };
        #[cfg(exact_canvas_field_events)]
        if let Some(Event::Native { target, kind, .. }) = self.core.at.queue.front() {
            use exact_scene::NativeEvent::{Blur, Focus};
            let mounted = self.flight.map(|flight| flight.stamp).or(self.shown);
            if matches!(kind, Focus | Blur)
                && mounted.is_none_or(|stamp| stamp.outer != target.revision)
            {
                return match self
                    .core
                    .pop_posted::<false>(None, &mut false, Some(Publisher::Canvas))
                    .expect("queued native input")
                {
                    Ok((event, arrival)) => self.core.with_posted_arrival(arrival, |engine| {
                        engine.turn(Cause::Event(event), |_| Verdict::Dropped)
                    }),
                    Err(verdict) => verdict,
                };
            }
        }
        let session = self.core.scene.session();
        let generation = self.scene_generation();
        #[cfg(all(test, exact_native))]
        let check_mount = self.core.native_seed() != crate::native_tests::Seed::Mount;
        let revision = match self.core.at.queue.front_mut() {
            Some(Event::Shown { revision, .. }) => Some(revision),
            Some(Event::Observed { record, .. })
                if record.session == session && record.generation == generation =>
            {
                Some(&mut record.revision)
            }
            _ => None,
        };
        if let Some(revision) = revision {
            #[cfg(exact_native)]
            let translate = translate_dialog;
            let Some(inner) = translate(*revision) else {
                #[cfg(exact_native)]
                let mut secure = false;
                return match self
                    .core
                    .pop_posted::<false>(
                        None,
                        #[cfg(exact_native)]
                        &mut secure,
                        #[cfg(exact_native)]
                        Some(Publisher::Canvas),
                    )
                    .expect("queued revision input")
                {
                    Ok((Event::Shown { .. }, _)) => Verdict::Dropped,
                    Ok((event, arrival)) => self.core.with_posted_arrival(arrival, |engine| {
                        #[cfg(exact_native)]
                        let event = {
                            let mut event = event;
                            if secure || engine.delivery_is_private(&event) {
                                return engine.private_turn(
                                    Cause::Event(record::mask_capture(event)),
                                    |_| Verdict::Dropped,
                                );
                            }
                            if let Event::Observed { record, value } = &mut event {
                                engine.mask_lost_field_observation(record, value);
                            }
                            event
                        };
                        engine.turn(Cause::Event(event), |_| Verdict::Dropped)
                    }),
                    Err(verdict) => verdict,
                };
            };
            #[cfg(exact_native)]
            let outer = *revision;
            *revision = inner;
            #[cfg(exact_native)]
            let submit = self.core.input_slots.submit;
            #[cfg(exact_native)]
            if let Some(Event::Shown { input, .. }) = self.core.at.queue.front_mut() {
                if let Event::Native { target, kind, .. } = input.as_mut() {
                    let mounted_field = match kind {
                        #[cfg(exact_canvas_field_events)]
                        exact_scene::NativeEvent::Focus | exact_scene::NativeEvent::Blur => true,
                        _ => false,
                    };
                    // A drawing-only flight supersedes the outer stamp without changing the
                    // inner stamp. Check that identity while both stamps are still available.
                    let stale_mount = !dialog_input
                        && self.flight.is_some_and(|flight| {
                            flight.stamp.outer != outer
                                && (mounted_field || flight.stamp.inner == inner)
                        });
                    #[cfg(test)]
                    let stale_mount = stale_mount && check_mount;
                    if target.revision != outer || stale_mount {
                        return self
                            .core
                            .pop_posted::<false>(None, &mut false, Some(Publisher::Canvas))
                            .expect("queued shown input")
                            .map_or_else(|verdict| verdict, |_| Verdict::Dropped);
                    }
                    target.revision = inner;
                } else if let Some(receive) = submit {
                    let verdict = receive(input_slots::field_submit::Input::Translate {
                        event: input,
                        outer,
                        inner,
                        latest: self.flight.map_or(inner, |flight| flight.stamp.inner),
                    });
                    if verdict != Verdict::Accepted {
                        return self
                            .core
                            .pop_posted::<false>(None, &mut false, Some(Publisher::Canvas))
                            .expect("queued shown input")
                            .map_or_else(|verdict| verdict, |_| verdict);
                    }
                }
            }
        }
        let before = self.core.next_turn_index();
        let verdict = self
            .core
            .run_posted(Interim::input_event, Publisher::Canvas);
        // Earlier timers can stand when a later timer in the same clock event is refused.
        if verdict == Verdict::Accepted || (clock && self.core.next_turn_index() > before) {
            self.committed_inputs();
        }
        verdict
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.drain_events()?;
        self.core.sync(question)
    }

    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        match &capability.0 {
            Door::Draw(identity) => self.draw_reply(identity, reply),
            Door::Ordinary(capability, incarnation) => {
                if capability.session == self.core.scene.session()
                    && incarnation != self.incarnation.stamp()
                {
                    return self.core.record_delivery(
                        capability.ticket,
                        Verdict::StaleGeneration,
                        None,
                    );
                }
                let verdict = match self.core.deliver_recorded(capability, reply, |_| {}) {
                    Ok(applied) => applied,
                    Err(refused) => {
                        return self.core.record_delivery(capability.ticket, refused, None);
                    }
                };
                #[cfg(exact_app_calls)]
                if let Some(selection) = &mut self.core.draw_surfaces {
                    selection.resources.settled(capability.ticket);
                }
                self.committed_inputs();
                verdict
            }
        }
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.core
            .take_work()
            .into_iter()
            .map(|work| Work {
                capability: DrawingCapability(Door::Ordinary(
                    work.capability,
                    self.incarnation.stamp().clone(),
                )),
                target: work.target,
                method: work.method,
                url: work.url,
                headers: work.headers,
                body: work.body,
                forced: work.forced,
            })
            .collect()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.core.take_cancelled()
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        if let Err(verdict) = self.drain_events() {
            return verdict;
        }
        let verdict = self.core.resize(viewport);
        if verdict == Verdict::Accepted {
            self.committed_inputs();
        }
        verdict
    }

    fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::StaleGeneration
    }

    fn refuse(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::StaleGeneration
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        Err(
            "take the Canvas 2D engine's scene and drawings together with take_canvas_revision"
                .into(),
        )
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let canonical = self.core.open(url)?;
        self.committed_inputs();
        Ok(canonical)
    }

    fn url(&self) -> String {
        self.core.url()
    }

    fn turns(&self, from: u64) -> Vec<Turn> {
        self.core.turns(from)
    }

    fn next_turn_index(&self) -> u64 {
        self.core.next_turn_index()
    }
    fn forget_turns(&mut self, before: u64) {
        self.core.forget_turns(before);
    }
}

#[cfg(exact_native)]
impl<S: Answering> InsetViewport for Drawing<S> {
    fn resize_with_insets(&mut self, viewport: Viewport, insets: SafeAreaInsets) -> Verdict {
        if !host::valid(viewport) || !super::viewport::valid_insets(insets) {
            return Verdict::AppRefused;
        }
        if self.core.viewport == viewport && self.core.held_insets() == insets {
            return Verdict::Idle;
        }
        if let Err(verdict) = self.drain_events() {
            return verdict;
        }
        let verdict = self.core.interim().stage_viewport(viewport, insets);
        if verdict == Verdict::Accepted {
            self.since_layout = None;
            self.committed_inputs();
        }
        verdict
    }
}

impl<S: Answering> Draws for Drawing<S> {
    fn take_draws(&mut self) -> Result<Vec<DrawRequest<Self::Capability>>, String> {
        self.refresh()?;
        if self.waits_after_refusal() {
            return Ok(vec![]);
        }
        let Some(runner) = &self.core.runner else {
            return Ok(vec![]);
        };
        self.draws.take(
            self.core.scene.session(),
            self.incarnation.stamp(),
            self.scale,
            runner.now_ms(),
            #[cfg(exact_app_calls)]
            &self
                .core
                .draw_surfaces
                .as_ref()
                .expect("selected drawing engine")
                .resources,
        )
    }

    fn take_draw_retirements(&mut self) -> Vec<u64> {
        self.draws.retirements()
    }

    fn draw_failure(&self, node: Node) -> Option<&DrawFailure> {
        let key = self.core.runner.as_ref()?.kernel().node(node)?.key;
        self.draws.failure(key)
    }

    fn acknowledge_canvas(&mut self, shown: &CanvasAcknowledgement) -> Verdict {
        self.settle_canvas(shown, |core, stamp| {
            core.interim()
                .acknowledge_dialog_scene(
                    Publisher::Canvas,
                    stamp,
                    dialog_presentation::DialogReceipt::Silent,
                )
                .map(drop)
        })
        .map_or_else(|verdict| verdict, |()| Verdict::Accepted)
    }

    fn refuse_canvas(&mut self, shown: &CanvasAcknowledgement) -> Verdict {
        let shown = match shown.for_incarnation(&self.incarnation) {
            Ok(shown) => shown,
            Err(verdict) => return verdict,
        };
        let flight = match self.check_ack(shown) {
            Ok(flight) => flight,
            Err(verdict) => return verdict,
        };
        if let Some(scene) = flight.scene {
            let verdict = self.core.refuse_scene_revision(scene, Publisher::Canvas);
            if verdict != Verdict::Accepted {
                return verdict;
            }
        } else {
            self.whole = true;
        }
        self.flight = None;
        self.refused_whole = flight.whole_at;
        if self.refused_whole.is_none() {
            self.draws.repaint();
        }
        Verdict::Accepted
    }

    fn take_canvas_revision(&mut self) -> Result<Option<CanvasPublication>, String> {
        if self.flight.is_some() {
            return Ok(None);
        }
        self.refresh()?;
        if self.waits_after_refusal() {
            return Ok(None);
        }
        #[cfg(exact_canvas_images)]
        if self.waiting_on_canvas_mount() {
            return Ok(None);
        }
        let revision = self
            .issued
            .checked_add(1)
            .ok_or("canvas revisions exhausted; reopen the session")?;
        // A refused drawing-only delta did not have a flight in the core producer.
        let whole = if self.whole {
            let tables = self
                .core
                .walk()?
                .ok_or("open the app before republishing")?;
            exact_scene::Producer::new(self.core.scene.session(), 1)?.next(tables)?
        } else {
            None
        };
        let core = self.core.take_scene_revision(Publisher::Canvas)?;
        let scene_ack = core.as_ref().map(|scene| {
            let h = scene.header;
            self.scene = Some(SceneHead {
                header: h,
                roots: scene.children[..h.roots as usize].to_vec(),
            });
            Acknowledgement::new(h.session, h.revision, h.generation)
        });
        let mut scene = match whole.or(core) {
            Some(scene) => scene,
            None if self.draws.ready() => {
                let last = self
                    .scene
                    .as_ref()
                    .ok_or("publish the canvas nodes before their lists")?;
                // A drawing-only delta shares the last scene's roots and changes no scene row.
                Revision {
                    header: exact_scene::Header {
                        whole: 0,
                        tables: 0,
                        ..last.header
                    },
                    children: last.roots.clone(),
                    ..Revision::default()
                }
            }
            None => return Ok(None),
        };
        self.whole = false;
        scene.header.revision = revision;
        scene.header.generation = self.scene_generation();
        if scene.header.whole == 0 {
            scene.header.base = self.shown.map_or(0, |stamp| stamp.outer);
        }
        let drawings = self.draws.publish(
            self.core.scene.session(),
            self.incarnation.stamp(),
            self.scale,
            revision,
        );
        self.issued = revision;
        let inner = self
            .scene
            .as_ref()
            .expect("published the core scene")
            .header
            .revision;
        self.flight = Some(Flight {
            stamp: PublicationStamp {
                outer: revision,
                inner,
            },
            scene: scene_ack,
            whole_at: (scene.header.whole != 0)
                .then(|| self.input_stamp())
                .flatten(),
        });
        let h = scene.header;
        Ok(Some(CanvasPublication {
            scene,
            drawings,
            acknowledgement: CanvasAcknowledgement::new(
                &self.incarnation,
                Acknowledgement::new(h.session, h.revision, h.generation),
            ),
        }))
    }
}

impl<S: Answering> Calls for Drawing<S> {
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        self.core
            .take_calls()
            .into_iter()
            .map(|call| Call {
                capability: DrawingCapability(Door::Ordinary(
                    call.capability,
                    self.incarnation.stamp().clone(),
                )),
                target: call.target,
                source: call.source,
                args: call.args,
            })
            .collect()
    }
}

impl<S: Answering> Deadlines for Drawing<S> {
    fn live_clock(&mut self, now_ms: Box<dyn FnMut() -> f64>) -> Verdict {
        self.core.live_clock(now_ms)
    }

    fn deadline(&self) -> Option<Deadline> {
        self.core.deadline()
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.core.armed_deadline()
    }

    fn post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        self.core.post_deadline(arm, now_ms)
    }
}

#[cfg(test)]
#[path = "drawing_tests.rs"]
mod tests;

#[cfg(exact_canvas_images)]
#[path = "drawing_images.rs"]
mod images;

impl<S: Answering> lifecycle::LifecycleCore for Drawing<S> {
    type Source = S;

    fn core(&mut self) -> &mut Interim<S> {
        self
    }

    fn apply_posted_viewport(&mut self, viewport: Viewport) -> Verdict {
        let verdict = self.core.interim().resize_at_recorded_key(viewport, None).0;
        if verdict == Verdict::Accepted {
            self.committed_inputs();
        }
        verdict
    }
}

impl<S: Answering> Draws for Lifecycle<Drawing<S>> {
    fn take_draws(&mut self) -> Result<Vec<DrawRequest<Self::Capability>>, String> {
        if self.suspended() {
            return Ok(Vec::new());
        }
        self.engine.take_draws()
    }

    fn take_draw_retirements(&mut self) -> Vec<u64> {
        self.engine.take_draw_retirements()
    }

    fn draw_failure(&self, node: Node) -> Option<&DrawFailure> {
        self.engine.draw_failure(node)
    }

    fn take_canvas_revision(&mut self) -> Result<Option<CanvasPublication>, String> {
        self.engine.take_canvas_revision()
    }

    fn acknowledge_canvas(&mut self, shown: &CanvasAcknowledgement) -> Verdict {
        let verdict = self.engine.acknowledge_canvas(shown);
        self.presented |= verdict == Verdict::Accepted;
        verdict
    }

    fn refuse_canvas(&mut self, shown: &CanvasAcknowledgement) -> Verdict {
        self.engine.refuse_canvas(shown)
    }
}

#[cfg(exact_native)]
impl<S: Answering> Lifecycle<Drawing<S>> {
    pub fn acknowledge_canvas_dialogs(
        &mut self,
        shown: &CanvasAcknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        let commands = self.engine.acknowledge_canvas_dialogs(shown)?;
        self.presented = true;
        Ok(commands)
    }
}
