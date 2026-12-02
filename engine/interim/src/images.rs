//! The optional image publication and observation path; the core engine holds none of it.
use exact_engine_api::*;
use exact_engine_interim::{Answering, CompanionDialogs, Declared, Interim};
#[cfg(exact_native)]
use exact_engine_interim::{DialogDelta, DialogScene};
use exact_image_api::*;
use exact_scene_images as scene;
use std::collections::BTreeMap;

#[doc(hidden)]
pub const SEED_DUPLICATE: u8 = 1;
#[doc(hidden)]
pub const SEED_KEEP_CLEARED: u8 = 2;

/// The report certificate and the in-flight state belong to this producer.
pub struct ImageProducer {
    inner: scene::Producer,
    flight: Flight,
    #[cfg(any(feature = "reports", debug_assertions))]
    proof: std::cell::OnceCell<std::rc::Rc<()>>,
}

#[derive(Clone, Copy)]
enum Flight {
    Plain,
    PlainTaken,
    First,
    Companion,
    CompanionTaken,
}

impl Flight {
    fn taken(self) -> bool {
        matches!(self, Self::PlainTaken | Self::CompanionTaken)
    }

    fn settled(self) -> Self {
        match self {
            Self::PlainTaken => Self::Plain,
            Self::CompanionTaken => Self::Companion,
            _ => self,
        }
    }
}

impl From<scene::Producer> for ImageProducer {
    fn from(inner: scene::Producer) -> Self {
        Self {
            inner,
            flight: Flight::First,
            #[cfg(any(feature = "reports", debug_assertions))]
            proof: Default::default(),
        }
    }
}

impl ImageProducer {
    pub fn snapshot(&self) -> &scene::Snapshot {
        self.inner.snapshot()
    }
}

pub struct ImageScene {
    pub producer: ImageProducer,
    dialogs: Option<CompanionDialogs>,
    #[cfg(all(exact_native, debug_assertions))]
    selection_reads: usize,
    #[cfg(debug_assertions)]
    pub work: std::cell::Cell<[usize; 3]>,
    #[cfg(debug_assertions)]
    pub table_clones: std::cell::Cell<usize>,
    #[cfg(debug_assertions)]
    pub receipt_publishes: std::cell::Cell<usize>,
    #[cfg(debug_assertions)]
    pub seed_skip_report_advance: bool,
    #[cfg(debug_assertions)]
    pub seed_omit: Option<StampMember>,
    access: Option<scene::Access>,
    #[cfg(any(feature = "reports", debug_assertions))]
    settled: std::cell::RefCell<Option<Settled>>,
}
fn image_back_binding(snapshot: &scene::Snapshot, visit: u64) -> Option<(u32, u32)> {
    snapshot
        .entry(visit)
        .filter(|entry| entry.back_guarded() && !snapshot.inert(entry.node))
        .map(|entry| (entry.node, entry.outlet))
}

impl ImageScene {
    pub fn new(session: u64) -> Result<Self, String> {
        Ok(Self {
            producer: scene::Producer::new(session, 1)?.into(),
            dialogs: None,
            #[cfg(all(exact_native, debug_assertions))]
            selection_reads: 0,
            #[cfg(debug_assertions)]
            work: Default::default(),
            #[cfg(debug_assertions)]
            table_clones: Default::default(),
            #[cfg(debug_assertions)]
            receipt_publishes: Default::default(),
            #[cfg(debug_assertions)]
            seed_skip_report_advance: false,
            #[cfg(debug_assertions)]
            seed_omit: None,
            access: None,
            #[cfg(any(feature = "reports", debug_assertions))]
            settled: Default::default(),
        })
    }
    fn session(&self) -> u64 {
        self.producer.inner.session()
    }

