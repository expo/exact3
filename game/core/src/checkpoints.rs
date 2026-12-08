//! Checkpoints, restores and forks of one simulation.

use super::*;
use crate::input::ContactAnchor;
use crate::outbox::Outbox;
use crate::registry::Cost;
use crate::resources::ResourceCapture;
use exact_game_store::Capture;

pub(super) struct State {
    store: Capture,
    resources: ResourceCapture,
    tick: u64,
    seed: u64,
    outbox: Outbox,
    input: Pending,
    moves: Vec<InputEvent>,
    anchors: Vec<ContactAnchor>,
    queued: Vec<QueuedArgs>,
    content: Option<Rc<dyn Any>>,
    args: Rc<dyn Any>,
    content_args: Rc<dyn Any>,
    capabilities: Vec<Box<dyn Any>>,
    pub(super) queued_log: QueuedLog,
    recording: usize,
    pub(crate) args_paused: bool,
    folded: bool,
}

/// A simulation as it was at one tick. Taking one copies page tables and no page;
/// while it lives, the first write to a page it shares copies that page.
pub struct Checkpoint {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    look_rows: Option<Rc<crate::LookRows>>,
    calls: Calls,
    schema: Rc<Schema>,
    identity: Identity,
    lifetime: Lifetime,
    pub(super) state: State,
    presentation: Lifetime,
    view_edits: u64,
}

impl Checkpoint {
    /// Releases only tracing data for an enqueue prefix the recorder consumed.
    pub fn release_inputs(&mut self, through: Tick) {
        Rc::make_mut(&mut self.state.queued_log).retain(|e| e.1 > through);
    }
    /// Retained event references and their canonical enqueue/event bytes.
    #[cfg(debug_assertions)]
    pub fn input_log_usage(&self) -> (usize, usize) {
        log_usage(&self.state.queued_log)
    }
    /// The tick the checkpoint was taken at: the number of ticks run before it.
    pub fn tick(&self) -> Tick {
        Tick(self.state.tick)
    }

    /// A simulation that continues from the checkpoint as a new history, confirmed
    /// through the tick it starts at.
    pub fn open(&self) -> Sim {
        let store = Store::open(&self.state.store);
        let world = World::new(self.schema.clone(), store, self.state.seed);
        let mut sim =
            Sim::over(self.calls, world, self.identity).expect("checkpoint registration is valid");
        sim.apply(&self.state, false);
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            sim.scopes.look_rows = self.look_rows.clone();
        }
        #[cfg(debug_assertions)]
        if sim
            .world
            .resources
            .fault(crate::ContentFault::RebuildOnOpen)
        {
            let initialised = (self.schema.registration.content_ops().init)(
                &self.schema,
                &*self.state.args,
                sim.content_source(),
                &sim.content_digests(),
            )
            .expect("checkpoint content initialises");
            initialised(&mut sim);
            sim.world.resources.count(|w| w.setups += 1);
            (sim.calls.setup)(&mut sim.world, &*self.state.args);
        }
        sim.confirmed = self.state.tick;
        sim
    }
}

impl Sim {
    fn state(&mut self) -> State {
        let trace = self.trace.borrow();
        let (queued_log, recording) = (trace.log.clone(), trace.active.then_some(trace.generation));
        drop(trace);
        #[cfg(test)]
        let queued_log = if self.trace_fault == 5 {
            Rc::new((*queued_log).clone())
        } else {
            queued_log
        };
        State {
            recording: recording.unwrap_or(0),
            queued_log,
            store: self.world.store.capture(),
            resources: self.world.resources.capture(),
            tick: self.world.tick,
            seed: self.world.seed,
            outbox: self.world.outbox.get_mut().clone(),
            input: self.input.pending.clone(),
            moves: self.input.moves.clone(),
            anchors: self.input.anchors.clone(),
            queued: self.queued.clone(),
            content: self.content.clone(),
            args_paused: self.args_paused,
            folded: self.folded,
            args: self.args.clone(),
            content_args: self.content_args.clone(),
            capabilities: self
                .world
                .capabilities
                .iter()
                .map(|c| c.checkpoint())
                .collect(),
        }
    }

