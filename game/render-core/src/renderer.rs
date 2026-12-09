//! The renderer: what it keeps of one simulation and its views, and how it reads
//! them after each present. `frame.rs` turns what is kept into frames.

use crate::frame::Stamp;
use crate::gpu::Gpu;
#[cfg(not(target_arch = "wasm32"))]
use crate::keyed::{key_of, pixel_clear, selection};
use crate::looks::Place;
use crate::pixel::PixelHook;
use crate::poses::{Poses, Scope, ScopeKey, ViewKey};
use crate::producer::{Changes, LookRow, Producer, Records, Registered, Registrar, Rows};
use crate::records::Store;
use crate::shader::Shader;
use exact_game_core::data::{KeyMap, KeySet, OrderedSet};
use exact_game_core::math::Pose;
use exact_game_core::{
    Camera, Change, Component, Lifetime, Looks, Owner, PresentReport, Revision, Settings, Sim,
    Tick, View, ViewId, WorldPose,
};
use exact_gpu_device::{Capabilities, Format};

mod pose_map;
mod sync;
mod world;

use pose_map::NotifyPose;
pub(crate) use pose_map::PoseMap;
use sync::break_search;

struct LookSource<'a> {
    world: &'a exact_game_core::Read<'a>,
    previous_tick: Option<Tick>,
    restart: Option<crate::producer::WorldRestart<'a>>,
    affected: Option<&'a mut Vec<ViewId>>,
}

/// Work the renderer has done since it was made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RenderCounters {
    /// Geometry scope keys probed while refreshing a frame's geometry users.
    #[cfg(debug_assertions)]
    pub geometry_scope_probes: u64,
    /// Insertions into and removals from a set of a geometry's world users. A
    /// geometry one view draws keeps that view inline and makes none.
    #[cfg(debug_assertions)]
    pub geometry_user_set_ops: u64,
    /// World geometry memberships compared while refreshing a frame's geometry
    /// users. A renderer that has drawn one view compares none.
    #[cfg(debug_assertions)]
    pub geometry_user_visits: u64,
    /// Sets of a geometry's world users made, and freed.
    #[cfg(debug_assertions)]
    pub geometry_user_sets: [u64; 2],
    /// Records and blended orders visited while forgetting a view.
    #[cfg(debug_assertions)]
    pub forget_visits: u64,
    /// Seat stamps and attachment-size records visited during target updates.
    #[cfg(debug_assertions)]
    pub target_visits: u64,
    /// Pose endpoints admitted by readers of drawn slots.
    #[cfg(debug_assertions)]
    pub drawn_pose_admissions: u64,
    /// Arrival list checks, shelf tests and producer visits, in development builds.
    #[cfg(debug_assertions)]
    pub arrival_work: [u64; 3],
    /// Bytes syncs marked for upload: poses, records, payloads, the draw order and
    /// rewritten vertices.
    pub bytes_uploaded: u64,
    /// Pose slots syncs wrote from the world.
    pub poses_written: u64,
    /// Marked pose rows inspected, including removals, in development builds.
    pub pose_rows_visited: u64,
    /// Relevant owner poses visited for producer sync, in development builds.
    pub producer_pose_visits: u64,
    /// Ownership probes for pose notifications, in development builds.
    pub producer_pose_probes: u64,
    /// Pose-order keys evaluated, in development builds.
    pub order_keys_evaluated: u64,
    /// Order-buffer entries rewritten by pose ordering, in development builds.
    pub order_entries_written: u64,
    /// Comparisons in the record key index, in development builds.
    pub record_key_comparisons: u64,
    /// Uses of payloads and pose runs counted again, in development builds.
    pub record_uses_counted: u64,
    /// Sparse pose-set visits during pose updates and finishes, in development builds.
    pub pose_set_visits: u64,
    /// Keyed operations on the pose membership ordered maps (each `get`, `get_mut`,
    /// `first_key_value`, `insert` and `remove`), in development builds.
    pub pose_set_lookups: u64,
    /// Pose mirror write calls during pose sync and finish, in development builds.
    pub pose_mirror_writes: u64,
    /// Logical pose rows retained for readers, in development builds.
    pub logical_pose_writes: u64,
    /// Free-run index steps during pose-run releases, in development builds.
    pub free_run_steps: u64,
    /// Records producers set, the world's and every view's overlay's.
    pub records_written: u64,
    /// Records producers removed.
    pub records_removed: u64,
    /// Payload records producers allocated or rewrote.
    pub payloads_written: u64,
    /// Payload allocations still held by producers, in development builds.
    #[cfg(debug_assertions)]
    pub payloads_live: u64,
    /// Bytes frames wrote to buffers and textures: what syncs marked, what a frame
    /// that makes or grows a buffer writes whole, and each pass's uniforms.
    pub frame_bytes: u64,
    /// Frames whose byte arena grew past what was reserved for it: what the
    /// view's last frame wrote.
    pub arenas_grown: u64,
    pub draws: u64,
    pub passes: u64,
    pub named_targets_made: u64,
    pub named_targets_released: u64,
    /// Owner comparisons on named target lookups and targets retired, in development builds.
    pub named_targets_visited: u64,
    /// Sampling-group owner comparisons when preparing and binding, respectively.
    #[cfg(debug_assertions)]
    pub sampling_group_comparisons: [u64; 2],
    /// Bytes frames wrote into array layers, in development builds.
    pub layer_bytes: u64,
}

