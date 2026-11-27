//! Commands follow the scene's acknowledgement and the platform's observed transitions.
use super::*;
use exact_kernel::{NodeKey, PropId};
#[cfg(exact_native)]
use exact_scene::{Dialog, NativeEvent, Table, Target};
use std::collections::BTreeSet;
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};
type PublishDialogs<S> = fn(&mut Interim<S>, Publisher) -> Result<Option<Revision>, String>;
pub(super) type GuardedNext<S> = fn(
    &Runner<S>,
    &dyn DialogCarrier<S>,
    &mut host::Host,
    &Facts,
) -> Result<Option<Revision>, String>;
type SettleDialogs<S> =
    fn(&mut Interim<S>, Publisher, Acknowledgement, DialogReceipt) -> Vec<DialogCommand>;
type Guard = (u32, u32, NodeKey);
type NavigationCoverage = (BTreeSet<u32>, BTreeSet<u32>);
#[cfg(exact_native)]
type PopoverReader = fn(&Kernel, &exact_kernel::NodeRef<'_>) -> (bool, Option<Node>);
type ImageGuard<S> = fn(&Interim<S>, &mut dyn FnMut(Option<&dyn Fn(u32, u32) -> bool>));
type GuardProjection<S> = for<'a> fn(
    &'a Runner<S>,
    &'a dyn DialogCarrier<S>,
    &host::Host,
    &Facts,
) -> guards::GuardReading<'a, S>;
type PublishedGuard<S> = fn(&Interim<S>, u32, u32) -> Option<Guard>;

#[doc(hidden)]
#[cfg(exact_native)]
pub struct DialogScene<'a> {
    pub generation_of_dialog: &'a dyn Fn(Node) -> Option<u32>,
    #[cfg(debug_assertions)]
    pub count_rows: &'a dyn Fn() -> usize,
    pub back: Option<(u32, u32)>,
}

#[doc(hidden)]
#[cfg(exact_native)]
pub struct DialogDelta<'a> {
    pub stamp: Acknowledgement,
    pub whole: bool,
    pub effect_only: bool,
    pub removals: &'a mut dyn ExactSizeIterator<Item = (Node, bool, bool, bool)>,
    pub nodes: &'a mut dyn ExactSizeIterator<Item = (Node, u32)>,
    pub invocations: &'a mut dyn ExactSizeIterator<Item = (Node, Node, u32)>,
}

#[doc(hidden)]
#[cfg(exact_native)]
pub struct DialogBatch {
    publisher: Publisher,
    commands: Vec<(usize, DialogCommand, NodeKey)>,
    commands_end: usize,
    effect: bool,
    visit: ShownVisit,
}

#[cfg(exact_native)]
impl DialogBatch {
    pub fn needs_revision(&self) -> bool {
        self.effect
    }
}

/// Authority shared by the selected engine and its image publisher.
#[doc(hidden)]
#[derive(Clone)]
pub struct CompanionDialogs(Rc<CompanionAuthority>);

struct CompanionAuthority {
    session: u64,
    generation: u32,
    pending: Cell<Option<Acknowledgement>>,
    receipt: Cell<Option<(Acknowledgement, DialogReceipt)>>,
    retired: Cell<bool>,
    #[cfg(debug_assertions)]
    seed_receipt: Cell<bool>,
}

impl CompanionAuthority {
    fn publisher(&self) -> Publisher {
        Publisher::Image(self.generation)
    }
}

impl CompanionDialogs {
    pub fn generation(&self) -> u32 {
        self.0.generation
    }

    pub fn retired(&self) -> bool {
        self.0.retired.get()
    }

    pub fn acknowledged(&self, stamp: Acknowledgement) {
        self.record(stamp, DialogReceipt::Silent);
    }

    #[cfg(exact_native)]
    pub fn applied(&self, stamp: Acknowledgement) {
        self.record(stamp, DialogReceipt::Applied);
    }

    pub fn refused(&self, stamp: Acknowledgement) {
        self.record(stamp, DialogReceipt::Refused);
    }