    /// Makes this simulation what a state holds. The look store is emptied, and
    /// every consumer of marks reads the replaced pages again.
    ///
    /// The store's tables are installed first, then the simulation's own state.
    /// What they replaced is released last: the store's pages, the resources, the
    /// arguments and the changes of arguments that were queued, whose `Drop` is a
    /// component's or the game's.
    fn apply(&mut self, state: &State, pages: bool) {
        let mut replaced = pages.then(|| self.world.store.install(&state.store));
        // The changes of arguments that were queued leave whole, to be dropped last.
        let mut queued = std::mem::take(&mut self.queued);
        if self.world.store.work().fault(Fault::ReleaseBeforeState) {
            replaced = None;
            queued.clear();
        }
        let revision = self.world.store.mark();
        let resources = self.world.resources.restore(&state.resources, revision);
        self.world.scratch.begin();
        self.world.tick = state.tick;
        self.world.seed = state.seed;
        *self.world.outbox.get_mut() = state.outbox.clone();
        self.world.breaks.get_mut().clear();
        self.world.hier.resume();
        self.epochs.start_over(revision, &self.world.hier);
        self.input = Input::resume(state.input.clone());
        self.input.moves = state.moves.clone();
        self.input.anchors = state.anchors.clone();
        self.queued = state.queued.clone();
        let content = std::mem::replace(&mut self.content, state.content.clone());
        #[cfg(debug_assertions)]
        if self
            .world
            .resources
            .fault(crate::ContentFault::ResolveOnRestore)
        {
            for (id, digest) in self.content_digests() {
                self.resolve_content(id, digest).unwrap();
            }
        }
        self.args_paused = state.args_paused;
        self.folded = state.folded;
        self.refresh_pause();
        if self.trace.borrow().active {
            let log = state.queued_log.clone();
            #[cfg(test)]
            let log = if self.trace_fault == 2 {
                let mut log = self.trace.borrow().log.clone();
                Rc::make_mut(&mut log).truncate(state.queued_log.len());
                log
            } else {
                log
            };
            self.trace.borrow_mut().log = log;
            // The recording check excludes every other recording's log.
            Rc::make_mut(&mut self.trace.borrow_mut().log)
                .retain(|(_, tick, _)| tick.0 >= self.confirmed);
        }
        let args = std::mem::replace(&mut self.args, state.args.clone());
        self.content_args = state.content_args.clone();
        let capabilities = self.world.capabilities.iter_mut().zip(&state.capabilities);
        capabilities.for_each(|(capability, state)| capability.restore(&**state));
        self.looks.clear();
        self.scopes.stale = true;
        // A state is taken between ticks, when every world pose is its transform.
        self.world.posed = self.world.store.revision();
        self.world.boundary();
        // What follows a `Drop` that panics here is leaked, not dropped: each of
        // these is released on its own, and none during another's unwinding.
        let (resources, args) = (ManuallyDrop::new(resources), ManuallyDrop::new(args));
        let queued = ManuallyDrop::new(queued);
        let content = ManuallyDrop::new(content);
        drop(replaced);
        drop(ManuallyDrop::into_inner(resources));
        drop(ManuallyDrop::into_inner(args));
        drop(ManuallyDrop::into_inner(queued));
        drop(ManuallyDrop::into_inner(content));
    }

    #[cfg(debug_assertions)]
    pub(crate) fn order_copy(&self) -> Sim {
        let sim = Self::load_calls(&self.save(), self.calls, None, None, self.content_source())
            .expect("the simulation's own save loads");
        self.world.store.work().copy_mode(sim.world.store.work());
        sim
    }

    /// The simulation as it is now. It copies page tables and no page.
    pub fn checkpoint(&mut self) -> Checkpoint {
        self.whole();
        Checkpoint {
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            look_rows: self.scopes.look_rows.clone(),
            calls: self.calls,
            schema: self.world.schema.clone(),
            identity: self.identity,
            lifetime: self.lifetime.clone(),
            state: self.state(),
            presentation: self.presentation.clone(),
            view_edits: self.view_edits,
        }
    }

    /// Restores this history; refuses confirmed checkpoints or another recording's.
    #[track_caller]
    pub fn restore(&mut self, checkpoint: &Checkpoint) -> Result<(), Refused> {
        self.whole();
        if checkpoint.lifetime != self.lifetime {
            return Err(Refused::RestoreOtherHistory);
        }
        let trace = self.trace.borrow();
        if trace.active && checkpoint.state.recording != trace.generation {
            return Err(Refused::RestoreOtherRecording);
        }
        drop(trace);
        if checkpoint.state.tick < self.confirmed {
            let confirmed = Tick(self.confirmed - 1);
            return Err(Refused::RestoreConfirmed {
                checkpoint: checkpoint.tick(),
                confirmed,
            });
        }
        let same_origin = checkpoint.presentation == self.presentation
            || self.restored_view.as_ref().is_some_and(|(origin, tick)| {
                *origin == checkpoint.presentation && *tick == checkpoint.tick()
            });
        let same_view_state = same_origin
            && checkpoint.tick() == self.tick()
            && checkpoint.view_edits == self.view_edits;
        let watched = self.before_restore();
        self.changing("`restore`", |sim| sim.apply(&checkpoint.state, true));
        self.restored_view = Some((checkpoint.presentation.clone(), checkpoint.tick()));
        self.view_edits = checkpoint.view_edits;
        if !same_view_state {
            self.presentation = Lifetime::new();
        }
        self.restored(watched, std::panic::Location::caller());
        Ok(())
    }

    /// A child simulation that shares this one's pages. Its messages and cues
    /// never leave it, and it refuses to step past its budget's ticks. It is a new
    /// history.
    pub fn fork(&mut self, budget: ForkBudget) -> Result<Sim, ForkRefused> {
        self.whole();
        let mut bytes = 0;
        for capability in &self.world.capabilities {
            if let Cost::Bytes(cost) = capability.checkpoint_cost() {
                bytes += cost;
                if bytes > budget.bytes {
                    let capability = capability.name();
                    return Err(ForkRefused {
                        capability,
                        bytes,
                        budget: budget.bytes,
                    });
                }
            }
        }
        let mut child = self.checkpoint().open();
        child.fork = Some(budget.ticks);
        Ok(child)
    }
}