    pub fn take<S: Answering>(
        &mut self,
        engine: &mut Interim<S>,
    ) -> Result<Option<scene::Revision>, String> {
        self.take_with_access(engine, None)
    }
    /// Publish accessibility state only when the host's registry selects its reader.
    pub fn take_with_access<S: Answering>(
        &mut self,
        engine: &mut Interim<S>,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String> {
        self.take_checked::<S, true>(engine, access)
    }

    /// Run the same publisher with the report shortcut disabled.
    #[doc(hidden)]
    pub fn take_checked<S: Answering, const STAMP: bool>(
        &mut self,
        engine: &mut Interim<S>,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String> {
        match self.producer.flight {
            Flight::PlainTaken => Ok(None),
            Flight::Plain => self.take_selected::<S, STAMP, false>(engine, access),
            Flight::First | Flight::Companion | Flight::CompanionTaken => {
                self.select_dialogs(engine)?;
                if self.producer.flight.taken() {
                    return Ok(None);
                }
                if self.dialogs.is_some() {
                    self.take_selected::<S, STAMP, true>(engine, access)
                } else {
                    self.take_selected::<S, STAMP, false>(engine, access)
                }
            }
        }
    }

    fn take_selected<S: Answering, const STAMP: bool, const DIALOGS: bool>(
        &mut self,
        engine: &mut Interim<S>,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String> {
        #[cfg(any(feature = "reports", debug_assertions))]
        let prev_settled = self
            .settled
            .get_mut()
            .as_ref()
            .map(|s| (s.turn, s.viewport));
        #[cfg(any(feature = "reports", debug_assertions))]
        let report = STAMP && prev_settled.is_some();
        let access_changed = !same_access(self.access, access);
        let reader_changed = access_changed;
        #[cfg(debug_assertions)]
        let reader_changed = reader_changed && self.seed_omit != Some(StampMember::Access);
        #[cfg(not(any(feature = "reports", debug_assertions)))]
        let report = false;
        let take = |kernel: &exact_kernel::Kernel, engine: &Interim<S>| {
            #[cfg(any(feature = "reports", debug_assertions))]
            if let Some(settled) = self.settled.get_mut() {
                if STAMP
                    && settled.matches(
                        kernel,
                        engine,
                        access,
                        &self.producer,
                        #[cfg(debug_assertions)]
                        self.seed_omit,
                    )
                {
                    settled.turn = engine.scroll_publication_inputs().1;
                    return Ok(None);
                }
            }
            let shared = engine.scene_facts();
            #[cfg(exact_native)]
            let pressed = engine.native_pressed();
            #[cfg(exact_vectors)]
            let vector_site = |id| engine.vector_site(id);
            #[cfg(exact_native)]
            let input_flags = engine.native_input_flags();
            let mut revision = None;
            let mut publish = |back_guard: Option<&dyn Fn(u32, u32) -> bool>| {
                let facts = scene::Facts {
                    #[cfg(debug_assertions)]
                    work: Some(&self.work),
                    visits: shared.visits,
                    routes: shared.routes,
                    access,
                    #[cfg(exact_native)]
                    input_flags: input_flags
                        .as_ref()
                        .map(|read| read as &scene::InputFlags<'_>),
                    #[cfg(exact_vectors)]
                    vector_site: Some(&vector_site),
                    #[cfg(exact_native)]
                    pressed: Some(&|id| pressed.contains(&id)),
                    back_guard,
                    #[cfg(exact_native)]
                    dialog_popovers: DIALOGS.then(|| engine.dialog_popover_reader()).flatten(),
                    #[cfg(exact_native)]
                    presented: shared.presented.map(|s| scene::PresentedStack {
                        route: s.route,
                        visits: s.visits,
                        roots: s.roots,
                    }),
                    ..scene::Facts::default()
                };
                #[cfg(debug_assertions)]
                self.receipt_publishes.update(|n| n + 1);
                revision = Some(if reader_changed {
                    self.producer.inner.publish_reader_change(kernel, &facts)
                } else {
                    self.producer.inner.publish(kernel, &facts)
                });
            };
            if let Some(guard) = DIALOGS.then(|| engine.image_guard()).flatten() {
                guard(engine, &mut publish);
            } else {
                publish(None);
            }
            revision.expect("the image reader publishes once")
        };
        let revision = if report {
            engine.image_report_scene(take)
        } else {
            engine.image_scene(take)
        }??;
        let revision = if DIALOGS {
            self.publish_dialogs(engine, revision)?
        } else {
            revision
        };
        self.producer.flight = match (DIALOGS, revision.is_some()) {
            (true, true) => Flight::CompanionTaken,
            (true, false) => Flight::Companion,
            (false, false) if matches!(self.producer.flight, Flight::First) => Flight::First,
            (_, true) => Flight::PlainTaken,
            (_, false) => Flight::Plain,
        };
        self.access = access;
        #[cfg(exact_native)]
        engine.field_publication_taken();
        #[cfg(any(feature = "reports", debug_assertions))]
        if revision.is_some() || access_changed {
            let (viewport, turn, scroll) = engine.scroll_publication_inputs();
            let keep = prev_settled.is_some_and(|(prev_turn, prev_viewport)| {
                turn > prev_turn
                    && viewport.width == prev_viewport.width
                    && viewport.height == prev_viewport.height
                    && viewport.font == prev_viewport.font
            }) && !access_changed
                && STAMP
                && revision.is_some()
                && scroll
                && access.is_none_or(|a| same_access(Some(a), Some(scene::access::read)));
            *self.settled.get_mut() = if keep {
                engine.image_read(|kernel, _, _| {
                    Settled::capture(kernel, engine, access, &self.producer)
                })
            } else {
                None
            };
        }
        Ok(revision)
    }
    fn select_dialogs<S: Answering>(&mut self, engine: &mut Interim<S>) -> Result<(), String> {
        #[cfg(all(exact_native, debug_assertions))]
        {
            self.selection_reads += 1;
        }
        let retired = self.dialogs.as_ref().is_some_and(CompanionDialogs::retired);
        if retired || self.producer.snapshot().header.revision == 0 && self.dialogs.is_none() {
            let scope = engine.open_companion_dialogs(self.session())?;
            #[cfg(exact_native)]
            {
                let generation = match &scope {
                    Some(scope) => Some(scope.generation()),
                    None if self.producer.inner.generation() == 1 => {
                        engine.field_publication_generation()?
                    }
                    None => None,
                };
                if let Some(generation) = generation {
                    self.producer.inner = scene::Producer::new(self.session(), generation)?;
                }
            }
            if let Some(scope) = scope {
                #[cfg(not(exact_native))]
                if retired {
                    self.producer.inner.refused();
                }
                self.dialogs = Some(scope);
                self.producer.flight = Flight::Companion;
                #[cfg(any(feature = "reports", debug_assertions))]
                {
                    *self.settled.get_mut() = None;
                }
            }
        }
        if self
            .dialogs
            .as_ref()
            .is_some_and(|scope| !engine.owns_companion_dialogs(scope))
            && !engine.dialog_publisher_seeded("image take")
        {
            return Err("use the engine that opened this image publisher".into());
        }
        Ok(())
    }

    #[cfg(all(exact_native, debug_assertions))]
    #[doc(hidden)]
    pub fn dialog_selection_reads(&self) -> usize {
        self.selection_reads
    }

    #[cfg(all(exact_native, debug_assertions))]
    #[doc(hidden)]
    pub fn seed_reselect_plain_image(&mut self) {
        assert!(matches!(self.producer.flight, Flight::Plain));
        self.producer.flight = Flight::First;
    }

    #[cfg(not(exact_native))]
    fn publish_dialogs<S: Answering>(
        &mut self,
        engine: &mut Interim<S>,
        revision: Option<scene::Revision>,
    ) -> Result<Option<scene::Revision>, String> {
        let visit = engine.presented_visit();
        let back = image_back_binding(self.producer.snapshot(), visit);
        let scope = self.dialogs.as_ref().expect("selected image publisher");
        engine.publish_companion_back(scope, back, |changed| {
            let revision = match revision {
                None if changed => Some(self.producer.inner.effect_revision()?),
                revision => revision,
            };
            let stamp = revision.as_ref().map(|r| {
                let h = r.header;
                Acknowledgement::new(h.session, h.revision, h.generation)
            });
            Ok((revision, stamp))
        })
    }

    #[cfg(exact_native)]
    fn publish_dialogs<S: Answering>(
        &mut self,
        engine: &mut Interim<S>,
        revision: Option<scene::Revision>,
    ) -> Result<Option<scene::Revision>, String> {
        let snapshot = self.producer.snapshot();
        let back = image_back_binding(snapshot, engine.presented_visit());
        let facts = DialogScene {
            generation_of_dialog: &|node| image_dialog_node(snapshot, node),
            #[cfg(debug_assertions)]
            count_rows: &|| snapshot.tables().items.len(),
            back,
        };
        let scope = self.dialogs.as_ref().expect("selected image publisher");
        let batch = engine
            .prepare_companion_dialogs(scope, &facts)
            .ok_or("settle this image publisher's flight before taking another revision")?;
        let (revision, effect_only) = match revision {
            Some(revision) => (revision, false),
            None if batch.needs_revision() => (self.producer.inner.effect_revision()?, true),
            None => {
                engine.publish_companion_dialogs(scope, &facts, None, batch);
                return Ok(None);
            }
        };
        let snapshot = self.producer.snapshot();
        let facts = DialogScene {
            generation_of_dialog: &|node| image_dialog_node(snapshot, node),
            #[cfg(debug_assertions)]
            count_rows: &|| snapshot.tables().items.len(),
            back,
        };
        let h = revision.header;
        let delta = DialogDelta {
            stamp: Acknowledgement::new(h.session, h.revision, h.generation),
            whole: h.whole != 0,
            effect_only,
            removals: &mut revision.removals.iter().map(|r| {
                (
                    r.key as Node,
                    r.table == scene::Table::Node as u32 || r.table == scene::Table::Dialog as u32,
                    r.table == scene::Table::Node as u32
                        || r.table == scene::Table::Invocation as u32,
                    r.table == scene::Table::Node as u32,
                )
            }),
            nodes: &mut revision.nodes.iter().map(|row| (row.node, row.generation)),
            invocations: &mut revision
                .invocations
                .iter()
                .map(|r| (r.node, r.target, r.command)),
        };
        engine.publish_companion_dialogs(scope, &facts, Some(delta), batch);
        Ok(Some(revision))
    }

    fn check_identity(&self, a: Acknowledgement) -> Result<(), Verdict> {
        if a.session != self.session() {
            return Err(Verdict::WrongSession);
        }
        let generation = match &self.dialogs {
            Some(scope) if scope.retired() => return Err(Verdict::StaleGeneration),
            Some(scope) => scope.generation(),
            #[cfg(exact_native)]
            None => self.producer.inner.generation(),
            #[cfg(not(exact_native))]
            None => 1,
        };
        if a.generation != generation {
            return Err(Verdict::StaleGeneration);
        }
        Ok(())
    }

    fn acknowledge_scene(&mut self, a: Acknowledgement) -> Verdict {
        if let Err(verdict) = self.check_identity(a) {
            return verdict;
        }
        let ack = scene::Acknowledgement::new(a.session, a.revision, a.generation);
        if self.producer.inner.acknowledge(&ack).is_err() {
            return Verdict::OutOfOrder;
        }
        if a.revision == self.producer.snapshot().header.revision {
            self.producer.flight = self.producer.flight.settled();
        }
        Verdict::Accepted
    }

    pub fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        let was_in_flight = self.producer.flight.taken();
        let verdict = self.acknowledge_scene(a);
        if verdict == Verdict::Accepted && was_in_flight && !self.producer.flight.taken() {
            if let Some(scope) = &self.dialogs {
                scope.acknowledged(a);
            }
        }
        verdict
    }

    /// Acknowledge the applied image revision and release its dialog commands once.
    #[cfg(exact_native)]
    pub fn acknowledge_dialogs<S: Answering>(
        &mut self,
        engine: &mut Interim<S>,
        shown: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        if shown.session != self.session() {
            return Err(Verdict::WrongSession);
        }
        if self
            .dialogs
            .as_ref()
            .is_some_and(|scope| !engine.owns_companion_dialogs(scope))
            && !engine.dialog_publisher_seeded("image apply")
        {
            return Err(Verdict::StaleGeneration);
        }
        let was_in_flight = self.producer.flight.taken();
        let verdict = self.acknowledge_scene(shown);
        if verdict != Verdict::Accepted {
            return Err(verdict);
        }
        if was_in_flight && !self.producer.flight.taken() {
            if let Some(scope) = &self.dialogs {
                scope.applied(shown);
                return Ok(engine.release_companion_dialogs(shown));
            }
        }
        Ok(Vec::new())
    }

    #[cfg(exact_native)]
    pub fn set_presented_dialogs<S: Answering>(&mut self, engine: &mut Interim<S>, open: &[Node]) {
        engine.update_presented_dialogs(open);
    }

    pub fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        if let Err(verdict) = self.check_identity(a) {
            return verdict;
        }
        if !self.producer.flight.taken()
            || a.generation != self.producer.snapshot().header.generation
            || a.revision != self.producer.snapshot().header.revision
        {
            return Verdict::OutOfOrder;
        }
        self.producer.inner.refused();
        if let Some(scope) = &self.dialogs {
            scope.refused(a);
        }
        #[cfg(any(feature = "reports", debug_assertions))]
        {
            *self.settled.get_mut() = None;
        }
        self.producer.flight = self.producer.flight.settled();
        Verdict::Accepted
    }
    pub fn target<S: Answering>(&self, engine: &Interim<S>, t: exact_scene::Target) -> bool {
        self.target_with(
            engine,
            t,
            #[cfg(exact_native)]
            false,
        )
    }
    #[cfg_attr(exact_native, inline(never))]
    fn target_with<S: Answering>(
        &self,
        engine: &Interim<S>,
        t: exact_scene::Target,
        #[cfg(exact_native)] control: bool,
    ) -> bool {
        let target = scene::Target::new(t.revision, t.node, t.generation);
        let shown = self.producer.snapshot();
        #[cfg(exact_native)]
        let accepted = accepts_target(shown, &target, control);
        #[cfg(not(exact_native))]
        let accepted = shown.resolve(&target).is_ok();
        if !accepted {
            return false;
        }
        engine
            .image_read(|kernel, _, _| {
                let shared = engine.scene_facts();
                #[cfg(exact_vectors)]
                let vector_site = |id| engine.vector_site(id);
                #[cfg(exact_native)]
                let pressed = S::CAPTURES_SHOWN.then(|| engine.native_pressed());
                #[cfg(exact_native)]
                let is_pressed = |id| pressed.as_ref().is_some_and(|nodes| nodes.contains(&id));
                let facts = scene::Facts {
                    #[cfg(debug_assertions)]
                    work: Some(&self.work),
                    visits: shared.visits,
                    routes: shared.routes,
                    #[cfg(exact_native)]
                    dialog_popovers: engine.dialog_popover_reader(),
                    #[cfg(exact_native)]
                    pressed: S::CAPTURES_SHOWN.then_some::<&dyn Fn(u32) -> bool>(&is_pressed),
                    #[cfg(exact_native)]
                    presented: shared.presented.map(|s| scene::PresentedStack {
                        route: s.route,
                        visits: s.visits,
                        roots: s.roots,
                    }),
                    #[cfg(exact_vectors)]
                    vector_site: Some(&vector_site),
                    ..scene::Facts::default()
                };
                live_target(
                    kernel,
                    &facts,
                    self.session(),
                    t,
                    #[cfg(exact_native)]
                    control,
                )
            })
            .unwrap_or(false)
    }

    /// `SEED` is 0 in a product. The acceptance tests run `SEED_DUPLICATE` and
    /// `SEED_KEEP_CLEARED` through the same path.
    pub fn sizes<S: Answering, const SEED: u8>(
        &self,
        engine: &mut Interim<S>,
        sizes: &[ImageSize],
    ) -> Verdict {
        let held = self.producer.snapshot();
        let mut changes = BTreeMap::new();
        let mut seen = BTreeMap::new();
        let mut stale = false;
        let validation = engine
            .image_read(|kernel, _, _| {
                for size in sizes {
                    if size.session != self.session() {
                        return Verdict::WrongSession;
                    }
                    // An empty source clears the dimensions.
                    let present = !size.source.is_empty();
                    let measured = if present {
                        [size.width, size.height]
                            .iter()
                            .all(|n| n.is_finite() && *n > 0.)
                    } else {
                        (size.width, size.height) == (0., 0.)
                    };
                    if !measured {
                        return Verdict::AppRefused;
                    }
                    let Some(node) = kernel.node(size.node) else {
                        stale = true;
                        continue;
                    };
                    let row = held
                        .row::<scene::ImageSource>(size.node)
                        .map(|(r, s)| (r.kind, s.as_str()));
                    let current = node
                        .props
                        .str(exact_kernel::PropId::ImageSource)
                        .map(|raw| {
                            if let Some(symbol) = raw.strip_prefix("symbol:") {
                                (2, exact_kernel::apple_symbol_name(symbol))
                            } else if raw.starts_with("https://") || raw.starts_with("http://") {
                                (0, raw)
                            } else {
                                (1, raw)
                            }
                        });
                    let shown = if present {
                        row.is_some_and(|(_, s)| s == size.source) && current == row
                    } else {
                        row.is_none_or(|(_, s)| s.is_empty())
                            && current.is_none_or(|(_, s)| s.is_empty())
                            && current == row
                    };
                    if node.node_type != exact_kernel::NodeType::Image
                        || node.key.generation != size.generation
                        || size.revision == 0
                        || size.revision > held.header.revision
                        || held
                            .item(size.node)
                            .is_none_or(|n| n.node.generation != size.generation)
                        || !shown
                    {
                        stale = true;
                        continue;
                    }
                    let dimensions = present.then_some((size.width, size.height));
                    // Check conflicts even for unchanged dimensions.
                    if seen
                        .insert(size.node, dimensions)
                        .is_some_and(|old| old != dimensions)
                    {
                        return Verdict::AppRefused;
                    }
                    if SEED == SEED_DUPLICATE
                        || kernel.arena().intrinsic(node.key.index) != dimensions
                    {
                        changes.insert(size.node, dimensions);
                    }
                }
                Verdict::Accepted
            })
            .unwrap_or(Verdict::Ended);
        if validation != Verdict::Accepted {
            return validation;
        }
        if changes.is_empty() {
            return if stale {
                Verdict::Dropped
            } else {
                Verdict::Idle
            };
        }
        let first = sizes
            .iter()
            .find(|s| changes.contains_key(&s.node))
            .expect("changed image size");
        let value = serde_json::to_vec(sizes).expect("finite image dimensions serialize");
        let record = Observation {
            session: self.session(),
            revision: first.revision,
            generation: self.producer.snapshot().header.generation,
            node: first.node,
            node_generation: first.generation,
            kind: scene::Observed::NaturalSize as u32,
            phase: scene::Phase::Completed as u32,
            value_count: value.len() as u32,
            ..Observation::default()
        };
        #[cfg(any(feature = "reports", debug_assertions))]
        let before = self.settled.borrow().as_ref().and_then(|settled| {
            engine.image_read(|kernel, _, _| {
                settled
                    .matches(
                        kernel,
                        engine,
                        self.access,
                        &self.producer,
                        #[cfg(debug_assertions)]
                        self.seed_omit,
                    )
                    .then_some((
                        kernel.layout_stamp(),
                        kernel.publication_serial(),
                        kernel.arena().allocation_stamp().1,
                    ))
            })?
        });
        let mut dirtied = false;
        let verdict =
            engine.image_turn(Cause::Event(Event::Observed { record, value }), |kernel| {
                for (node, dimensions) in changes {
                    if SEED == SEED_KEEP_CLEARED && dimensions.is_none() {
                        continue;
                    }
                    if kernel.set_intrinsic_size(node, dimensions).is_err() {
                        return Verdict::AppRefused;
                    }
                    dirtied |= kernel.layout_node_dirty(node);
                }
                Verdict::Accepted
            });
        #[cfg(any(feature = "reports", debug_assertions))]
        if verdict == Verdict::Accepted && !dirtied {
            if let Some(before) = before {
                let unchanged = engine
                    .image_read(|kernel, _, _| {
                        (
                            kernel.layout_stamp(),
                            kernel.publication_serial(),
                            kernel.arena().allocation_stamp().1,
                        ) == before
                    })
                    .unwrap_or(false);
                if unchanged {
                    if let Some(settled) = self.settled.borrow_mut().as_mut() {
                        settled.turn = engine.scroll_publication_inputs().1;
                    }
                }
            }
        }
        verdict
    }

    /// Add construction identity for a carrier that can return it with size reports.
    pub fn scope_sizes(self) -> ScopedImageScene {
        ScopedImageScene {
            scene: self,
            owner: None,
            #[cfg(exact_native)]
            completed_navigation: Default::default(),
            scope: ImageSizeScope(std::sync::Arc::new(())),
            #[cfg(debug_assertions)]
            size_scope_reads: Default::default(),
        }
    }
}

/// Issuing image scene, retained with the measurements from its publication.
#[derive(Clone)]
pub struct ImageSizeScope(std::sync::Arc<()>);

/// An image publisher whose delayed size reports carry construction identity.
pub struct ScopedImageScene {
    scene: ImageScene,
    scope: ImageSizeScope,
    owner: Option<exact_engine_interim::ImagePublicationOwner>,
    #[cfg(exact_native)]
    completed_navigation: std::cell::RefCell<(u64, std::collections::BTreeSet<u32>)>,
    #[cfg(debug_assertions)]
    size_scope_reads: std::cell::Cell<usize>,
}

impl ScopedImageScene {
    /// Capture with the published revision before requesting its image measurements.
    pub fn size_scope(&self) -> ImageSizeScope {
        self.scope.clone()
    }

    /// Admit the issuing scene before consulting any report or changing dimensions.
    pub fn sizes<S: Answering>(
        &self,
        engine: &mut Interim<S>,
        scope: &ImageSizeScope,
        sizes: &[ImageSize],
    ) -> Verdict {
        if !self.admits_size_scope(scope) {
            return Verdict::StaleGeneration;
        }
        self.scene.sizes::<S, 0>(engine, sizes)
    }

    fn admits_size_scope(&self, scope: &ImageSizeScope) -> bool {
        #[cfg(debug_assertions)]
        self.size_scope_reads.set(self.size_scope_reads.get() + 1);
        std::sync::Arc::ptr_eq(&self.scope.0, &scope.0)
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn take_size_scope_reads(&self) -> usize {
        self.size_scope_reads.take()
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed_second_size_scope_read<S: Answering>(
        &self,
        engine: &mut Interim<S>,
        scope: &ImageSizeScope,
        sizes: &[ImageSize],
    ) -> Verdict {
        std::hint::black_box(self.admits_size_scope(scope));
        self.sizes(engine, scope, sizes)
    }
}

impl std::ops::Deref for ScopedImageScene {
    type Target = ImageScene;
    fn deref(&self) -> &Self::Target {
        &self.scene
    }
}

impl std::ops::DerefMut for ScopedImageScene {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.scene
    }
}

/// A hostless image host drives the same companion that the Apple session selects.
pub struct Imaged<S: Answering = Declared> {
    pub engine: Interim<S>,
    pub scene: ScopedImageScene,
}
impl<S: Answering> Imaged<S> {
    pub fn new(mut engine: Interim<S>, session: u64) -> Result<Self, String> {
        engine.check_image_publication(session)?;
        let mut scene = ImageScene::new(session)?.scope_sizes();
        #[cfg(exact_native)]
        {
            scene.select_dialogs(&mut engine)?;
            if scene.dialogs.is_none() {
                scene.producer.flight = Flight::Plain;
            }
        }
        #[cfg(exact_native)]
        let generation = scene.producer.inner.generation();
        #[cfg(not(exact_native))]
        let generation = 1;
        scene.owner = Some(engine.claim_image_publication(session, generation)?);
        Ok(Self { engine, scene })
    }

    pub fn take_revision(&mut self) -> Result<Option<scene::Revision>, String> {
        let revision = self.scene.take(&mut self.engine)?;
        #[cfg(exact_native)]
        if let Some(owner) = &self.scene.owner {
            owner.renew(self.scene.producer.inner.generation());
        }
        Ok(revision)
    }
    pub fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.scene.acknowledge(a)
    }
    #[cfg(exact_native)]
    pub fn acknowledge_dialogs(
        &mut self,
        shown: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        self.scene.acknowledge_dialogs(&mut self.engine, shown)
    }
    #[cfg(exact_native)]
    pub fn set_presented_dialogs(&mut self, open: &[Node]) {
        self.scene.set_presented_dialogs(&mut self.engine, open);
    }
    pub fn image_sizes_scoped(&mut self, scope: &ImageSizeScope, sizes: &[ImageSize]) -> Verdict {
        self.scene.sizes(&mut self.engine, scope, sizes)
    }
    #[doc(hidden)]
    pub fn seed_duplicate_size(&mut self, sizes: &[ImageSize]) -> Verdict {
        self.scene
            .scene
            .sizes::<S, SEED_DUPLICATE>(&mut self.engine, sizes)
    }
    #[doc(hidden)]
    pub fn seed_kept_clear(&mut self, sizes: &[ImageSize]) -> Verdict {
        self.scene
            .scene
            .sizes::<S, SEED_KEEP_CLEARED>(&mut self.engine, sizes)
    }
}
#[cfg(exact_native)]
impl<S: Answering> Imaged<S>
where
    Interim<S>: Engine,
{
    pub fn run(&mut self) -> Verdict {
        let image = &self.scene;
        self.engine.run_published_image_input(
            &image.scene,
            |engine, record, value| image.admit_navigation(engine, record, value),
            |record| {
                let mut completed = image.completed_navigation.borrow_mut();
                if completed.0 != record.revision {
                    completed.0 = record.revision;
                    completed.1.clear();
                }
                completed.1.insert(record.interaction);
            },
        )
    }

    pub fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        let mut pending = self.engine.posted_len();
        while pending != 0 {
            let verdict = self.run();
            let remaining = self.engine.posted_len();
            if remaining >= pending {
                return Err(verdict);
            }
            pending = remaining;
        }
        self.engine.sync(question)
    }
}

impl<S: Answering> ImageObservations for Imaged<S> {
    fn image_sizes(&mut self, sizes: &[ImageSize]) -> Verdict {
        self.scene.scene.sizes::<S, 0>(&mut self.engine, sizes)
    }
}
impl<S: Answering> std::ops::Deref for Imaged<S> {
    type Target = Interim<S>;
    fn deref(&self) -> &Self::Target {
        &self.engine
    }
}
impl<S: Answering> std::ops::DerefMut for Imaged<S> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.engine
    }
}

