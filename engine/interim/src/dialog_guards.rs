//! The guard reader is shared by ordinary, image and live navigation.
use super::*;

pub(crate) struct GuardReading<'a, S: Answering> {
    runner: &'a Runner<S>,
    publication: &'a DialogPublication,
    coverage: Option<NavigationCoverage>,
}

pub(super) fn project_back_guard<'a, S: Answering>(
    runner: &'a Runner<S>,
    carrier: &'a dyn DialogCarrier<S>,
    host: &host::Host,
    facts: &Facts,
) -> GuardReading<'a, S> {
    GuardReading {
        runner,
        publication: carrier.publication(),
        coverage: host
            .navigation_for_guards(0, runner.kernel(), facts)
            .map(|(_, coverage)| coverage),
    }
}

impl<S: Answering> GuardReading<'_, S> {
    pub(crate) fn enabled(&self, node: u32, outlet: u32) -> bool {
        self.resolve(node, outlet).is_some()
    }

    fn resolve(&self, node: u32, outlet: u32) -> Option<Guard> {
        enabled_back_guard(
            self.runner,
            node,
            outlet,
            self.publication,
            self.coverage.as_ref()?,
        )
    }
}

pub(super) fn next_with_back_guard<S: Answering>(
    runner: &Runner<S>,
    carrier: &dyn DialogCarrier<S>,
    host: &mut host::Host,
    facts: &Facts,
) -> Result<Option<Revision>, String> {
    let reading = project_back_guard(runner, carrier, host, facts);
    host.next(
        runner.kernel(),
        &Facts {
            back_guard: Some(&|node, outlet| reading.enabled(node, outlet)),
            ..*facts
        },
    )
}

/// Whether one node covers another, read from the settled entries.
type Covers<'a> = &'a dyn Fn(u32, u32) -> bool;