pub use crate::faults::RenderFault;

/// One producer, what it registered and its records.
pub(crate) struct Slot {
    pub producer: Box<dyn Producer>,
    pub registered: Registered,
    pub shader: Shader,
    /// The shader's key, where the session installed keys.
    #[cfg(not(target_arch = "wasm32"))]
    pub key: Option<exact_gpu_device::ShaderKey>,
    pub store: Store,
    moved: Vec<(Scope, Owner)>,
}

/// What the renderer keeps of one view, under its id.
#[derive(Default)]
pub(crate) struct Seat {
    /// The serial of the view's overlay the renderer has read up to.
    pub serial: Option<u64>,
    /// The world history read with this view's last overlay.
    world: std::cell::RefCell<Option<Box<dyn crate::producer::RestartCursor>>>,
    /// The rows of the overlay that a producer was given.
    known: OrderedSet<(Owner, u64)>,
    /// The tick the view was last read at.
    pub tick: Option<Tick>,
    pub pixels: [u32; 2],
    pub scale: f32,
    pub safe_area: exact_game_core::Insets,
    pub has_pixel: bool,
    /// The view's camera at the tick it was read at, and at the tick before.
    pub camera: Option<Camera>,
    pub before: Option<Camera>,
    pub rig_moving: bool,
    pub presentation: Option<Lifetime>,
    /// Advances when a read changed what the view alone shows.
    pub epoch: u64,
    /// The last frame drawn for the view.
    pub stamp: Option<Stamp>,
    /// The bytes the view's last frame wrote, reserved for its next.
    pub arena: usize,
    pub schedule: Vec<crate::ScheduledPass>,
    pub linear_scene: Option<bool>,
}