#[cfg(any(feature = "reports", debug_assertions))]
struct Settled {
    producer: std::rc::Rc<()>,
    kernel_owner: std::sync::Arc<()>,
    text_revision: u64,
    kernel: (u64, u64, u64),
    layout: u64,
    env: exact_kernel::Env,
    viewport: Viewport,
    turn: u64,
    route: Option<exact_engine_interim::ScrollRouterValue>,
    access: Option<scene::Access>,
    #[cfg(exact_native)]
    hover: Option<Node>,
    #[cfg(exact_native)]
    input: (bool, bool),
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum StampMember {
    Producer,
    KernelOwner,
    Turn,
    Incarnation,
    Epoch,
    LayoutPass,
    Publication,
    Environment,
    Viewport,
    Font,
    Router,
    Access,
    #[cfg(exact_native)]
    Field,
    #[cfg(exact_native)]
    Hover,
}

#[cfg(exact_native)]
fn image_dialog_node(snapshot: &scene::Snapshot, node: Node) -> Option<u32> {
    snapshot.row::<scene::Dialog>(node)?;
    Some(snapshot.item(node)?.node.generation)
}

fn same_access(a: Option<scene::Access>, b: Option<scene::Access>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

#[cfg(any(feature = "reports", debug_assertions))]
impl Settled {
    fn capture<S: Answering>(
        kernel: &exact_kernel::Kernel,
        engine: &Interim<S>,
        access: Option<scene::Access>,
        producer: &ImageProducer,
    ) -> Self {
        let (viewport, turn, _) = engine.scroll_publication_inputs();
        let (kernel_owner, text_revision) = kernel.arena().allocation_stamp();
        #[cfg(exact_native)]
        let hover = engine.scroll_hover_witness();
        Self {
            producer: producer.proof.get_or_init(Default::default).clone(),
            kernel_owner: kernel_owner.clone(),
            text_revision,
            kernel: kernel.layout_stamp(),
            layout: kernel.publication_serial(),
            env: kernel.env(),
            viewport,
            turn,
            route: engine.scroll_router_value().cloned(),
            access,
            #[cfg(exact_native)]
            hover,
            #[cfg(exact_native)]
            input: engine.scroll_input_policy(hover),
        }
    }

    fn matches<S: Answering>(
        &self,
        kernel: &exact_kernel::Kernel,
        engine: &Interim<S>,
        access: Option<scene::Access>,
        producer: &ImageProducer,
        #[cfg(debug_assertions)] omit: Option<StampMember>,
    ) -> bool {
        #[cfg(debug_assertions)]
        macro_rules! same {
            ($member:ident, $equal:expr) => {
                omit == Some(StampMember::$member) || $equal
            };
        }
        #[cfg(not(debug_assertions))]
        macro_rules! same {
            ($member:ident, $equal:expr) => {
                $equal
            };
        }
        let (viewport, turn, scroll) = engine.scroll_publication_inputs();
        let (incarnation, epoch, pass) = kernel.layout_stamp();
        let (kernel_owner, text_revision) = kernel.arena().allocation_stamp();
        // Press and vector sites follow the view's allocated plan site. Rebinding
        // can keep it only at the same site. Router facts share one retained value.
        let routes_match = || match (&self.route, engine.scroll_router_value()) {
            (Some(a), Some(b)) => exact_engine_interim::ScrollRouterValue::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        #[cfg(exact_native)]
        let input_matches = || {
            let (field, hover) = engine.scroll_input_policy(self.hover);
            (same!(Field, self.input.0 == field)) && (same!(Hover, self.input.1 == hover))
        };
        #[cfg(not(exact_native))]
        let input_matches = || true;
        (same!(
            Producer,
            producer
                .proof
                .get()
                .is_some_and(|proof| std::rc::Rc::ptr_eq(proof, &self.producer))
        )) && (same!(
            Turn,
            turn == self.turn || scroll && turn.checked_sub(1) == Some(self.turn)
        )) && (same!(Incarnation, self.kernel.0 == incarnation))
            && (same!(Epoch, self.kernel.1 == epoch))
            && (same!(LayoutPass, self.kernel.2 == pass))
            && (same!(Publication, self.layout == kernel.publication_serial()))
            && (same!(Environment, &self.env == kernel.arena().env()))
            && (same!(
                Viewport,
                self.viewport.width == viewport.width && self.viewport.height == viewport.height
            ))
            && (same!(Font, self.viewport.font == viewport.font))
            && (same!(Router, routes_match()))
            && (same!(Access, same_access(self.access, access)))
            && input_matches()
            && (same!(
                KernelOwner,
                std::sync::Arc::ptr_eq(kernel_owner, &self.kernel_owner)
                    && text_revision == self.text_revision
            ))
    }
}

impl ImageScene {
    /// Resolve a report using the publisher that stamped it.
    pub fn scroll_target<S: Answering, const ALLOW_OLD: bool>(
        &self,
        engine: &Interim<S>,
        target: exact_scene::Target,
    ) -> Result<bool, String> {
        self.scroll_target_checked::<S, ALLOW_OLD, true>(engine, target)
    }

    #[doc(hidden)]
    pub fn scroll_target_checked<S: Answering, const ALLOW_OLD: bool, const STAMP: bool>(
        &self,
        engine: &Interim<S>,
        target: exact_scene::Target,
    ) -> Result<bool, String> {
        let shown = self.producer.snapshot();
        // Use the same stamp rule as Host::observed, with this publisher's own revision.
        if !(target.revision == shown.header.revision
            || ALLOW_OLD && target.revision != 0 && target.revision < shown.header.revision)
            || shown.inert(target.node)
            || !shown.item(target.node).is_some_and(|item| {
                item.node.generation == target.generation
                    && item.node.flags & scene::flag::SCROLLS != 0
            })
        {
            return Ok(false);
        }
        engine
            .image_read(|kernel, _, _| {
                #[cfg(any(feature = "reports", debug_assertions))]
                if STAMP && !ALLOW_OLD {
                    if let Some(settled) = self.settled.borrow_mut().as_mut() {
                        if settled.matches(
                            kernel,
                            engine,
                            self.access,
                            &self.producer,
                            #[cfg(debug_assertions)]
                            self.seed_omit,
                        ) {
                            // Advance over the completed report before admitting the next one.
                            #[cfg(debug_assertions)]
                            let advance = !self.seed_skip_report_advance;
                            #[cfg(not(debug_assertions))]
                            let advance = true;
                            if advance {
                                settled.turn = engine.scroll_publication_inputs().1;
                            }
                            return Ok(true);
                        }
                    }
                }
                let access = self.access;
                let live = with_facts(engine, self.dialogs.is_some(), access, |facts| {
                    #[cfg(debug_assertions)]
                    let facts = &scene::Facts {
                        work: Some(&self.work),
                        ..*facts
                    };
                    scene::walk(kernel, facts)
                })?;
                if ALLOW_OLD {
                    return Ok(true);
                }
                #[cfg(debug_assertions)]
                self.table_clones.update(|n| n + 1);
                // A receipt projection may differ from the live scene. Only a report
                // that reaches the full comparison can establish their equality.
                let matches = live == shown.tables();
                #[cfg(any(feature = "reports", debug_assertions))]
                if STAMP
                    && matches
                    && access.is_none_or(|a| same_access(Some(a), Some(scene::access::read)))
                {
                    self.settled.replace(Some(Settled::capture(
                        kernel,
                        engine,
                        access,
                        &self.producer,
                    )));
                }
                Ok(matches)
            })
            .unwrap_or(Ok(false))
    }
}

fn with_facts<S: Answering, R>(
    engine: &Interim<S>,
    dialogs: bool,
    access: Option<scene::Access>,
    mut read: impl FnMut(&scene::Facts<'_>) -> R,
) -> R {
    let shared = engine.scene_facts();
    #[cfg(exact_native)]
    let pressed = engine.native_pressed();
    #[cfg(exact_vectors)]
    let vector_site = |id| engine.vector_site(id);
    #[cfg(exact_native)]
    let input_flags = engine.native_input_flags();
    let mut result = None;
    let mut read_facts = |back_guard: Option<&dyn Fn(u32, u32) -> bool>| {
        result = Some(read(&scene::Facts {
            #[cfg(exact_native)]
            input_flags: input_flags
                .as_ref()
                .map(|read| read as &scene::InputFlags<'_>),
            visits: shared.visits,
            routes: shared.routes,
            access,
            #[cfg(exact_vectors)]
            vector_site: Some(&vector_site),
            #[cfg(exact_native)]
            pressed: Some(&|id| pressed.contains(&id)),
            back_guard,
            #[cfg(exact_native)]
            dialog_popovers: engine.dialog_popover_reader(),
            #[cfg(exact_native)]
            presented: shared.presented.map(|s| scene::PresentedStack {
                route: s.route,
                visits: s.visits,
                roots: s.roots,
            }),
            ..scene::Facts::default()
        }));
    };
    if let Some(guard) = dialogs.then(|| engine.image_guard()).flatten() {
        guard(engine, &mut read_facts);
    } else {
        read_facts(None);
    }
    result.expect("the image reader reads once")
}

impl ImageScene {
    /// Run the next captured input against the image publication that supplied its target.
    pub fn dispatch_shown<S: exact_engine_interim::CapturesShown>(
        &self,
        engine: &mut Interim<S>,
        identity: ShownIdentity,
        target: exact_scene::Target,
        input: Event,
    ) -> Verdict {
        if identity.construction.session != self.session() {
            return Verdict::WrongSession;
        }
        #[cfg(exact_native)]
        let control = matches!(
            input,
            Event::Native { kind, .. } if kind != exact_scene::NativeEvent::Activate
        );
        #[cfg(exact_native)]
        let reader =
            matches!(&input, Event::Native { kind, .. } if engine.native_reader_selected(*kind));
        #[cfg(exact_native)]
        return engine.dispatch_companion_input(
            identity,
            target,
            input,
            |engine, target| {
                if reader {
                    return self.reader_target(engine, target);
                }
                self.target_with(engine, target, control)
            },
            self,
        );
        #[cfg(not(exact_native))]
        engine.dispatch_published_shown(identity, target, input, |engine, target| {
            self.target(engine, target)
        })
    }

    #[cfg(exact_native)]
    #[inline(never)]
    fn reader_target<S: Answering>(
        &self,
        engine: &Interim<S>,
        target: exact_scene::Target,
    ) -> bool {
        let shown = self.producer.snapshot();
        let companion = scene::Target::new(target.revision, target.node, target.generation);
        let facts = engine.scene_facts();
        let presented = facts.presented.map(|p| scene::PresentedStack {
            route: p.route,
            visits: p.visits,
            roots: p.roots,
        });
        if engine
            .image_read(|kernel, visits, _| shown.reader_visits_match(kernel, visits, presented))
            == Some(true)
        {
            return accepts_target(shown, &companion, true);
        }
        self.target_with(engine, target, true)
    }
}

#[cfg(exact_native)]
impl<S: Answering> exact_engine_interim::CompanionInput<S> for ImageScene {
    fn dialog_scope(&self) -> Option<&CompanionDialogs> {
        self.dialogs.as_ref()
    }

    fn generation(&self) -> u32 {
        self.producer.inner.generation()
    }

    fn secure_field(&self, target: exact_scene::Target) -> bool {
        self.producer
            .snapshot()
            .row::<scene::FieldHints>(target.node)
            .is_some_and(|(field, _)| field.secure != 0)
    }

    fn admits_callback(
        &self,
        engine: &Interim<S>,
        target: exact_scene::Target,
        kind: exact_scene::NativeEvent,
    ) -> bool {
        if engine.native_reader_selected(kind) {
            self.reader_target(engine, target)
        } else {
            self.target_with(engine, target, kind != exact_scene::NativeEvent::Activate)
        }
    }

    fn admits(&self, engine: &Interim<S>, target: exact_scene::Target, required: u32) -> bool {
        self.producer
            .snapshot()
            .item(target.node)
            .is_some_and(|item| item.node.flags & required == required)
            && self.reader_target(engine, target)
    }
    fn displayed(&self, node: Node) -> Option<exact_engine_interim::DisplayedNode> {
        let shown = self.producer.snapshot();
        let flags = shown.item(node)?.node.flags;
        let header = shown.header;
        Some(exact_engine_interim::DisplayedNode {
            stamp: Acknowledgement::new(header.session, header.revision, header.generation),
            acknowledged: self.producer.inner.acknowledged_revision(),
            flags,
        })
    }
}

// Share the live projection across both predicates in a native image product.
#[inline(always)]
fn live_target(
    kernel: &exact_kernel::Kernel,
    facts: &scene::Facts<'_>,
    session: u64,
    target: exact_scene::Target,
    #[cfg(exact_native)] control: bool,
) -> bool {
    let current =
        scene::walk(kernel, facts).and_then(|t| scene::Producer::new(session, 1)?.next(t));
    let mut snapshot = scene::Snapshot::default();
    current.ok().flatten().is_some_and(|r| {
        if snapshot.apply(&r).is_err() {
            return false;
        }
        let target = scene::Target::new(0, target.node, target.generation);
        #[cfg(exact_native)]
        {
            accepts_target(&snapshot, &target, control)
        }
        #[cfg(not(exact_native))]
        snapshot.resolve(&target).is_ok()
    })
}

#[cfg(exact_native)]
fn accepts_target(snapshot: &scene::Snapshot, target: &scene::Target, control: bool) -> bool {
    if control {
        let Some(item) = snapshot.item(target.node) else {
            return false;
        };
        if item.node.flags & (scene::flag::PRESSABLE | scene::flag::EDITABLE) == 0 {
            return target.revision <= snapshot.header.revision
                && item.node.generation == target.generation
                && item.node.flags & scene::flag::DISABLED == 0
                && !snapshot.inert(target.node);
        }
    }
    snapshot.resolve(target).is_ok()
}

#[cfg(exact_native)]
impl ScopedImageScene {
    fn admit_navigation<S: Answering>(
        &self,
        engine: &Interim<S>,
        record: &Observation,
        value: &[u8],
    ) -> Verdict {
        if record.session != self.session() {
            return Verdict::WrongSession;
        }
        if record.generation != self.producer.inner.generation()
            || self
                .dialogs
                .as_ref()
                .is_some_and(|scope| !engine.owns_companion_dialogs(scope))
        {
            return Verdict::StaleGeneration;
        }
        let snapshot = self.producer.snapshot();
        let value = value
            .get(record.value_offset as usize..)
            .and_then(|value| value.get(..record.value_count as usize));
        if record.revision == 0
            || record.revision != snapshot.header.revision
            || record.revision != self.producer.inner.acknowledged_revision()
            || scene::Phase::of(record.phase).is_none()
            || value.is_none_or(|value| std::str::from_utf8(value).is_err())
            || snapshot
                .item(record.node)
                .is_none_or(|item| item.node.generation != record.node_generation)
        {
            return Verdict::Dropped;
        }
        let completed = self.completed_navigation.borrow();
        if !engine.navigation_target_is_live(record)
            || (record.phase == scene::Phase::Completed as u32
                && completed.0 == record.revision
                && completed.1.contains(&record.interaction))
        {
            Verdict::Dropped
        } else {
            Verdict::Accepted
        }
    }
}

#[path = "image_lifecycle.rs"]
mod lifecycle;
pub use lifecycle::ImageLifecycle;