pub(super) fn project_image_guard<S: Answering>(
    engine: &Interim<S>,
    publish: &mut dyn FnMut(Option<Covers<'_>>),
) {
    let runner = engine
        .runner
        .as_ref()
        .expect("a selected image publisher has an open plan");
    let facts = engine.at.scene_facts();
    let carrier = engine
        .dialogs
        .as_deref()
        .expect("the image's Back reader was selected");
    let publication = carrier.publication();
    let coverage = std::cell::OnceCell::new();
    let enabled = |node, outlet| {
        let kernel = runner.kernel();
        let arena = kernel.arena();
        let Some(outlet_slot) = arena.slot_of(outlet) else {
            return false;
        };
        let Some(name) = arena
            .props(outlet_slot)
            .str(PropId::NavigationBack)
            .filter(|name| !name.is_empty())
        else {
            return false;
        };
        #[cfg(debug_assertions)]
        let seed_walk = publication.seed_walk;
        #[cfg(not(debug_assertions))]
        let seed_walk = false;
        if !seed_walk && kernel.find_by_id(name).is_empty() {
            return false;
        }
        let coverage = coverage.get_or_init(|| {
            engine
                .scene
                .navigation_for_guards(0, kernel, &facts)
                .map(|(_, coverage)| coverage)
        });
        coverage
            .as_ref()
            .and_then(|c| enabled_back_guard(runner, node, outlet, publication, c))
            .is_some()
    };
    publish(Some(&enabled));
}

impl<S: Answering> Interim<S> {
    /// Select authored Back before opening the first URL. Returns whether the plan uses it.
    pub fn select_back_guards(&mut self) -> Result<bool, String> {
        self.select_back_with(|publication| Box::new(SelectedGuards(publication)))
    }

    fn select_back_with(
        &mut self,
        make: impl FnOnce(DialogPublication) -> Box<dyn DialogCarrier<S>>,
    ) -> Result<bool, String> {
        if self.runner.is_some() {
            return Err("select Back guards before opening the first URL".into());
        }
        if !back_guards_required(&self.plan) {
            return Ok(false);
        }
        if !self.scene.has_live_input_bindings() {
            return Err("missing links: live input bindings; supply the checked router input bindings for Back guards".into());
        }
        if let Some(carrier) = &mut self.dialogs {
            carrier.publication_mut().back = true;
        } else {
            let mut publication = self.new_back_publication();
            publication.back = true;
            self.dialogs = Some(make(publication));
        }
        Ok(true)
    }

    /// Select dialog actions and the plan's authored Back guards before opening.
    #[cfg(exact_native)]
    pub fn select_dialog_commands(&mut self) -> Result<bool, String> {
        self.select_back_with(|publication| Box::new(SelectedDialogs(publication)))?;
        self.select_dialog_actions()
    }

    /// Select only dialog actions for a registry that selects authored Back independently.
    #[cfg(exact_native)]
    pub fn select_dialog_actions(&mut self) -> Result<bool, String> {
        if self.runner.is_some() {
            return Err("select dialog commands before opening the first URL".into());
        }
        if !dialog_commands_required(&self.plan) {
            return Ok(false);
        }
        if !self.dialog_commands_selected() {
            let generation = publication_generation(self.scene.session())?;
            self.scene.select_generation(generation)?;
            let mut publication = match &mut self.dialogs {
                Some(carrier) => std::mem::take(carrier.publication_mut()),
                None => self.new_back_publication(),
            };
            publication.commands = true;
            self.dialogs = Some(Box::new(SelectedDialogs(publication)));
        }
        self.scene.enable_dialog_popovers();
        Ok(true)
    }

    fn new_back_publication(&self) -> DialogPublication {
        let mut publication = DialogPublication::default();
        let owner = self.publication_owner();
        if !matches!(owner, Publisher::Image(_)) {
            publication.core.publisher = owner;
        }
        #[cfg(exact_native)]
        {
            publication.navigation = self.plan.router.is_some();
        }
        publication
    }

    #[inline(always)]
    pub(super) fn read_published_visit(&self, binding: Option<(u32, u32)>) -> ShownVisit {
        let read = self
            .dialogs
            .as_ref()
            .and_then(|carrier| carrier.hooks().published_guard);
        let guard = binding
            .zip(read)
            .and_then(|((node, outlet), read)| read(self, node, outlet));
        ShownVisit {
            id: self.at.top,
            guard,
        }
    }

    pub(super) fn read_guard_for_visit(&self, node: u32, outlet: u32) -> Option<Guard> {
        let runner = self.runner.as_ref()?;
        let carrier = self.dialogs.as_deref()?;
        project_back_guard(runner, carrier, &self.scene, &self.at.scene_facts())
            .resolve(node, outlet)
    }
}

struct SelectedGuards(DialogPublication);

impl<S: Answering> DialogCarrier<S> for SelectedGuards {
    fn hooks(&self) -> &DialogHooks<S> {
        const {
            &DialogHooks {
                #[cfg(exact_native)]
                enable: |_| {},
                publish: Interim::publish_guard,
                #[cfg(exact_native)]
                popover_reader: |_, _| unreachable!("the command reader is selected separately"),
                back_projection: Some(project_back_guard),
                back: Some(Interim::dispatch_dialog_back),
                image_guard: Some(project_image_guard),
                published_guard: Some(Interim::read_guard_for_visit),
                #[cfg(exact_native)]
                prepare: Interim::prepare_guard_batch,
                #[cfg(exact_native)]
                register: Interim::register_companion_guard,
                reconcile: Interim::reconcile_companion_dialogs,
                #[cfg(exact_native)]
                observe: |me, _, target, kind, request, value| {
                    me.dispatch_native(target, kind, request, value)
                },
                #[cfg(exact_native)]
                image_navigation: Interim::observe_presented_navigation,
                #[cfg(exact_native)]
                attempt_navigation: Interim::attempt_navigation,
                #[cfg(exact_native)]
                diagnostic: |_| None,
                settle: Interim::settle_guard,
                discard: Interim::discard_replayed_guard,
            }
        }
    }

    fn publication(&self) -> &DialogPublication {
        &self.0
    }

    fn publication_mut(&mut self) -> &mut DialogPublication {
        &mut self.0
    }

    #[cfg(exact_native)]
    fn command_guarded_next(&self) -> Option<GuardedNext<S>> {
        None
    }
}

impl<S: Answering> Interim<S> {
    fn publish_guard(&mut self, publisher: Publisher) -> Result<Option<Revision>, String> {
        let revision = self.next_scene_revision(Some(next_with_back_guard))?;
        if self.runner.is_none() {
            return Ok(revision);
        }
        let publication = self.dialogs.as_ref().unwrap().publication();
        let Some(state) = publication
            .state(publisher)
            .filter(|state| state.flight.is_none())
        else {
            return Ok(revision);
        };
        let snapshot = self.scene.snapshot();
        let back = snapshot
            .entry(self.at.top)
            .filter(|entry| entry.back_guarded() && !snapshot.inert(entry.node))
            .map(|entry| (entry.node, entry.outlet));
        let visit = self.read_published_visit(back);
        let revision = match revision {
            None if state.shown.conflicts_with(visit) => Some(self.scene.effect_revision()?),
            revision => revision,
        };
        if let Some(revision) = &revision {
            let h = revision.header;
            let stamp = Acknowledgement::new(h.session, h.revision, h.generation);
            let publication = self.dialogs.as_mut().unwrap().publication_mut();
            #[cfg(not(exact_native))]
            {
                publication.state_mut(publisher).unwrap().flight = Some(DialogFlight {
                    stamp,
                    publisher,
                    visit,
                });
            }
            #[cfg(exact_native)]
            publication.register_guard_frame(
                publisher,
                visit,
                stamp,
                h.whole != 0,
                &mut revision.nodes.iter().map(|row| (row.node, row.generation)),
                &mut revision.removals.iter().map(|row| {
                    (
                        row.key as Node,
                        false,
                        false,
                        row.table == Table::Node as u32,
                    )
                }),
            );
        }
        Ok(revision)
    }

    #[cfg(exact_native)]
    fn prepare_guard_batch(
        publication: &mut DialogPublication,
        publisher: Publisher,
        _: &Runner<S>,
        _: &DialogScene<'_>,
        visit: ShownVisit,
    ) -> DialogBatch {
        let state = publication.state(publisher).expect("registered publisher");
        DialogBatch {
            publisher,
            visit,
            commands: Vec::new(),
            commands_end: 0,
            effect: state.shown.conflicts_with(visit),
        }
    }

    #[cfg(exact_native)]
    fn register_companion_guard(
        &mut self,
        scope: &CompanionDialogs,
        _: &DialogScene<'_>,
        delta: Option<DialogDelta<'_>>,
        batch: DialogBatch,
    ) {
        if !self.admit_companion_publication(scope, batch.publisher, delta.as_ref()) {
            return;
        }
        if let Some(delta) = delta {
            self.dialogs
                .as_mut()
                .unwrap()
                .publication_mut()
                .register_guard_frame(
                    batch.publisher,
                    batch.visit,
                    delta.stamp,
                    delta.whole,
                    delta.nodes,
                    delta.removals,
                );
        }
    }

    fn settle_guard(
        &mut self,
        publisher: Publisher,
        shown: Acknowledgement,
        receipt: DialogReceipt,
    ) -> Vec<DialogCommand> {
        self.dialogs
            .as_mut()
            .unwrap()
            .publication_mut()
            .settle(publisher, shown, receipt);
        Vec::new()
    }

    fn discard_replayed_guard(&mut self) {
        #[cfg(exact_native)]
        {
            let generation =
                publication_generation(self.scene.session()).expect("a new replay generation");
            self.scene.restart_generation(generation);
            if let Some(runner) = &mut self.runner {
                runner.top_layer(&[]);
            }
        }
        let publication = self.dialogs.as_mut().unwrap().publication_mut();
        if let Some(companion) = publication
            .companion
            .take()
            .and_then(|scope| scope.upgrade())
        {
            companion.retired.set(true);
        }
        publication.core = PublisherState {
            publisher: publication.core.publisher,
            ..PublisherState::default()
        };
        publication.image = None;
        self.scene.republish_after_replay();
    }
}

impl DialogPublication {
    pub(super) fn settle(
        &mut self,
        publisher: Publisher,
        shown: Acknowledgement,
        receipt: DialogReceipt,
    ) -> bool {
        let scope = self
            .companion
            .as_ref()
            .and_then(Weak::upgrade)
            .filter(|scope| scope.publisher() == publisher);
        let Some(state) = self.state_mut(publisher) else {
            return false;
        };
        let Some(flight) = state
            .flight
            .take_if(|flight| flight.publisher == publisher && flight.stamp == shown)
        else {
            return false;
        };
        if let Some(scope) = scope {
            scope.pending.set(None);
            scope.receipt.set(None);
        }
        if receipt != DialogReceipt::Refused {
            state.shown = flight.visit;
            state.acknowledged = Some(shown);
            #[cfg(exact_native)]
            {
                #[cfg(debug_assertions)]
                let updates = flight.nodes.len()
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
                #[cfg(debug_assertions)]
                self.navigation_work.update(|mut work| {
                    work[1] += updates;
                    work
                });
            }
        }
        true
    }

    #[cfg(exact_native)]
    pub(super) fn tracks_navigation(&self, publisher: Publisher) -> bool {
        self.navigation
            && (matches!(publisher, Publisher::Image(_))
                || (self.back && publisher == Publisher::Ordinary))
    }

    #[cfg(all(exact_native, debug_assertions))]
    pub(super) fn count_navigation_changes(&self, changes: usize) {
        self.navigation_work.update(|mut work| {
            work[0] += changes;
            work
        });
    }

    #[cfg(exact_native)]
    fn register_guard_frame(
        &mut self,
        publisher: Publisher,
        visit: ShownVisit,
        stamp: Acknowledgement,
        whole: bool,
        nodes: &mut dyn ExactSizeIterator<Item = (Node, u32)>,
        removals: &mut dyn ExactSizeIterator<Item = (Node, bool, bool, bool)>,
    ) {
        let mut changes = BTreeMap::new();
        if self.tracks_navigation(publisher) {
            #[cfg(debug_assertions)]
            self.count_navigation_changes(nodes.len() + removals.len());
            for (node, _, _, removed) in removals {
                if removed {
                    changes.insert(node, None);
                }
            }
            changes.extend(nodes.map(|(node, generation)| (node, Some(generation))));
        }
        self.state_mut(publisher)
            .expect("registered publisher")
            .flight = Some(DialogFlight {
            stamp,
            publisher,
            visit,
            nodes: changes,
            completed_navigation: BTreeSet::new(),
            whole,
            retired: Vec::new(),
            commands: Vec::new(),
            invocations: BTreeMap::new(),
            #[cfg(debug_assertions)]
            excess_work: 0,
        });
    }
}

pub(super) fn enabled_back_guard<S: Answering>(
    runner: &Runner<S>,
    entry: u32,
    outlet: u32,
    _publication: &DialogPublication,
    (entry_roots, covered): &NavigationCoverage,
) -> Option<Guard> {
    let kernel = runner.kernel();
    let arena = kernel.arena();
    let outlet = arena.slot_of(outlet)?;
    let name = arena
        .props(outlet)
        .str(PropId::NavigationBack)
        .filter(|name| !name.is_empty())?;
    let candidates = kernel.find_by_id(name);
    #[cfg(debug_assertions)]
    let work = &_publication.delivery_work;
    #[cfg(debug_assertions)]
    work.update(|mut counts| {
        counts[4] += candidates.len();
        if _publication.seed_walk {
            counts[4] += kernel.arena().iter_live().count();
        }
        counts
    });
    // Coverage follows the realized entry roots across nested outlets.
    let entry_slot = arena.slot_of(entry)?;
    let mut ancestor = arena.parent(entry_slot);
    while let Some(slot) = ancestor {
        #[cfg(debug_assertions)]
        work.update(|mut counts| {
            counts[5] += 1;
            counts
        });
        let covered = covered.contains(&arena.local_id(slot));
        #[cfg(debug_assertions)]
        let covered = covered && _publication.seed_ancestor != Some("covered ancestor");
        if covered {
            return None;
        }
        #[cfg(debug_assertions)]
        if _publication.seed_ancestor == Some("numeric ancestor")
            && slot != outlet
            && arena
                .props(slot)
                .str(PropId::NavigationKey)
                .is_some_and(|key| key.parse::<u64>().is_ok())
        {
            return None;
        }
        ancestor = arena.parent(slot);
    }
    let authored = kernel.has_prop(PropId::Inert);
    #[cfg(debug_assertions)]
    let authored = authored && _publication.seed_ancestor != Some("inert guard");
    let mut selected: Option<(bool, u32, NodeKey)> = None;
    'candidate: for key in candidates {
        let Some(slot) = arena.resolve(key) else {
            continue;
        };
        let id = arena.local_id(slot);
        if arena.props(slot).bool(PropId::Disabled) == Some(true)
            || !runner
                .handlers_of(id)
                .contains(&exact_plan::EventKind::Press)
        {
            continue;
        }
        if authored {
            #[cfg(debug_assertions)]
            let reads = Cell::new([0; 3]);
            let facts = Facts {
                #[cfg(debug_assertions)]
                work: Some(&reads),
                ..Facts::default()
            };
            let admitted =
                exact_scene::live_guard_target(kernel, key, &facts, entry_roots, covered);
            #[cfg(debug_assertions)]
            work.update(|mut counts| {
                counts[5] += reads.get()[0];
                counts
            });
            if !admitted {
                continue;
            }
        }
        let mut scope = Some(slot);
        let shared = loop {
            let Some(parent) = scope else { break true };
            #[cfg(debug_assertions)]
            work.update(|mut counts| {
                counts[5] += 1;
                counts
            });
            if parent == entry_slot {
                break false;
            }
            if parent == outlet {
                break true;
            }
            if entry_roots.contains(&arena.local_id(parent)) {
                continue 'candidate;
            }
            scope = arena.parent(parent);
        };
        if selected.is_none_or(|(best_shared, best, _)| (shared, id) < (best_shared, best)) {
            selected = Some((shared, id, key));
        }
    }
    selected.map(|(_, node, key)| (entry, node, key))
}