/// Turns one world's changed poses and looks into frames of device commands. It is
/// not generic over a game: it reads a `Sim` through the core's public interface.
pub struct Renderer {
    pub(crate) identity: u64,
    pub(crate) capabilities: Capabilities,
    pub(crate) slots: Vec<Slot>,
    pub(crate) notify_pose: NotifyPose,
    pub(crate) culling: Option<&'static crate::spatial::Hooks>,
    pub(crate) deadlines: Vec<(usize, crate::producer::Deadline)>,
    pub(crate) plain: Option<&'static crate::frame::PlainFrame>,
    /// The optional producer that installs post scheduling.
    pub(crate) post: Option<(usize, &'static crate::post::PostHooks)>,
    /// The producer that draws each look, by the look's id.
    /// Bounded by the look kinds registered by the renderer's capability crates.
    pub(crate) producer_of: KeyMap<u64, u32>,
    pub(crate) poses: Poses,
    /// What the renderer has read of the simulation: its history, its revision,
    /// its tick and its look store's serial.
    pub(crate) lifetime: Option<Lifetime>,
    revision: Revision,
    pub(crate) tick: Tick,
    pub(crate) write_globals: crate::time::Write,
    pub(crate) serial: u64,
    /// The rows of the simulation's looks that a producer was given.
    known: OrderedSet<(Owner, u64)>,
    /// Bounded by the views currently attached to this renderer.
    pub(crate) seats: KeyMap<ViewKey, Seat>,
    pub(crate) gpu: Gpu,
    pub(crate) target_format_fixed: bool,
    pub(crate) counters: RenderCounters,
    pub(crate) last_sync: u64,
    /// Reused by synchronization and frame sorts after their largest call.
    pub(crate) sort: exact_game_core::data::SortScratch,
    breaks: Vec<u32>,
    /// Advances at each sync that changed what every view shows, and at a rebuild.
    pub(crate) epoch: u64,
    pub(crate) state: PoseMap,
    moved_entities: Vec<u32>,
    faults: u128,
    pub(crate) pixel: Option<Box<dyn PixelHook>>,
    pub(crate) retired_post_views: Vec<u32>,
    /// What a producer that registered an array installed.
    layers: Option<&'static crate::layers::LayerHooks>,
    arrival: bool,
    pub(crate) waiting: Option<Box<dyn crate::arrival::Waits>>,
    #[cfg(debug_assertions)]
    pub(crate) last_picture_writer: Option<u32>,
    #[cfg(debug_assertions)]
    pub(crate) arrival_work: [u64; 3],
    /// The producer that declared depth passes, and the post producer's frame
    /// with them merged.
    pub(crate) depth: Option<usize>,
    pub(crate) frame_step: Option<crate::gpu::buffers::Step>,
    pub(crate) merged: Option<crate::phases::Draw>,
    /// What draws a pass with its blended phase, and the phase, once a
    /// producer declares it.
    pub(crate) blended: Option<(crate::phases::Phase, Box<dyn crate::phases::Blended>)>,
    /// Which views draw each world geometry, once a host tracks them.
    pub(crate) world_views: Option<Box<dyn crate::records::GeometryViews>>,
    /// The views a game asked to be lit, and those attached.
    pub(crate) lit: crate::lit::Lit,
    /// The game's shader keys, once its session installed them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) keys: Option<crate::ShaderKeys>,
    /// Whether registrations record their selections (`record_selections`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) record: bool,
}

impl Renderer {
    /// A renderer for a device in `generation`. It holds no handle until its
    /// first frame. The host assigns `identity` once per renderer lifetime, never
    /// reusing it while any token from that lifetime can remain. It is independent
    /// of the device generation and is never encoded in a frame. Its frames
    /// record what they draw, so a second view it seats tracks from there; a
    /// host that seats one view only constructs [`Renderer::single`].
    pub fn new(capabilities: Capabilities, generation: u32, identity: u64) -> Renderer {
        let mut renderer = Self::single(capabilities, generation, identity);
        renderer.record_view_geometry();
        renderer
    }

    /// A renderer that draws through its post producer. Register that producer
    /// before drawing or uploading. A page that always does so links only its schedule.
    pub fn for_post(capabilities: Capabilities, generation: u32, identity: u64) -> Self {
        Self::empty(capabilities, generation, identity, None)
    }

