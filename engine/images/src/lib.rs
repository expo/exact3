//! Optional image publication and observation path directly over [`CoreEngine`]
//! and `exact-scene-images` (LLP 1210.000 D1/D4).
#![forbid(unsafe_code)]

use exact_core_engine::{Capability, CoreEngine, DataPath};
use exact_engine_api::*;
use exact_image_api::*;
use exact_scene_images as scene;
use std::collections::BTreeMap;

#[doc(hidden)]
pub const SEED_DUPLICATE: u8 = 1;
#[doc(hidden)]
pub const SEED_KEEP_CLEARED: u8 = 2;

/// Report stamp members that tests may seed-omit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampMember {
    Access,
    Route,
    Scroll,
}

/// The image scene producer and its in-flight state.
pub struct ImageProducer {
    inner: scene::Producer,
    in_flight: bool,
}

impl From<scene::Producer> for ImageProducer {
    fn from(inner: scene::Producer) -> Self {
        Self {
            inner,
            in_flight: false,
        }
    }
}

impl ImageProducer {
    pub fn snapshot(&self) -> &scene::Snapshot {
        self.inner.snapshot()
    }
}

/// Image companion publisher and observation gate layered over [`CoreEngine`].
pub struct ImageScene {
    pub producer: ImageProducer,
    presented_dialogs: Vec<Node>,
    reported_sizes: BTreeMap<Node, (f32, f32)>,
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
    last_revision: u64,
}

/// Convert a core [`exact_scene::Tables`] snapshot into [`exact_scene_images::Tables`]
/// through the shared schema JSON wire representation.
fn lift_tables(
    session: u64,
    generation: u32,
    tables: exact_scene::Tables,
) -> Result<scene::Tables, String> {
    let mut core_producer = exact_scene::Producer::new(session, generation)?;
    let Some(core_rev) = core_producer.walked(tables)? else {
        return Ok(scene::Tables {
            roots: Vec::new(),
            items: Vec::new(),
            sides: scene::Sides::default(),
        });
    };
    let mut value = serde_json::to_value(&core_rev).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        if let Some(hdr) = obj.get_mut("header").and_then(|v| v.as_object_mut()) {
            hdr.insert("schema".into(), serde_json::json!(scene::SCHEMA));
        }
        for key in ["images", "imagery", "vectors", "vector_paint"] {
            obj.entry(key)
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
        }
    }
    let image_rev: scene::Revision = serde_json::from_value(value).map_err(|e| e.to_string())?;
    scene::Tables::of(&image_rev)
}

impl ImageScene {
    pub fn new(session: u64) -> Result<Self, String> {
        Ok(Self {
            producer: scene::Producer::new(session, 1)?.into(),
            presented_dialogs: Vec::new(),
            reported_sizes: BTreeMap::new(),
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
            last_revision: 0,
        })
    }

    fn session(&self) -> u64 {
        self.producer.inner.session()
    }