    fn record(&self, stamp: Acknowledgement, receipt: DialogReceipt) {
        let foreign = stamp.generation != self.generation();
        #[cfg(debug_assertions)]
        let foreign = foreign && !self.0.seed_receipt.get();
        if self.retired()
            || stamp.session != self.0.session
            || foreign
            || self
                .0
                .pending
                .get()
                .is_none_or(|pending| pending.revision != stamp.revision)
            || self.0.receipt.get().is_some()
        {
            return;
        }
        self.0.receipt.set(Some((stamp, receipt)));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogReceipt {
    #[cfg(exact_native)]
    Applied,
    Silent,
    Refused,
}

pub(super) trait DialogCarrier<S: Answering> {
    fn hooks(&self) -> &DialogHooks<S>;
    fn publication(&self) -> &DialogPublication;
    fn publication_mut(&mut self) -> &mut DialogPublication;
    #[cfg(exact_native)]
    fn command_guarded_next(&self) -> Option<GuardedNext<S>>;
}

#[cfg(exact_native)]
#[path = "dialog_carrier.rs"]
mod carrier;
#[cfg(exact_native)]
use carrier::SelectedDialogs;
/// Runs an authored Back guard's action for a native Back.
pub(super) type BackGuard<S> = fn(&mut Interim<S>, Publisher) -> Option<Verdict>;

pub(super) struct DialogHooks<S: Answering> {
    #[cfg(exact_native)]
    pub(super) enable: fn(&mut Runner<S>),
    pub(super) publish: PublishDialogs<S>,
    #[cfg(exact_native)]
    popover_reader: PopoverReader,
    pub(super) back_projection: Option<GuardProjection<S>>,
    pub(super) back: Option<BackGuard<S>>,
    image_guard: Option<ImageGuard<S>>,
    published_guard: Option<PublishedGuard<S>>,
    #[cfg(exact_native)]
    pub(super) diagnostic: fn(&mut Runner<S>) -> Option<String>,
    #[cfg(exact_native)]
    pub(super) observe: fn(&mut Interim<S>, Publisher, Target, NativeEvent, u64, String) -> Verdict,
    #[cfg(exact_native)]
    pub(super) attempt_navigation: fn(&mut Interim<S>, Publisher, u64, u32) -> Verdict,
    #[cfg(exact_native)]
    pub(super) image_navigation:
        fn(&mut Interim<S>, Publisher, Observation, &[u8]) -> Option<Verdict>,
    settle: SettleDialogs<S>,
    #[cfg(exact_native)]
    prepare:
        fn(&mut DialogPublication, Publisher, &Runner<S>, &DialogScene, ShownVisit) -> DialogBatch,
    #[cfg(exact_native)]
    register:
        fn(&mut Interim<S>, &CompanionDialogs, &DialogScene, Option<DialogDelta>, DialogBatch),
    reconcile: fn(&mut Interim<S>, Publisher),
    pub(super) discard: fn(&mut Interim<S>),
}

// Place publisher state and the companion reference at fixed offsets for image links.
#[repr(C)]
#[derive(Default)]
pub(super) struct DialogPublication {
    core: PublisherState,
    image: Option<PublisherState>,
    companion: Option<Weak<CompanionAuthority>>,
    #[cfg(exact_native)]
    expected: Vec<(Node, Presentation)>,
    #[cfg(exact_native)]
    commands: bool,
    back: bool,
    #[cfg(exact_native)]
    navigation: bool,
    #[cfg(debug_assertions)]
    #[cfg(exact_native)]
    work: [usize; 2],
    #[cfg(debug_assertions)]
    delivery_work: std::cell::Cell<[usize; 6]>,
    #[cfg(all(exact_native, debug_assertions))]
    close_stack_reads: Cell<usize>,
    #[cfg(debug_assertions)]
    #[cfg(exact_native)]
    navigation_work: Cell<[usize; 4]>,
    #[cfg(debug_assertions)]
    seed_walk: bool,
    #[cfg(debug_assertions)]
    seed_ancestor: Option<&'static str>,
}

#[derive(Default)]
struct PublisherState {
    publisher: Publisher,
    flight: Option<DialogFlight>,
    shown: ShownVisit,
    #[cfg(exact_native)]
    invocations: Invocations,
    acknowledged: Option<Acknowledgement>,
    #[cfg(exact_native)]
    held_nodes: BTreeMap<Node, u32>,
    #[cfg(exact_native)]
    completed_navigation: BTreeSet<u32>,
}

#[derive(Default)]
#[cfg(exact_native)]
struct Invocations {
    shown: Option<Acknowledgement>,
    current: BTreeMap<Node, Transition>,
    previous: Option<(Acknowledgement, InvocationBefore)>,
}

// A delta keeps only the rows it replaced. A whole revision can move the old map.
#[cfg(exact_native)]
enum InvocationBefore {
    Delta(BTreeMap<Node, Option<Transition>>),
    Whole(BTreeMap<Node, Transition>),
}

#[cfg(exact_native)]
impl Invocations {
    fn acknowledge(
        &mut self,
        stamp: Acknowledgement,
        whole: bool,
        mut changes: BTreeMap<Node, Option<Transition>>,
    ) {
        let before = if whole {
            let before = std::mem::take(&mut self.current);
            self.current.extend(
                changes
                    .into_iter()
                    .filter_map(|(node, value)| value.map(|value| (node, value))),
            );
            InvocationBefore::Whole(before)
        } else {
            for (&node, value) in &mut changes {
                *value = match value.take() {
                    Some(value) => self.current.insert(node, value),
                    None => self.current.remove(&node),
                };
            }
            InvocationBefore::Delta(changes)
        };
        self.previous = self
            .shown
            .replace(stamp)
            .filter(|shown| shown.generation == stamp.generation)
            .map(|shown| (shown, before));
    }

    fn holds(&self, revision: u64) -> bool {
        self.shown.is_some_and(|stamp| stamp.revision == revision)
            || self
                .previous
                .as_ref()
                .is_some_and(|(shown, _)| shown.revision == revision)
    }

    fn at(
        &self,
        revision: u64,
        node: Node,
        #[cfg(debug_assertions)] reads: &mut usize,
    ) -> Option<Transition> {
        #[cfg(debug_assertions)]
        {
            *reads += 1;
        }
        match &self.previous {
            Some((shown, before)) if shown.revision == revision => match before {
                InvocationBefore::Delta(undo) => undo.get(&node).copied().unwrap_or_else(|| {
                    #[cfg(debug_assertions)]
                    {
                        *reads += 1;
                    }
                    self.current.get(&node).copied()
                }),
                InvocationBefore::Whole(whole) => whole.get(&node).copied(),
            },
            _ => self.current.get(&node).copied(),
        }
    }
}

#[cfg(exact_native)]
impl PublisherState {
    fn invocation_at(
        &self,
        revision: u64,
        node: Node,
        #[cfg(debug_assertions)] reads: &mut usize,
    ) -> Option<Transition> {
        let overlay = self
            .flight
            .as_ref()
            .filter(|flight| flight.stamp.revision == revision)
            .and_then(|flight| {
                #[cfg(debug_assertions)]
                {
                    *reads += 1;
                }
                flight
                    .invocations
                    .get(&node)
                    .copied()
                    .or_else(|| flight.whole.then_some(None))
            });
        overlay.unwrap_or_else(|| {
            (self.invocations.holds(revision)
                || self
                    .flight
                    .as_ref()
                    .is_some_and(|flight| flight.stamp.revision == revision))
            .then(|| {
                self.invocations.at(
                    revision,
                    node,
                    #[cfg(debug_assertions)]
                    reads,
                )
            })
            .flatten()
        })
    }
}

struct DialogFlight {
    stamp: Acknowledgement,
    publisher: Publisher,
    #[cfg(debug_assertions)]
    #[cfg(exact_native)]
    excess_work: usize,
    visit: ShownVisit,
    #[cfg(exact_native)]
    retired: Vec<(Node, u32)>,
    #[cfg(exact_native)]
    commands: Vec<(usize, DialogCommand, NodeKey)>,
    #[cfg(exact_native)]
    invocations: BTreeMap<Node, Option<Transition>>,
    #[cfg(exact_native)]
    nodes: BTreeMap<Node, Option<u32>>,
    #[cfg(exact_native)]
    completed_navigation: BTreeSet<u32>,
    #[cfg(exact_native)]
    whole: bool,
}

#[cfg(exact_native)]
#[path = "dialog_projection.rs"]
mod projection;
#[cfg(exact_native)]
use projection::{DialogPhase, Presentation, Transition};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ShownVisit {
    id: u64,
    guard: Option<Guard>,
}

impl ShownVisit {
    fn conflicts_with(self, live: Self) -> bool {
        self != live && (self.guard.is_some() || live.guard.is_some())
    }
}

impl<S: Answering> Interim<S> {
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn dialog_commands_selected(&self) -> bool {
        self.dialogs
            .as_ref()
            .is_some_and(|carrier| carrier.publication().commands)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn dialog_publisher_seeded(&self, check: &str) -> bool {
        #[cfg(all(exact_native, debug_assertions))]
        return self.dialog_publisher_seed == Some(check);
        #[cfg(not(all(exact_native, debug_assertions)))]
        {
            let _ = check;
            false
        }
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn seed_dialog_publisher(&mut self, check: &'static str) {
        self.dialog_publisher_seed = Some(check);
        if matches!(
            check,
            "numeric ancestor" | "covered ancestor" | "inert guard"
        ) {
            if let Some(carrier) = &mut self.dialogs {
                carrier.publication_mut().seed_ancestor = Some(check);
            }
        }
        if let Some(scope) = self
            .dialogs
            .as_ref()
            .and_then(|carrier| carrier.publication().companion.as_ref())
            .and_then(Weak::upgrade)
        {
            scope.seed_receipt.set(check == "receipt");
        }
    }

    #[doc(hidden)]
    #[inline(always)]
    #[cfg(exact_native)]
    pub fn dialog_popover_reader(&self) -> Option<PopoverReader> {
        let carrier = self.dialogs.as_ref()?;
        carrier
            .publication()
            .commands
            .then(|| carrier.hooks().popover_reader)
    }

    /// Each selected companion has a generation of its own, including across reopen.
    #[doc(hidden)]
    pub fn open_companion_dialogs(
        &mut self,
        session: u64,
    ) -> Result<Option<CompanionDialogs>, String> {
        let Some(carrier) = self.dialogs.as_mut() else {
            return Ok(None);
        };
        if self.scene.session() != session {
            return Err("use the image publisher for this engine's session".into());
        }
        let publication = carrier.publication_mut();
        if publication
            .companion
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some()
        {
            return Err("reuse this engine's selected image publisher".into());
        }
        #[cfg(exact_native)]
        let generation = publication_generation(session)?;
        #[cfg(not(exact_native))]
        let generation = 1;
        let companion = Rc::new(CompanionAuthority {
            session,
            generation,
            pending: Cell::new(None),
            receipt: Cell::new(None),
            retired: Cell::new(false),
            #[cfg(debug_assertions)]
            seed_receipt: Cell::new(false),
        });
        publication.image = Some(PublisherState {
            publisher: companion.publisher(),
            ..PublisherState::default()
        });
        publication.companion = Some(Rc::downgrade(&companion));
        Ok(Some(CompanionDialogs(companion)))
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn owns_companion_dialogs(&self, companion: &CompanionDialogs) -> bool {
        let Some(carrier) = &self.dialogs else {
            return false;
        };
        let Some(active) = &carrier.publication().companion else {
            return false;
        };
        active.as_ptr() == Rc::as_ptr(&companion.0)
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn image_guard(&self) -> Option<ImageGuard<S>> {
        self.runner.as_ref()?;
        self.dialogs.as_deref()?.hooks().image_guard
    }

    /// Publish the base companion's guard with its own revision.
    #[doc(hidden)]
    #[cfg(not(exact_native))]
    pub fn publish_companion_back<R>(
        &mut self,
        scope: &CompanionDialogs,
        back: Option<(u32, u32)>,
        publish: impl FnOnce(bool) -> Result<(R, Option<Acknowledgement>), String>,
    ) -> Result<R, String> {
        let publisher = scope.0.publisher();
        let reconcile = self.dialogs.as_ref().unwrap().hooks().reconcile;
        reconcile(self, publisher);
        if !self.owns_companion_dialogs(scope) || scope.retired() {
            return Err("use the selected image publisher for Back".into());
        }
        let visit = self.read_published_visit(back);
        let state = self
            .dialogs
            .as_mut()
            .unwrap()
            .publication_mut()
            .state_mut(publisher)
            .ok_or("use the selected image publisher for Back")?;
        let free = state.flight.is_none();
        let (revision, stamp) = publish(free && state.shown.conflicts_with(visit))?;
        if let Some(stamp) = stamp.filter(|_| free) {
            scope.0.pending.set(Some(stamp));
            state.flight = Some(DialogFlight {
                stamp,
                publisher,
                visit,
            });
        }
        Ok(revision)
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn run_image_input(&mut self, scope: Option<&CompanionDialogs>) -> Verdict {
        let publisher = match scope {
            Some(scope) if self.owns_companion_dialogs(scope) && !scope.retired() => {
                scope.0.publisher()
            }
            Some(_) => return Verdict::StaleGeneration,
            None => return Verdict::OutOfOrder,
        };
        self.run_posted(Self::input_event, publisher)
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn prepare_companion_dialogs(
        &mut self,
        scope: &CompanionDialogs,
        scene: &DialogScene<'_>,
    ) -> Option<DialogBatch> {
        if !self.owns_companion_dialogs(scope) {
            return None;
        }
        let publisher = scope.0.publisher();
        let hooks = self.dialogs.as_ref()?.hooks();
        let (reconcile, prepare) = (hooks.reconcile, hooks.prepare);
        reconcile(self, publisher);
        let visit = self.read_published_visit(scene.back);
        let publication = self.dialogs.as_mut()?.publication_mut();
        let runner = self.runner.as_ref()?;
        publication
            .state(publisher)?
            .flight
            .is_none()
            .then(|| prepare(publication, publisher, runner, scene, visit))
    }

    #[doc(hidden)]
    #[inline(always)]
    #[cfg(exact_native)]
    pub fn publish_companion_dialogs(
        &mut self,
        scope: &CompanionDialogs,
        scene: &DialogScene<'_>,
        delta: Option<DialogDelta<'_>>,
        batch: DialogBatch,
    ) {
        if let Some(carrier) = &self.dialogs {
            (carrier.hooks().register)(self, scope, scene, delta, batch);
        }
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn release_companion_dialogs(&mut self, shown: Acknowledgement) -> Vec<DialogCommand> {
        let Some(scope) = self
            .dialogs
            .as_ref()
            .and_then(|carrier| carrier.publication().companion.as_ref())
            .and_then(Weak::upgrade)
        else {
            return Vec::new();
        };
        let Some(pending) = scope.pending.get() else {
            return Vec::new();
        };
        if shown.session != scope.session
            || (Publisher::Image(shown.generation) != scope.publisher()
                && !self.dialog_publisher_seeded("release"))
            || pending.revision != shown.revision
            || scope.receipt.get() != Some((pending, DialogReceipt::Applied))
        {
            return Vec::new();
        }
        self.settle_dialog_publication(scope.publisher(), pending, DialogReceipt::Applied)
    }

    pub(super) fn acknowledge_dialog_scene(
        &mut self,
        publisher: Publisher,
        shown: Acknowledgement,
        receipt: DialogReceipt,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        match self.acknowledge_scene_revision(publisher, shown) {
            Verdict::Accepted => Ok(self.settle_dialog_publication(publisher, shown, receipt)),
            verdict => Err(verdict),
        }
    }

    #[cfg(exact_canvas_draw)]
    #[cfg(exact_native)]
    pub(super) fn has_dialog_commands_pending(&self) -> bool {
        self.dialog_commands_selected()
            && self.runner.as_ref().is_some_and(|runner| {
                runner
                    .dialog_commands()
                    .1
                    .is_some_and(|commands| !commands.is_empty())
            })
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn update_presented_dialogs(&mut self, open: &[Node]) {
        if let Some(runner) = &mut self.runner {
            runner.top_layer(open);
        }
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed_dialog_walk(&mut self, seed: bool) {
        #[cfg(exact_native)]
        if self.dialog_commands_selected() {
            self.runner.as_mut().unwrap().seed_dialog_walk(seed);
        }
        self.dialogs.as_mut().unwrap().publication_mut().seed_walk = seed;
    }

    /// Counts command checks, expectation updates, removals, invocation row operations,
    /// guard candidates and their ancestor visits, including failed attempts.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn take_image_navigation_work(&self) -> [usize; 4] {
        self.dialogs.as_ref().map_or([0; 4], |carrier| {
            carrier.publication().navigation_work.take()
        })
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn take_dialog_delivery_work(&mut self) -> [usize; 6] {
        self.dialogs
            .as_ref()
            .map_or([0; 6], |carrier| carrier.publication().delivery_work.take())
    }

    /// Development counts for projected operations, id candidates, ancestors, effects read
    /// and revisions made to carry an effect alone.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn take_dialog_work(&mut self) -> [usize; 5] {
        let [ops, ids, ancestors] = self.runner.as_mut().unwrap().take_dialog_work();
        let [effects, revisions] = self.dialogs.as_mut().map_or([0; 2], |carrier| {
            std::mem::take(&mut carrier.publication_mut().work)
        });
        [ops, ids, ancestors, effects, revisions]
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn take_dialog_calls(&mut self) -> [usize; 3] {
        self.runner.as_mut().unwrap().take_dialog_calls()
    }

    #[cfg(exact_native)]
    fn publish_dialog_commands(
        &mut self,
        publisher: Publisher,
    ) -> Result<Option<Revision>, String> {
        let next = self.dialogs.as_ref().unwrap().command_guarded_next();
        let revision = self.next_scene_revision(next)?;
        let Some(runner) = &self.runner else {
            return Ok(revision);
        };
        let publication = self.dialogs.as_ref().unwrap().publication();
        if publication
            .state(publisher)
            .is_none_or(|state| state.flight.is_some())
        {
            return Ok(revision);
        }
        let snapshot = self.scene.snapshot();
        let back = next
            .and_then(|_| snapshot.entry(self.at.top))
            .filter(|entry| entry.back_guarded() && !snapshot.inert(entry.node))
            .map(|entry| (entry.node, entry.outlet));
        let visit = self.read_published_visit(back);
        let publication = self.dialogs.as_mut().unwrap().publication_mut();
        let facts = DialogScene {
            generation_of_dialog: &|node| dialog_node(snapshot, node),
            #[cfg(debug_assertions)]
            count_rows: &|| snapshot.tables().items.len(),
            back,
        };
        let batch = publication.prepare(publisher, runner, &facts, visit);
        let commands_end = batch.commands_end;
        let effect = batch.needs_revision();
        let effect_only = revision.is_none() && effect;
        let revision = match revision {
            None if effect_only => Some(self.scene.effect_revision()?),
            revision => revision,
        };
        if let Some(revision) = &revision {
            let h = revision.header;
            let stamp = Acknowledgement::new(h.session, h.revision, h.generation);
            let snapshot = self.scene.snapshot();
            let facts = DialogScene {
                generation_of_dialog: &|node| dialog_node(snapshot, node),
                #[cfg(debug_assertions)]
                count_rows: &|| snapshot.tables().items.len(),
                back,
            };
            let delta = DialogDelta {
                stamp,
                whole: h.whole != 0,
                effect_only,
                removals: &mut revision.removals.iter().map(|r| {
                    (
                        r.key as Node,
                        r.table == Table::Node as u32 || r.table == Table::Dialog as u32,
                        r.table == Table::Node as u32 || r.table == Table::Invocation as u32,
                        r.table == Table::Node as u32,
                    )
                }),
                nodes: &mut revision.nodes.iter().map(|row| (row.node, row.generation)),
                invocations: &mut revision
                    .invocations
                    .iter()
                    .map(|r| (r.node, r.target, r.command)),
            };
            publication.register(&facts, delta, batch);
        }
        if publication.commands {
            self.runner
                .as_mut()
                .unwrap()
                .release_dialog_commands_before(commands_end);
        }
        Ok(revision)
    }

    #[cfg(exact_native)]
    fn register_dialog_publication(
        &mut self,
        scope: &CompanionDialogs,
        scene: &DialogScene<'_>,
        delta: Option<DialogDelta<'_>>,
        batch: DialogBatch,
    ) {
        if !self.admit_companion_publication(scope, batch.publisher, delta.as_ref()) {
            return;
        }
        let seed = self.dialog_publisher_seeded("batch cut");
        let publication = self.dialogs.as_mut().unwrap().publication_mut();
        let runner = self.runner.as_mut().unwrap();
        let (released, _) = runner.dialog_commands();
        let commands_end = batch.commands_end;
        if let Some(delta) = delta {
            let mut batch = batch;
            batch
                .commands
                .retain(|(position, _, _)| *position >= released);
            publication.register(scene, delta, batch);
        }
        if publication.commands {
            runner.release_dialog_commands_before(if seed { usize::MAX } else { commands_end });
        }
    }

    #[cfg(exact_native)]
    fn admit_companion_publication(
        &self,
        scope: &CompanionDialogs,
        publisher: Publisher,
        delta: Option<&DialogDelta<'_>>,
    ) -> bool {
        if !self.owns_companion_dialogs(scope)
            || publisher != scope.0.publisher()
            || scope.0.pending.get().is_some()
        {
            return false;
        }
        if let Some(delta) = delta {
            if delta.stamp.generation != scope.generation()
                || delta.stamp.session != scope.0.session
            {
                return false;
            }
            scope.0.pending.set(Some(delta.stamp));
        }
        true
    }

    #[doc(hidden)]
    pub fn presented_visit(&self) -> u64 {
        self.at.top
    }

    fn reconcile_companion_dialogs(&mut self, publisher: Publisher) {
        let publication = self.dialogs.as_ref().unwrap().publication();
        let pending = publication
            .companion
            .as_ref()
            .and_then(Weak::upgrade)
            .filter(|scope| scope.publisher() == publisher)
            .and_then(|scope| scope.receipt.get());
        if let Some((stamp, receipt)) = pending {
            #[cfg(exact_native)]
            if receipt == DialogReceipt::Applied && !self.dialog_publisher_seeded("applied batch") {
                return;
            }
            self.settle_dialog_publication(publisher, stamp, receipt);
        }
    }

    #[cfg(exact_native)]
    fn discard_replayed_dialogs(&mut self) {
        let dialogs = self.dialogs.as_mut().unwrap().publication_mut();
        #[cfg(exact_native)]
        if !dialogs.commands {
            let generation =
                publication_generation(self.scene.session()).expect("a new replay generation");
            self.scene.restart_generation(generation);
        }
        #[cfg(exact_native)]
        if let Some(runner) = &mut self.runner {
            runner.release_dialog_commands();
            runner.top_layer(&[]);
        }
        if let Some(companion) = dialogs.companion.take().and_then(|scope| scope.upgrade()) {
            companion.retired.set(true);
        }
        #[cfg(exact_native)]
        {
            dialogs.expected = Vec::new();
        }
        dialogs.core = PublisherState {
            publisher: dialogs.core.publisher,
            ..PublisherState::default()
        };
        dialogs.image = None;
        self.scene.republish_after_replay();
    }

    pub(super) fn settle_dialog_publication(
        &mut self,
        publisher: Publisher,
        shown: Acknowledgement,
        receipt: DialogReceipt,
    ) -> Vec<DialogCommand> {
        let Some(carrier) = &self.dialogs else {
            return Vec::new();
        };
        (carrier.hooks().settle)(self, publisher, shown, receipt)
    }

    #[cfg(exact_native)]
    fn settle_selected_dialogs(
        &mut self,
        publisher: Publisher,
        shown: Acknowledgement,
        receipt: DialogReceipt,
    ) -> Vec<DialogCommand> {
        let dialogs = self.dialogs.as_mut().unwrap().publication_mut();
        let scope = dialogs
            .companion
            .as_ref()
            .and_then(Weak::upgrade)
            .filter(|scope| scope.publisher() == publisher);
        #[cfg(exact_native)]
        let commands = dialogs.commands;
        let Some(state) = dialogs.state_mut(publisher) else {
            return Vec::new();
        };
        let Some(flight) = state
            .flight
            .take_if(|flight| flight.publisher == publisher && flight.stamp == shown)
        else {
            return Vec::new();
        };
        if let Some(scope) = scope {
            scope.pending.set(None);
            scope.receipt.set(None);
        }
        if matches!(receipt, DialogReceipt::Refused) {
            return Vec::new();
        }
        state.shown = flight.visit;
        state.acknowledged = Some(shown);
        #[cfg(not(exact_native))]
        return Vec::new();
        #[cfg(exact_native)]
        {
            #[cfg(debug_assertions)]
            let navigation_updates = flight.nodes.len()
                + if flight.whole {
                    state.held_nodes.len()
                } else {
                    0
                };
            state.completed_navigation = flight.completed_navigation;
            if flight.whole {
                state.held_nodes.clear();
            }
            for (node, generation) in flight.nodes {
                if let Some(generation) = generation {
                    state.held_nodes.insert(node, generation);
                } else {
                    state.held_nodes.remove(&node);
                }
            }
            if commands {
                let invocations = &mut state.invocations;
                #[cfg(debug_assertions)]
                let rows = flight.invocations.len()
                    + invocations
                        .previous
                        .as_ref()
                        .map_or(0, |(_, before)| match before {
                            InvocationBefore::Delta(undo) => undo.len(),
                            InvocationBefore::Whole(whole) => whole.len(),
                        });
                invocations.acknowledge(shown, flight.whole, flight.invocations);
                #[cfg(debug_assertions)]
                dialogs.delivery_work.update(|mut work| {
                    work[3] += rows;
                    work
                });
            }
            #[cfg(debug_assertions)]
            dialogs.navigation_work.update(|mut work| {
                work[1] += navigation_updates;
                work
            });
            for (node, generation) in flight.retired {
                if let Some(index) = dialogs
                    .expected
                    .iter()
                    .position(|(id, entry)| *id == node && entry.generation == generation)
                {
                    dialogs.expected.swap_remove(index);
                }
            }
            if matches!(receipt, DialogReceipt::Silent) {
                return Vec::new();
            }
            #[cfg(debug_assertions)]
            dialogs.delivery_work.update(|mut work| {
                work[0] += flight.commands.len() + flight.excess_work;
                work
            });
            flight
                .commands
                .into_iter()
                .filter_map(|(_, command, key)| {
                    let open = command.action == DialogAction::ShowModal;
                    if dialogs.is_open(command.target, key.generation) == open {
                        return None;
                    }
                    let stamp = (publisher, shown.revision);
                    if !open {
                        if let Some(runner) = &self.runner {
                            #[cfg(debug_assertions)]
                            let reads = Cell::new(flight.excess_work);
                            for (node, generation) in runner.presented_above(
                                key,
                                #[cfg(debug_assertions)]
                                &reads,
                            ) {
                                dialogs.advance(
                                    Transition {
                                        node,
                                        generation,
                                        open,
                                    },
                                    stamp,
                                    true,
                                );
                            }
                            #[cfg(debug_assertions)]
                            dialogs.close_stack_reads.update(|n| n + reads.get());
                        }
                    }
                    dialogs.advance(
                        Transition {
                            node: command.target,
                            generation: key.generation,
                            open,
                        },
                        stamp,
                        true,
                    );
                    Some(command)
                })
                .collect()
        }
    }

    #[doc(hidden)]
    #[cfg(all(exact_native, debug_assertions))]
    pub fn take_close_stack_reads(&self) -> usize {
        self.dialogs
            .as_ref()
            .unwrap()
            .publication()
            .close_stack_reads
            .take()
    }

    #[cfg(exact_canvas_draw)]
    #[cfg(exact_native)]
    pub(super) fn canvas_invocation_at(&self, revision: u64, node: Node) -> bool {
        let Some(state) = self
            .dialogs
            .as_ref()
            .and_then(|carrier| carrier.publication().state(Publisher::Canvas))
        else {
            return false;
        };
        state
            .invocation_at(
                revision,
                node,
                #[cfg(debug_assertions)]
                &mut 0,
            )
            .is_some()
    }

    #[cfg(exact_native)]
    fn observe_dialog_event(
        &mut self,
        publisher: Publisher,
        target: Target,
        kind: NativeEvent,
        request: u64,
        value: String,
    ) -> Verdict {
        if !self.accepts_input_publisher(publisher) {
            return Verdict::OutOfOrder;
        }
        if !matches!(kind, NativeEvent::Activate | NativeEvent::Close)
            || !self.dialogs.as_ref().unwrap().publication().commands
        {
            return self.dispatch_native(target, kind, request, value);
        }
        let publisher = if self.dialog_publisher_seeded("lookup") {
            Publisher::Ordinary
        } else {
            publisher
        };
        self.reconcile_companion_dialogs(publisher);
        let dialogs = self.dialogs.as_ref().unwrap().publication();
        let Some(state) = dialogs.state(publisher) else {
            return Verdict::Dropped;
        };
        let invocations = &state.invocations;
        let flight = state.flight.as_ref().filter(|flight| {
            flight.publisher == publisher && flight.stamp.revision == target.revision
        });
        let stamp = (publisher, target.revision);
        let dismissal = (kind == NativeEvent::Close)
            .then(|| dialogs.presentation(target.node).copied())
            .flatten()
            .filter(|entry| entry.generation == target.generation);
        let completes_command =
            dismissal.is_some_and(|entry| entry.phase == DialogPhase::Closing(Some(stamp)));
        let held = flight.is_some() || invocations.holds(target.revision);
        #[cfg(debug_assertions)]
        if !held && kind == NativeEvent::Close {
            dialogs.delivery_work.update(|mut work| {
                work[3] += 1;
                work
            });
        }
        if !held && !completes_command {
            self.at.refusal = Some(format!(
                "native {kind:?} revision {} is retired or was never published. Post a target from a held revision.",
                target.revision,
            ));
            return Verdict::Dropped;
        }
        if kind == NativeEvent::Close {
            if (dismissal.is_some_and(|entry| entry.phase == DialogPhase::Dismissed)
                && !self.dialog_publisher_seeded("dismissal"))
                || (S::CAPTURES_SHOWN
                    && dismissal.is_some_and(|entry| entry.precedes_opening(stamp))
                    && !self.dialog_publisher_seeded("presentation"))
            {
                return Verdict::Dropped;
            }
            let verdict = self.dispatch_native(target, kind, request, value);
            let dialogs = self.dialogs.as_mut().unwrap().publication_mut();
            // The platform has dismissed the dialog even if the authored turn refuses.
            dialogs.dismiss(target.node, target.generation);
            return verdict;
        }
        #[cfg(debug_assertions)]
        let mut reads = 0;
        let transition = state.invocation_at(
            target.revision,
            target.node,
            #[cfg(debug_assertions)]
            &mut reads,
        );
        #[cfg(debug_assertions)]
        {
            if dialogs.seed_walk && kind == NativeEvent::Activate {
                std::hint::black_box(invocations.at(target.revision, target.node, &mut reads));
            }
            dialogs.delivery_work.update(|mut work| {
                work[3] += reads;
                work
            });
        }
        let verdict = self.dispatch_native(target, kind, request, value);
        if let Some(transition) = transition {
            let accepted_activation = verdict == Verdict::Accepted
                && self
                    .runner
                    .as_ref()
                    .and_then(|runner| runner.kernel().node(transition.node))
                    .is_some_and(|node| node.key.generation == transition.generation);
            if accepted_activation {
                self.dialogs
                    .as_mut()
                    .unwrap()
                    .publication_mut()
                    .advance(transition, stamp, false);
            }
        }
        verdict
    }
}

#[cfg(exact_native)]
pub(super) fn publication_generation(session: u64) -> Result<u32, String> {
    exact_engine_api::reply_authority::ReplyEpoch::default()
        .construction(session)
        .stamp
        .scene_generation()
}

#[cfg(exact_native)]
fn dialog_node(snapshot: &exact_scene::Snapshot, node: Node) -> Option<u32> {
    snapshot.row::<Dialog>(node)?;
    Some(snapshot.item(node)?.node.generation)
}

impl DialogPublication {
    #[cfg(exact_canvas_draw)]
    pub(super) fn claim_canvas(&mut self) {
        self.core.publisher = Publisher::Canvas;
    }

    fn state(&self, publisher: Publisher) -> Option<&PublisherState> {
        if matches!(publisher, Publisher::Image(_)) {
            self.image
                .as_ref()
                .filter(|state| state.publisher == publisher)
        } else {
            (self.core.publisher == publisher).then_some(&self.core)
        }
    }

    fn state_mut(&mut self, publisher: Publisher) -> Option<&mut PublisherState> {
        if matches!(publisher, Publisher::Image(_)) {
            self.image
                .as_mut()
                .filter(|state| state.publisher == publisher)
        } else {
            (self.core.publisher == publisher).then_some(&mut self.core)
        }
    }

    #[cfg(exact_native)]
    pub(super) fn commands_selected(&self) -> bool {
        self.commands
    }
}

#[cfg(exact_native)]
macro_rules! dialog_commands {
    ($($head:tt)*) => { $($head)* {
        fn acknowledge_dialogs(
            &mut self,
            shown: Acknowledgement,
        ) -> Result<Vec<DialogCommand>, Verdict> {
            let engine = self.interim();
            engine.acknowledge_dialog_scene(Publisher::Ordinary, shown, DialogReceipt::Applied)
        }

        fn set_presented_dialogs(&mut self, open: &[Node]) {
            self.interim().update_presented_dialogs(open);
        }
    } };
}

#[cfg(exact_native)]
dialog_commands!(impl<S: Answering> DialogCommands for Interim<S> where Interim<S>: Engine);
#[cfg(exact_native)]
dialog_commands!(impl<S: Answering> DialogCommands for Calling<S>);
#[cfg(exact_native)]
dialog_commands!(impl<const INPUTS: bool> DialogCommands for Selected<INPUTS>);

#[path = "dialog_guards.rs"]
mod guards;
#[path = "dialog_navigation.rs"]
mod navigation;