    pub(crate) fn empty(
        capabilities: Capabilities,
        generation: u32,
        identity: u64,
        plain: Option<&'static crate::frame::PlainFrame>,
    ) -> Self {
        Renderer {
            plain,
            identity,
            capabilities,
            slots: Vec::new(),
            notify_pose: PoseMap::notify::<false>,
            culling: None,
            deadlines: Vec::new(),
            post: None,
            producer_of: KeyMap::new(),
            poses: Poses::default(),
            lifetime: None,
            revision: Revision(0),
            tick: Tick(0),
            write_globals: |gpu, w, _, _, bytes| gpu.globals(w, bytes),
            serial: 0,
            known: OrderedSet::new(),
            seats: KeyMap::new(),
            gpu: Gpu::new(
                generation,
                capabilities.contains(Capabilities::TRANSIENT_ATTACHMENTS),
                crate::TARGET_FORMAT,
            ),
            target_format_fixed: false,
            counters: RenderCounters::default(),
            last_sync: 0,
            sort: exact_game_core::data::SortScratch::new(),
            breaks: Vec::new(),
            epoch: 0,
            state: PoseMap::default(),
            moved_entities: Vec::new(),
            faults: 0,
            pixel: None,
            retired_post_views: Vec::new(),
            layers: None,
            arrival: false,
            waiting: None,
            #[cfg(debug_assertions)]
            last_picture_writer: None,
            #[cfg(debug_assertions)]
            arrival_work: [0; 3],
            depth: None,
            frame_step: None,
            merged: None,
            blended: None,
            world_views: None,
            lit: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            keys: None,
            #[cfg(not(target_arch = "wasm32"))]
            record: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Installs the game's shader keys, for an executor that compiles no source:
    /// from here on every shader module is created by its key. Refuses, naming
    /// each, a registration whose selection the table lacks, whose text has no
    /// selection or whose row is keyed for another text, and keys installed after
    /// a frame made a module; a refusal changes nothing (`prepare_shader_keys`).
    pub fn install_shader_keys(&mut self, keys: crate::ShaderKeys) -> Result<(), String> {
        let prepared = self.prepare_shader_keys(keys)?;
        self.commit_shader_keys(prepared);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Each producer's selection, in the order `shaders` gives their text: what a
    /// game's build bakes, and what a session finds a key by.
    pub fn selections(&self) -> Vec<Option<crate::Selection>> {
        self.slots
            .iter()
            .map(|slot| selection(&slot.registered))
            .collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// The game's table as this renderer's registrations make it: each selection's
    /// row from the key `key_of` gives its text, and the pixel clear's where a
    /// producer attaches pixel views. What a game's build writes before its bundle's
    /// manifest; text with no selection has no row.
    pub fn shader_table(
        &self,
        key_of: impl Fn(&str) -> exact_gpu_device::ShaderKey,
    ) -> Result<crate::ShaderKeys, String> {
        let row = |text: &str| crate::keys::Row::new(key_of(text), text);
        let mut rows = crate::TableBuilder::default();
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some(selection) = selection(&slot.registered) {
                let from = format!("producer {i} ({})", slot.registered.name);
                rows.insert(selection, row(&slot.shader.text), &from)?;
            }
        }
        if self.pixel.is_some() {
            rows.insert(pixel_clear(), row(crate::pixel::CLEAR), "the pixel clear")?;
        }
        Ok(rows.table())
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Each producer's installed key, in the order `shaders` gives their text.
    pub fn shader_keys(&self) -> Vec<Option<exact_gpu_device::ShaderKey>> {
        self.slots.iter().map(|slot| slot.key).collect()
    }

    /// Selects the format of encoded attachments before any pipeline is made.
    /// The first explicit selection fixes the format. Linear and depth
    /// attachments keep their formats.
    #[inline]
    pub fn set_target_format(&mut self, format: Format) -> Result<(), String> {
        let current = self.gpu.target_format;
        if format != current {
            if !matches!(format, Format::Rgba8Unorm | Format::Bgra8Unorm) {
                return Err(format!(
                    "unsupported game target format {format:?}; fix: use Rgba8Unorm or Bgra8Unorm"
                ));
            }
            if self.target_format_fixed || self.gpu.made_any() {
                return Err(format!(
                    "game target format is {current:?}, requested {format:?}; fix: use the established format or open a new session"
                ));
            }
            self.gpu.target_format = format;
        }
        self.target_format_fixed = true;
        Ok(())
    }

    /// The format a host must use for the view's colour target.
    #[inline]
    pub fn target_format(&self) -> Format {
        self.gpu.target_format
    }

    /// Enables multisample anti-aliasing for scene colour passes (such as
    /// `SampleCount::Four`). Select before the first frame. Confirming the same
    /// sample count keeps the current attachments.
    pub fn msaa(&mut self, samples: exact_gpu_device::SampleCount) {
        if samples == self.gpu.samples() {
            return;
        }
        assert!(
            !self.gpu.made_any(),
            "set MSAA sample count before drawing the first frame"
        );
        self.gpu.set_samples(samples);
    }

    /// The device capabilities the renderer was made for.
    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    /// Rewrites nonzero-start instance spans into 256-byte-aligned scratch
    /// slices so draws always pass first_instance = 0 on devices lacking
    /// Capabilities::BASE_INSTANCE (such as iOS Simulator Metal).
    pub fn set_zero_base_instance(&mut self, enabled: bool) {
        self.gpu.zero_base.set_enabled(enabled);
    }

    /// Asks that the view a host attaches as `view` be lit, with a linear scene a
    /// lit post producer added before encodes; a host attaches every other view
    /// unlit. An id of 64 or more, or no lit post yet, changes nothing, and the
    /// host refuses it where it was made ([`Renderer::unlit`]).
    pub fn light(&mut self, view: ViewId) {
        let posted = self.post.is_some_and(|(_, hooks)| hooks.filter.is_some());
        let dropped = [RenderFault::UnlitDropped, RenderFault::LitPostUnchecked];
        let dropped = dropped.map(|fault| self.fault(fault));
        self.lit.state(view, posted, dropped);
    }

    /// Whether a game asked that `view` be lit ([`Renderer::light`]).
    pub fn lit(&self, view: ViewId) -> bool {
        self.lit.asked(view)
    }

    /// A capability registers once, before the first sync.
    ///
    /// # Panics
    /// After the first sync; when the producer registers no name, no pipeline, or
    /// a payload record that is not a multiple of four bytes; when a look it
    /// declares is already drawn by another producer; and, once the session
    /// installed shader keys, when the table refuses its shader, as `try_add`
    /// refuses it, with the renderer as it was.
    #[inline]
    pub fn add<P: Producer>(&mut self, producer: P) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(refusal) = self.add_boxed(producer.into_boxed()) {
            panic!("{refusal}");
        }
        #[cfg(target_arch = "wasm32")]
        self.add_boxed(producer.into_boxed());
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Adds a capability as `add` does, and refuses as a value, with the renderer
    /// as it was, a shader the installed keys refuse (LLP 1187 D3).
    pub fn try_add<P: Producer>(&mut self, producer: P) -> Result<(), String> {
        self.add_boxed(producer.into_boxed())
    }

    #[inline(never)]
    fn add_boxed(&mut self, mut producer: Box<dyn Producer>) -> crate::keyed::Added {
        if self.lifetime.is_some() {
            crate::refusal::producer_after_sync();
        }
        let mut registered = Registered {
            renderer: self.identity,
            owner: self.slots.len() as u32,
            #[cfg(not(target_arch = "wasm32"))]
            record: self.record,
            ..Registered::default()
        };
        producer.register(&mut Registrar {
            registered: &mut registered,
        });
        // The shader and its key, before anything of the renderer changes: a
        // shader the installed keys refuse leaves it as it was.
        #[cfg(not(target_arch = "wasm32"))]
        let (shader, key) = {
            #[cfg(exact_baked_shaders)]
            let shader = Shader {
                name: registered.name,
                text: String::new(),
            };
            #[cfg(not(exact_baked_shaders))]
            let shader = {
                let mut shader = Shader::assemble(registered.name, &registered.shader);
                if let Some(time) = registered.time {
                    (time.shader)(&mut shader.text);
                }
                shader
            };
            let key = match &self.keys {
                Some(keys) => Some(key_of(keys, &registered, &shader.text)?),
                None => None,
            };
            (shader, key)
        };
        if let Some(hooks) = registered.post {
            assert!(self.post.is_none(), "add one post producer to the renderer");
            self.post = Some((self.slots.len(), hooks));
            if hooks.filter.is_some() {
                self.gpu.has_lit_post = true;
            }
        }
        let name = registered.name;
        if name.is_empty() {
            crate::refusal::producer_unnamed();
        }
        if registered.pipelines.is_empty() {
            crate::refusal::producer_no_pipeline(name);
        }
        if !registered.payload.is_multiple_of(4) {
            crate::refusal::producer_payload_align(name, registered.payload);
        }
        if let Some(hooks) = registered.layers {
            (hooks.admit)(&self.slots, &registered);
            if hooks.mips || self.layers.is_none() {
                self.layers = Some(hooks);
            }
        }
        if let Some(admit) = registered.admit[0] {
            admit(self, &registered);
        }
        for admit in registered.admit[1..].iter().flatten() {
            admit(self, &registered);
        }
        if let Some((init, cfg)) = registered.pixel {
            init(registered.owner as usize, cfg, &mut self.pixel);
        }
        for (id, look) in &registered.looks {
            if let Some(&taken) = self.producer_of.get(*id) {
                crate::refusal::duplicate_look(
                    name,
                    look,
                    self.slots[taken as usize].registered.name,
                );
            }
            self.producer_of.set(*id, self.slots.len() as u32);
        }
        if let Some(deadline) = registered.deadline {
            self.deadlines.push((self.slots.len(), deadline));
        }
        let mut store = Store::new(registered.payload);
        if let Some(hooks) = registered.clipping {
            store.clip_hooks = Some(hooks);
            store.clips = Some(Box::default());
        }
        if let Some(initial) = registered.initial.take() {
            if let Some(payloads) = initial.payloads {
                self.counters.bytes_uploaded +=
                    payloads.mirror.len() as u64 * registered.payload as u64;
                self.counters.payloads_written += payloads.mirror.len() as u64;
                #[cfg(debug_assertions)]
                {
                    self.counters.payloads_live += payloads.mirror.len() as u64;
                }
                store.payloads = payloads;
            }
            if let Some(spatial) = initial.spatial {
                spatial.install(self, &mut store);
                store.seams = Some(spatial);
            }
        }
        self.arrival |= registered.arrival;
        store.track_poses = registered.wants_poses;
        store.has_pose_order = registered.pose_order.is_some();
        #[cfg(all(target_arch = "wasm32", exact_baked_shaders))]
        compile_error!("wasm32 uses WebGPU runtime WGSL, not exact_baked_shaders");
        #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
        let mut shader = Shader::assemble(name, &registered.shader);
        if let Some(time) = registered.time {
            self.write_globals = time.write;
            self.gpu.globals_bytes = crate::gpu::GLOBALS_BYTES + 16;
            #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
            (time.shader)(&mut shader.text);
        }
        self.slots.push(Slot {
            producer,
            shader,
            #[cfg(not(target_arch = "wasm32"))]
            key,
            store,
            moved: Vec::new(),
            registered,
        });
        #[cfg(not(target_arch = "wasm32"))]
        return Ok(());
    }

    /// Every shader the renderer can assemble: the core's text, then a producer's.
    pub fn shaders(&self) -> Vec<Shader> {
        self.slots.iter().map(|slot| slot.shader.clone()).collect()
    }

    /// Whether a fault was injected. A delivery build has none unless it is a
    /// seeded check build.
    pub(crate) fn fault(&self, fault: RenderFault) -> bool {
        cfg!(any(debug_assertions, exact_post_seed)) && self.faults & (1 << fault as u32) != 0
    }

    /// Breaks a behaviour on purpose, for a check to refuse.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject(&mut self, fault: RenderFault) {
        self.faults |= 1 << fault as u32;
        self.gpu.faults = self.faults;
        for slot in &mut self.slots {
            slot.store.faults = self.faults;
            if fault == RenderFault::RevisionNearItsLimit {
                slot.store.revision = u64::MAX - 2;
            }
        }
        self.poses.seed_sets(
            self.fault(RenderFault::AllocatingPoseSets),
            self.fault(RenderFault::DensePoseSets),
        );
        self.poses.instances.collide = self.fault(RenderFault::InstanceTakesEntitySlot);
        self.poses
            .seed_reads(self.fault(RenderFault::UncountedPoseReads));
        self.poses.set_faults(
            self.fault(RenderFault::ScanFreeRuns),
            self.fault(RenderFault::OmitMapWriteLookups),
            self.fault(RenderFault::ExtraPoseLookup),
        );
        self.sort
            .set_fault(if self.fault(RenderFault::AllocateSort) {
                exact_game_core::data::SortFault::Allocate
            } else {
                exact_game_core::data::SortFault::None
            });
    }

    /// Breaks the browser post picture in its seeded release build.
    #[doc(hidden)]
    #[cfg(all(not(debug_assertions), exact_post_seed))]
    pub fn inject(&mut self, fault: RenderFault) {
        assert_eq!(fault, RenderFault::PostSkipped);
        self.faults |= 1 << fault as u32;
    }

    /// The seat a view is kept under.
    pub(crate) fn id(&self, view: &View) -> ViewId {
        match self.fault(RenderFault::AllViewsOne) {
            true => ViewId(0),
            false => view.id(),
        }
    }

    /// Records the blended phase visited to order them, its sorts, the orders
    /// it keeps, the batches it compared, spans it visited and allocations it
    /// made to find whether an order holds, and the orders it visited to drop
    /// those under a wrapped revision; development builds only.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn blended_work(&self) -> [u64; 7] {
        self.blended.as_ref().map_or([0; 7], |b| b.1.work())
    }

    /// Work done since the renderer was made.
    pub fn counters(&self) -> RenderCounters {
        #[allow(unused_mut)]
        let mut counters = self.counters;
        #[cfg(debug_assertions)]
        {
            counters.drawn_pose_admissions = self.poses.admissions.get();
            counters.arrival_work = self.arrival_work;
            counters.layer_bytes += self.gpu.layer_bytes;
        }
        #[cfg(debug_assertions)]
        {
            counters.order_keys_evaluated = self
                .slots
                .iter()
                .map(|s| s.store.order_keys_evaluated)
                .sum();
            counters.record_key_comparisons =
                self.slots.iter().map(|s| s.store.key_comparisons()).sum();
            let uses = self.slots.iter().map(|s| s.store.uses_counted.get());
            counters.record_uses_counted = uses.sum();
            let (v, l, w, s) = self.poses.counters();
            (counters.pose_set_visits, counters.pose_set_lookups) = (v, l);
            counters.target_visits += self.gpu.attachment_size_visits;
            (counters.pose_mirror_writes, counters.free_run_steps) = (w, s);
        }
        #[cfg(debug_assertions)]
        {
            (
                counters.named_targets_made,
                counters.named_targets_released,
                counters.named_targets_visited,
            ) = self.gpu.named_counts();
            counters.sampling_group_comparisons = [
                self.gpu.sampling_lookup_comparisons.get(),
                self.gpu.sampling_bind_comparisons.get(),
            ];
        }
        counters
    }
}

#[cfg(all(test, debug_assertions))]
#[path = "../tests/unit/counted_membership.rs"]
mod counted_membership;