    pub fn take<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    ) -> Result<Option<scene::Revision>, String>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.take_with_access(engine, None)
    }

    /// Publish accessibility state only when the host's registry selects its reader.
    pub fn take_with_access<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.take_checked::<DATA, EDITS, ROUTES, SELECT, true>(engine, access)
    }

    /// Publish with row pairs (LLP 1078) when the host selects a paired list publisher.
    #[cfg(any(feature = "reports", test))]
    pub fn take_paired_with_access<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.take_checked::<DATA, EDITS, ROUTES, SELECT, true>(engine, access)
    }

    /// Run the publisher with optional report shortcut control.
    #[doc(hidden)]
    pub fn take_checked<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
        const STAMP: bool,
    >(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        access: Option<scene::Access>,
    ) -> Result<Option<scene::Revision>, String>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        if self.producer.in_flight {
            return Ok(None);
        }
        let Some(tables) = engine.resolved_tables()? else {
            return Ok(None);
        };
        #[cfg(debug_assertions)]
        self.receipt_publishes.set(self.receipt_publishes.get() + 1);
        let lifted = lift_tables(self.session(), engine.scene_generation(), tables)?;
        let revision = self.producer.inner.walked(lifted)?;
        if let Some(ref rev) = revision {
            self.producer.in_flight = true;
            self.last_revision = rev.header.revision;
            engine.mark_companion_published();
        }
        self.access = access;
        Ok(revision)
    }

    #[cfg(all(exact_native, debug_assertions))]
    pub fn dialog_selection_reads(&self) -> usize {
        self.selection_reads
    }

    #[cfg(all(exact_native, debug_assertions))]
    pub fn seed_reselect_plain_image(&mut self) {
        self.selection_reads += 1;
    }

    pub fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        let header = self.producer.snapshot().header;
        if a.session != self.session() {
            return Verdict::WrongSession;
        }
        if a.generation != header.generation {
            return Verdict::StaleGeneration;
        }
        let ack = scene::Acknowledgement::new(a.session, a.revision, a.generation);
        if self.producer.inner.acknowledge(&ack).is_err() {
            return Verdict::OutOfOrder;
        }
        if a.revision == header.revision {
            self.producer.in_flight = false;
        }
        Verdict::Accepted
    }

    #[cfg(exact_native)]
    pub fn acknowledge_dialogs<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &mut self,
        _engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        a: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let v = self.acknowledge(a);
        if v == Verdict::Accepted {
            Ok(Vec::new())
        } else {
            Err(v)
        }
    }

    #[cfg(not(exact_native))]
    pub fn acknowledge_dialogs<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &mut self,
        _engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        a: Acknowledgement,
    ) -> Result<Vec<()>, Verdict>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let v = self.acknowledge(a);
        if v == Verdict::Accepted {
            Ok(Vec::new())
        } else {
            Err(v)
        }
    }

    pub fn set_presented_dialogs<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &mut self,
        _engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        open: &[Node],
    ) where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.presented_dialogs = open.to_vec();
    }

    pub fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        let header = self.producer.snapshot().header;
        if a.session != header.session {
            return Verdict::WrongSession;
        }
        if a.generation != header.generation {
            return Verdict::StaleGeneration;
        }
        if !self.producer.in_flight || a.revision != header.revision {
            return Verdict::OutOfOrder;
        }
        self.producer.inner.refused();
        self.producer.in_flight = false;
        Verdict::Accepted
    }

    pub fn target<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
        &self,
        engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        t: exact_scene::Target,
    ) -> bool
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let held = scene::Target::new(t.revision, t.node, t.generation);
        self.producer.snapshot().resolve(&held).is_ok() && engine.site_of(t.node).is_some()
    }

    pub fn sizes<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
        const SEED: u8,
    >(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        sizes: &[ImageSize],
    ) -> Verdict
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        if !engine.is_open() {
            return Verdict::Ended;
        }
        let held = self.producer.snapshot();
        let mut seen = std::collections::BTreeSet::new();
        let mut updates = Vec::new();
        for size in sizes {
            if size.session != self.session() {
                return Verdict::WrongSession;
            }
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
            if SEED != SEED_DUPLICATE && !seen.insert(size.node) {
                return Verdict::AppRefused;
            }
            let target = scene::Target::new(size.revision, size.node, size.generation);
            if held.resolve(&target).is_err() || engine.site_of(size.node).is_none() {
                return Verdict::Dropped;
            }
            updates.push((size.node, present.then_some((size.width, size.height))));
        }
        for (node, dims) in updates {
            let verdict = match dims {
                Some((w, h)) => {
                    let v = engine.set_intrinsic_size(node, w, h);
                    if v == Verdict::Accepted {
                        self.reported_sizes.insert(node, (w, h));
                    }
                    v
                }
                None => {
                    if SEED != SEED_KEEP_CLEARED {
                        self.reported_sizes.remove(&node);
                        engine.set_intrinsic_size(node, 0., 0.)
                    } else {
                        Verdict::Accepted
                    }
                }
            };
            if verdict != Verdict::Accepted {
                return verdict;
            }
        }
        Verdict::Accepted
    }

    pub fn scroll_target<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
        const ALLOW_OLD: bool,
    >(
        &self,
        engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        target: exact_scene::Target,
    ) -> Option<Node>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.scroll_target_checked::<DATA, EDITS, ROUTES, SELECT, ALLOW_OLD, true>(engine, target)
    }

    pub fn scroll_target_checked<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
        const ALLOW_OLD: bool,
        const STAMP: bool,
    >(
        &self,
        engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        target: exact_scene::Target,
    ) -> Option<Node>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let snapshot = self.producer.snapshot();
        let header = snapshot.header;
        if target.revision == 0 || target.revision > header.revision {
            return None;
        }
        if !ALLOW_OLD && target.revision != header.revision {
            return None;
        }
        let item = snapshot.item(target.node)?;
        if item.node.generation != target.generation
            || item.node.flags & scene::flag::SCROLLS == 0
            || snapshot.inert(target.node)
        {
            return None;
        }
        engine.site_of(target.node)?;
        Some(target.node)
    }

    pub fn dispatch_shown<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        identity: ShownIdentity,
        target: exact_scene::Target,
        event: Event,
    ) -> Verdict
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let current = engine.shown_identity();
        if current.construction.session != identity.construction.session {
            return Verdict::WrongSession;
        }
        if current != identity {
            return Verdict::StaleGeneration;
        }
        let held = scene::Target::new(target.revision, target.node, target.generation);
        if self.producer.snapshot().resolve(&held).is_err() {
            return Verdict::Dropped;
        }
        let posted = engine.post(event);
        if posted == Verdict::Queued {
            engine.run()
        } else {
            posted
        }
    }

    pub fn scope_sizes(self) -> ScopedImageScene {
        ScopedImageScene {
            inner: self,
            scope: ImageSizeScope(std::sync::Arc::new(())),
            reads: std::cell::Cell::new(0),
        }
    }
}

/// Capability token binding intrinsic image-size reports to one [`ScopedImageScene`].
#[derive(Clone)]
pub struct ImageSizeScope(std::sync::Arc<()>);

/// [`ImageScene`] gated by an [`ImageSizeScope`] token.
pub struct ScopedImageScene {
    pub inner: ImageScene,
    scope: ImageSizeScope,
    reads: std::cell::Cell<usize>,
}

impl std::ops::Deref for ScopedImageScene {
    type Target = ImageScene;
    fn deref(&self) -> &ImageScene {
        &self.inner
    }
}

impl std::ops::DerefMut for ScopedImageScene {
    fn deref_mut(&mut self) -> &mut ImageScene {
        &mut self.inner
    }
}

impl ScopedImageScene {
    pub fn size_scope(&self) -> ImageSizeScope {
        self.scope.clone()
    }

    pub fn sizes<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        scope: &ImageSizeScope,
        sizes: &[ImageSize],
    ) -> Verdict
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.reads.set(self.reads.get() + 1);
        if !std::sync::Arc::ptr_eq(&self.scope.0, &scope.0) {
            return Verdict::WrongSession;
        }
        self.inner
            .sizes::<DATA, EDITS, ROUTES, SELECT, 0>(engine, sizes)
    }

    pub fn take_size_scope_reads(&self) -> usize {
        self.reads.replace(0)
    }

    pub fn seed_second_size_scope_read<
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u16,
    >(
        &mut self,
        engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
        scope: &ImageSizeScope,
        sizes: &[ImageSize],
    ) -> Verdict
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        self.reads.set(self.reads.get() + 1);
        self.sizes(engine, scope, sizes)
    }
}

/// Convenience pairing of a [`CoreEngine`] with a [`ScopedImageScene`].
pub struct Imaged {
    pub engine: CoreEngine,
    pub images: ScopedImageScene,
}

impl Imaged {
    pub fn new(engine: CoreEngine, session: u64) -> Result<Self, String> {
        Ok(Self {
            engine,
            images: ImageScene::new(session)?.scope_sizes(),
        })
    }

    pub fn size_scope(&self) -> ImageSizeScope {
        self.images.size_scope()
    }

    pub fn take_revision(&mut self) -> Result<Option<scene::Revision>, String> {
        self.images.inner.take(&mut self.engine)
    }

    pub fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.images.inner.acknowledge(a)
    }

    #[cfg(exact_native)]
    pub fn acknowledge_dialogs(
        &mut self,
        a: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        self.images.inner.acknowledge_dialogs(&mut self.engine, a)
    }

    #[cfg(not(exact_native))]
    pub fn acknowledge_dialogs(&mut self, a: Acknowledgement) -> Result<Vec<()>, Verdict> {
        self.images.inner.acknowledge_dialogs(&mut self.engine, a)
    }

    pub fn set_presented_dialogs(&mut self, open: &[Node]) {
        self.images
            .inner
            .set_presented_dialogs(&mut self.engine, open)
    }

    pub fn image_sizes_scoped(&mut self, scope: &ImageSizeScope, sizes: &[ImageSize]) -> Verdict {
        self.images.sizes(&mut self.engine, scope, sizes)
    }

    pub fn seed_duplicate_size(&mut self, sizes: &[ImageSize]) -> Verdict {
        self.images
            .inner
            .sizes::<true, true, true, { u16::MAX }, SEED_DUPLICATE>(&mut self.engine, sizes)
    }

    pub fn seed_kept_clear(&mut self, sizes: &[ImageSize]) -> Verdict {
        self.images
            .inner
            .sizes::<true, true, true, { u16::MAX }, SEED_KEEP_CLEARED>(&mut self.engine, sizes)
    }

    pub fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }

    pub fn run(&mut self) -> Verdict {
        self.engine.run()
    }

    pub fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.engine.sync(question)
    }

    pub fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        self.engine.deliver(capability, reply)
    }

    pub fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.engine.open(url)
    }
}
