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
use crate::records::{PoseUse, Store};
use crate::shader::Shader;
use exact_game_core::data::{KeyMap, KeySet, OrderedSet};
use exact_game_core::math::Pose;
use exact_game_core::{
    Camera, Change, Component, Lifetime, Looks, Owner, PresentReport, Revision, Settings, Sim,
    Tick, View, ViewId, WorldPose,
};
use exact_gpu_device::{Capabilities, Format};

mod world;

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

/// A view's seat while its read runs. It is put back when the read returns; when
/// the read unwinds, it is put back as it was found, and its next read starts over.
struct Seated<'r> {
    renderer: &'r mut Renderer,
    id: ViewId,
    seat: Seat,
    presentation: Option<Lifetime>,
    had_seat: bool,
    read: bool,
}

impl Drop for Seated<'_> {
    fn drop(&mut self) {
        let mut seat = std::mem::take(&mut self.seat);
        // Only a build whose panics unwind reaches here with the read unfinished.
        if cfg!(panic = "unwind") && !self.read {
            seat.presentation = self.presentation.take();
            if !(self.had_seat
                || !seat.known.is_empty()
                || !seat.schedule.is_empty()
                || seat.serial.is_some())
            {
                return;
            }
            // The seat keeps what it was given, and its next read starts
            // over: the view shown next may hold another store.
            seat.serial = None;
        }
        self.renderer.seats.set(ViewKey(self.id), seat);
    }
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
        self.gpu.zero_base.enabled = enabled;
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
        #[cfg(target_arch = "wasm32")]
        let mut shader = Shader::assemble(name, &registered.shader);
        if let Some(time) = registered.time {
            self.write_globals = time.write;
            self.gpu.globals_bytes = crate::gpu::GLOBALS_BYTES + 16;
            #[cfg(target_arch = "wasm32")]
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

    /// Whether the simulation is another, or its look store started over (a
    /// restore, a load), since the renderer last read it.
    #[inline(always)]
    fn starts_over(&self, sim: &Sim) -> bool {
        self.lifetime.as_ref() != Some(sim.lifetime()) || sim.looks().starts_over(self.serial)
    }

    /// After each present, and after each run of a view: reads what changed since
    /// the last sync (poses by marks, looks by their stores' changes, breaks) and
    /// marks the uploads, which the next frame carries. Its work is in proportion
    /// to what changed. A sync with nothing presented and no view run since the
    /// last does nothing.
    ///
    /// A new tick turns the upload buffers; a same-tick present replaces only
    /// the current buffer. Breaks write both. Logical poses remain independent
    /// of that rotation, so comparisons and producer reads see the latest value.
    /// Changed owners are routed to their record subscriptions and retained per
    /// producer and scope until consumed. Each supplied view has run `Sim::view`.
    ///
    /// # Panics
    /// When the simulation presented twice since the last sync, so the pose
    /// before would be an older tick's; nothing is read then.
    pub fn sync(&mut self, sim: &Sim, views: &[&View]) {
        self.read(sim, &mut views.iter().copied(), None);
    }

    fn read(
        &mut self,
        sim: &Sim,
        views: &mut dyn Iterator<Item = &View>,
        mut affected: Option<&mut Vec<ViewId>>,
    ) {
        let over = self.starts_over(sim);
        let looks = sim.looks();
        let same = self.lifetime.as_ref() == Some(sim.lifetime());
        // An emptied store is read from its start; any other second present was missed.
        let restored = looks.starts_over(looks.serial().saturating_sub(2));
        if same && looks.serial() > self.serial + 1 && !restored {
            crate::refusal::missed_present(looks.serial() - self.serial);
        }
        let before = self.counters;
        self.moved_entities.clear();
        if self.fault(RenderFault::SharedPoseList) {
            for slot in &mut self.slots {
                slot.moved.clear();
                slot.store.clear_pending();
            }
        }
        #[cfg(debug_assertions)]
        let replay = self.fault(RenderFault::ArrivalReadsWorld)
            && self.waiting.as_ref().is_some_and(|w| w.ready());
        #[cfg(not(debug_assertions))]
        let replay = false;
        if !same || looks.serial() != self.serial || replay {
            self.read_world(sim, same, affected.as_deref_mut());
        }
        let world = self.counters;
        for view in views {
            self.read_view(sim, view, over, affected.as_deref_mut());
        }
        let views = self.counters;
        #[cfg(debug_assertions)]
        {
            self.arrival_work[0] += 1;
            if self.fault(RenderFault::ArrivalIdleScan) {
                for slot in &self.slots {
                    std::hint::black_box(slot.registered.owner);
                    self.arrival_work[1] += 1;
                }
            }
        }
        if let Some(waiting) = self.waiting.take() {
            waiting.sync(self);
        }
        self.counters.bytes_uploaded += self.poses.finish(
            self.fault(RenderFault::StalePose),
            self.fault(RenderFault::PoseRunSlotBySlot),
        );
        if let Some(hooks) = self.culling {
            (hooks.sync)(self);
        }
        self.last_sync = self.counters.bytes_uploaded - before.bytes_uploaded;
        // A record removed marks no byte of its own and still changes the picture.
        if world != before || self.counters != views {
            self.epoch += 1;
        }
    }

    fn observed(&self, slot: u32) -> Pose {
        if self.fault(RenderFault::PhysicalPoseComparison) {
            self.poses.pair(slot).1
        } else {
            self.state.get(slot)
        }
    }

    fn write_pose(&mut self, slot: u32, pose: Pose, breaks: bool) {
        if self.state.used(slot) {
            self.state.set(slot, pose);
            if cfg!(debug_assertions) {
                self.counters.logical_pose_writes += 1;
            }
        }
        self.counters.bytes_uploaded += self.poses.write(slot, &pose, breaks);
    }

    fn moved(&mut self, slot: u32, pose: &Pose, equal: bool) {
        if self.fault(RenderFault::ProbeEveryMover) {
            self.moved_entities.push(slot);
        }
        (self.notify_pose)(
            &self.state,
            (slot, equal),
            pose,
            &mut self.slots,
            &mut self.counters,
            self.faults,
        );
    }

    fn write_entity_pose(&mut self, index: u32, pose: Pose, breaks: bool, check_moved: bool) {
        if check_moved {
            let equal = self.observed(index) == pose;
            if breaks || !equal {
                self.moved(index, &pose, equal);
            }
        }
        self.write_pose(index, pose, breaks);
        self.counters.poses_written += 1;
    }

    // The marked-page loop keeps break-only reads out of its instruction path.
    #[inline(never)]
    fn settle_breaks(
        &mut self,
        pages: &exact_game_core::Pages<'_, WorldPose>,
        pending: &mut &[u32],
        marked: Option<(usize, &[u64; 8])>,
        wants_poses: bool,
    ) {
        while let Some((&index, rest)) = pending.split_first() {
            if let Some((number, words)) = marked {
                let per = pages.rows();
                let start = number * per;
                if index as usize >= start + per {
                    break;
                }
                let row = (index as usize).wrapping_sub(start);
                if row < per && words[row / 64] >> (row % 64) & 1 != 0 {
                    *pending = rest;
                    continue;
                }
            }
            if cfg!(debug_assertions) {
                self.counters.pose_rows_visited += 1;
            }
            if let Some(pose) = pages.get(index) {
                self.write_entity_pose(index, pose.0, true, wants_poses);
            }
            *pending = rest;
        }
    }

    /// Reads one view's changed overlay, size and camera.
    fn read_view(
        &mut self,
        sim: &Sim,
        view: &View,
        over: bool,
        affected: Option<&mut Vec<ViewId>>,
    ) {
        let id = self.id(view);
        let existing = self.seats.remove(ViewKey(id));
        let had_seat = existing.is_some();
        let seat = existing.unwrap_or_default();
        // A read that unwinds leaves the seat it found, not a half-read one.
        let seated = &mut Seated {
            presentation: seat.presentation.clone(),
            renderer: self,
            id,
            seat,
            had_seat,
            read: false,
        };
        seated
            .renderer
            .read_seat(sim, view, over, id, (&mut seated.seat, affected));
        seated.read = true;
    }

    /// Reads a view into its seat, taken out of the renderer while it is read.
    fn reorder_scope(&mut self, scope: Scope) {
        let to_end = self.fault(RenderFault::OrderToItsEnd);
        let state = &self.state;
        for slot in &mut self.slots {
            let (bytes, writes) = (slot.store.edits.reorder)(slot, scope, state, to_end);
            self.counters.bytes_uploaded += bytes;
            self.counters.records_written += writes;
            #[cfg(debug_assertions)]
            {
                self.counters.order_entries_written += bytes / 4;
            }
        }
    }

    /// Has each row's producer turn it into records, then places the instances.
    fn draw_looks<'a>(
        &mut self,
        scope: Scope,
        looks: &'a Looks,
        rows: Rows<'a>,
        breaks: bool,
        state: (bool, bool, crate::producer::RestartRead<'a>),
        source: (
            Tick,
            Option<Tick>,
            Option<&exact_game_core::Read>,
            Option<&mut Vec<ViewId>>,
        ),
    ) {
        let (tick, previous_tick, world, mut affected) = source;
        let (gone, starts_over, restart) = state;
        let Rows { mut by, mut placed } = rows;
        by.resize_with(self.slots.len(), Vec::new);
        for owner in &placed {
            if let Some(slot) = self.poses.slot(&(scope, owner.clone())) {
                let now = looks
                    .row::<Place>(owner)
                    .filter(|_| !gone)
                    .map_or(Pose::IDENTITY, |(place, _)| place.0);
                if self.observed(slot) != now {
                    self.moved(slot, &now, false);
                }
            }
        }
        let faults = [
            RenderFault::Unsorted,
            RenderFault::OrderToItsEnd,
            RenderFault::OwnPosesSnap,
            RenderFault::UncheckedAllocation,
        ];
        let faults = faults.map(|fault| self.fault(fault));
        let tie_by_slot = self.fault(RenderFault::TieBySlot);
        let scan = self.fault(RenderFault::PoseScan);
        #[cfg(debug_assertions)]
        let physical = self.fault(RenderFault::PhysicalPoseComparison);
        #[cfg(debug_assertions)]
        let probe_all = self.fault(RenderFault::ProbeEveryMover);
        let search = self.fault(RenderFault::SearchChangedLook);
        let cached = self.fault(RenderFault::CachedOwnerPose);
        let stale_owner = self.fault(RenderFault::StaleOwnerGeneration);
        // Bounded by the world's scope plus the renderer's attached views.
        let mut shared = KeySet::new();
        for (producer, (slot, rows)) in self.slots.iter_mut().zip(&by).enumerate() {
            #[cfg(debug_assertions)]
            let stale: Vec<_> = rows
                .iter()
                .filter(|_| physical)
                .filter_map(|row| match row.key().0 {
                    Owner::Entity(e) => Some((e.index, self.poses.pair(e.index).1)),
                    _ => None,
                })
                .collect();
            let reader = crate::producer::PoseRead {
                state: &self.state,
                poses: &self.poses.entities,
                world,
                looks,
                gone,
                cached,
                stale_owner,
                #[cfg(debug_assertions)]
                stale: &stale,
            };
            let pose = |owner: &Owner| reader.get(owner);
            let mut moved = Vec::new();
            if slot.registered.wants_poses
                || !slot.moved.is_empty()
                || slot.registered.pose_order.is_some()
            {
                #[cfg(debug_assertions)]
                if probe_all {
                    for index in &self.moved_entities {
                        std::hint::black_box(slot.store.get(&(
                            scope,
                            Owner::Entity(exact_game_core::Entity {
                                index: *index,
                                generation: 0,
                            }),
                            0,
                        )));
                        self.counters.producer_pose_probes += 1;
                    }
                }
                let start = slot.moved.partition_point(|m| m.0 < scope);
                let end = slot.moved.partition_point(|m| m.0 <= scope);
                moved.extend(
                    slot.moved
                        .drain(start..end)
                        .map(|(_, owner)| (owner.clone(), pose(&owner))),
                );
                if cfg!(debug_assertions) {
                    self.counters.producer_pose_visits += moved.len() as u64;
                    if scan && !moved.is_empty() {
                        for _ in slot.store.drawn(scope) {
                            self.counters.producer_pose_visits += 1;
                        }
                    }
                }
            }
            if rows.is_empty()
                && moved.is_empty()
                // A post producer hears a view's last sync too: it takes the view down there.
                && !(scope.is_some() && slot.registered.post.is_some())
            {
                continue;
            }
            slot.store.tie_by_slot = tie_by_slot;
            let changes = Changes {
                looks,
                rows,
                gone,
                search,
                moved: &moved,
                pose: Some(&reader),
                tick,
                previous_tick,
                starts_over,
                restart,
            };
            let mut records = Records {
                waiting: &mut self.waiting,
                store: &mut slot.store,
                scope,
                poses: &mut self.poses.instances,
                geometry: &mut slot.registered.geometry,
                counters: &mut self.counters,
                producer: slot.registered.name,
                owner: slot.registered.owner,
                renderer: self.identity,
                payload: slot.registered.payload,
                faults,
                shared: &mut shared,
                world_views: self.world_views.as_deref(),
            };
            slot.producer.sync(&changes, &mut records);
            self.state
                .update(producer, &mut slot.store, &self.poses, &mut self.counters);
        }
        if !self.fault(RenderFault::SharedAsleep) {
            if !shared.is_empty() && self.fault(RenderFault::OverlayWakesAll) {
                shared.insert(ScopeKey(None));
            }
            for scope in shared.iter() {
                match scope.0 {
                    None => self.epoch = self.epoch.wrapping_add(1),
                    Some(id) => {
                        if let Some(seat) = self.seats.get_mut(ViewKey(id)) {
                            seat.epoch += 1;
                            if let Some(affected) = &mut affected {
                                affected.push(id);
                            }
                        }
                    }
                }
            }
        }
        // An instance's slot holds its `Place`: written when the place changes,
        // and when a record first takes the slot. One that has no place, or lost
        // it, holds the identity.
        placed.extend(self.poses.taken().into_iter().map(|(_, owner)| owner));
        exact_game_core::data::shared_sort_by_with(&mut placed, &mut self.sort, Ord::cmp);
        placed.dedup();
        for owner in placed {
            let Some(slot) = self.poses.slot(&(scope, owner.clone())) else {
                continue;
            };
            match looks.row::<Place>(&owner).filter(|_| !gone) {
                Some((place, _)) => self.write_pose(slot, place.0, breaks),
                None if self.fault(RenderFault::KeepsRemovedPose) => {}
                None => self.write_pose(slot, Pose::IDENTITY, true),
            }
        }
    }

    /// What a host calls: steps the simulation `n` ticks, and after each of the
    /// two presents runs each view's `view` (`Sim::view`) and syncs, so both
    /// generations of every pose and camera are the last two ticks'. A host then
    /// calls [`Renderer::frame`] for each view; nothing else is needed to draw.
    /// With `n` zero it presents the simulation as it is, which changes nothing
    /// when nothing was edited.
    ///
    /// A restarted simulation is presented and read before stepping, preserving
    /// interpolation from the restored poses.
    pub fn advance(
        &mut self,
        sim: &mut Sim,
        views: &mut [&mut View],
        n: u64,
        settings: &Settings,
    ) -> PresentReport {
        let over = self.starts_over(sim) && !self.fault(RenderFault::AdvanceUnread);
        if over {
            if self.lifetime.is_some() && sim.looks().serial() == sim.looks().reset_serial() {
                sim.present(settings);
            }
            for view in views.iter_mut() {
                sim.prepare_view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        }
        let last = sim.tick().0 + n;
        let mut read = |sim: &Sim, views: &mut [&mut View]| {
            let skipped = sim.tick().0 != last && self.fault(RenderFault::ViewsRunOnce);
            for view in views.iter_mut().filter(|_| !skipped) {
                sim.view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        };
        sim.advance_views(views, n, settings, &mut read)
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

    /// As [`Renderer::advance`], with `around` called before and after each tick
    /// ([`Sim::advance_around`]): a host with a tape presents what one without presents.
    /// It is apart from `advance`, and generic over `around`, so a host with no tape
    /// compiles none of it.
    pub fn advance_around(
        &mut self,
        sim: &mut Sim,
        views: &mut [&mut View],
        n: u64,
        settings: &Settings,
        around: &mut impl FnMut(&mut Sim, bool) -> bool,
    ) -> PresentReport {
        let over = self.starts_over(sim) && !self.fault(RenderFault::AdvanceUnread);
        if over {
            if self.lifetime.is_some() && sim.looks().serial() == sim.looks().reset_serial() {
                sim.present(settings);
            }
            for view in views.iter_mut() {
                sim.prepare_view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        }
        let last = sim.tick().0 + n;
        let mut read = |sim: &Sim, views: &mut [&mut View]| {
            let skipped = sim.tick().0 != last && self.fault(RenderFault::ViewsRunOnce);
            for view in views.iter_mut().filter(|_| !skipped) {
                sim.view(view, settings);
            }
            self.read(sim, &mut views.iter().map(|view| &**view), None);
        };
        sim.advance_around(views, n, settings, &mut read, around)
    }

    /// Forgets a view: its overlay's records, their payloads and pose slots, and
    /// what was kept under its id. A host calls it when the view is gone, after
    /// submitting [`Renderer::retire_view_target`] for its last target: only that
    /// frame destroys the device resources the view's schedules named.
    pub fn forget(&mut self, view: ViewId) {
        self.forget_view(view, None);
    }

    /// Also records the peers whose overlays changed as a result.
    #[doc(hidden)]
    pub fn forget_with_changes(&mut self, view: ViewId, affected: &mut Vec<ViewId>) {
        self.forget_view(view, Some(affected));
    }

    fn forget_view(&mut self, view: ViewId, affected: Option<&mut Vec<ViewId>>) {
        if let Some(pixel) = &mut self.pixel {
            pixel.forget(view);
        }
        if let Some(step) = self.frame_step {
            step(self, None, view, 0.0);
        }
        let seat = self.seats.remove(ViewKey(view));
        let Some(seat) = seat.filter(|_| !self.fault(RenderFault::ForgetKeeps)) else {
            return;
        };
        // Before the producers take the view down: the hook gives back what
        // the seat scheduled, and the last sync below frees what was shown.
        if let Some((_, hooks)) = self.post {
            (hooks.forget)(self, view, &seat);
        }
        for slot in &mut self.slots {
            for geometry in &mut slot.registered.geometry {
                geometry.scopes.remove(ScopeKey(Some(view)));
            }
            slot.producer.forget_view(view);
        }
        let keep = self.fault(RenderFault::GeometryUserSetKept);
        if let Some(views) = &mut self.world_views {
            views.forget(ViewKey(view), keep, &mut self.counters);
        }
        let walk = self.fault(RenderFault::ForgetWalksPeers);
        if let Some((_, blended)) = &mut self.blended {
            let _visits = blended.forget(view.0, walk);
            #[cfg(debug_assertions)]
            {
                self.counters.forget_visits += _visits;
            }
        }
        let mut rows = Rows::new();
        for (owner, look) in seat.known.iter() {
            rows.push(&self.producer_of, LookRow::Known(owner, *look));
        }
        self.draw_looks(
            Some(view),
            &Looks::default(),
            rows,
            false,
            (true, true, crate::producer::RestartRead::default()),
            (self.tick, seat.tick, None, affected),
        );
        if let Some(waiting) = self.waiting.take() {
            self.waiting = waiting.retire(Some(view));
        }
        // What a producer left of the view goes too.
        for (producer, slot) in self.slots.iter_mut().enumerate() {
            let mut _visits = 0;
            for key in slot.store.view_keys(view, walk, &mut _visits) {
                slot.store.remove(&key, &mut self.poses.instances, false);
            }
            #[cfg(debug_assertions)]
            {
                self.counters.forget_visits += _visits;
            }
            self.state
                .update(producer, &mut slot.store, &self.poses, &mut self.counters);
            slot.store.pending.erase(ScopeKey(Some(view)));
        }
        self.counters.bytes_uploaded += self.poses.finish(false, false);
    }

    /// After a lost device: forgets every handle and rebuilds in `generation`. The
    /// next frame makes everything again and writes every buffer whole. A later
    /// [`Self::rebuild_for`] counts from the newest generation held, not this one.
    pub fn rebuild(&mut self, generation: u32) {
        if self.fault(RenderFault::RebuildKeepsHandles) {
            return;
        }
        let bound = self.gpu.bound;
        #[cfg(debug_assertions)]
        {
            self.counters.layer_bytes += self.gpu.layer_bytes;
        }
        let (globals_bytes, transient, has_lit_post) = (
            self.gpu.globals_bytes,
            self.gpu.transient,
            self.gpu.has_lit_post,
        );
        self.target_format_fixed |= self.gpu.made_any();
        let msaa = self.gpu.next_samples();
        self.gpu = self.gpu.after(generation, transient);
        self.gpu.keep_samples(msaa);
        self.gpu.has_lit_post = has_lit_post;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let pixel = self.keys.as_ref().and_then(|k| k.0.get(&pixel_clear()));
            self.gpu.pixel_key = pixel.map(|row| row.key);
        }
        self.gpu.globals_bytes = globals_bytes;
        self.gpu.external = self.arrival;
        (self.gpu.faults, self.gpu.bound) = (self.faults, bound);
        // The producers keep what was written: every layer is written again, in
        // rectangles whose rows fit the bound.
        if let Some(hooks) = self
            .layers
            .filter(|_| !self.fault(RenderFault::RebuildAsksNobody))
        {
            (hooks.rebuild)(&mut self.gpu, &self.slots);
        }
        if let Some(pixel) = &mut self.pixel {
            pixel.rebuild();
        }
        self.seats.for_each_mut(|_, seat| seat.stamp = None);
        self.epoch += 1;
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

fn break_search(breaks: &[u32], index: u32, linear: bool) -> (bool, u64) {
    if linear {
        let mut comparisons = 0;
        let found = breaks.iter().any(|value| {
            comparisons += 1;
            *value == index
        });
        return (found, comparisons);
    }
    let (mut low, mut high, mut comparisons) = (0, breaks.len(), 0);
    while low < high {
        let mid = low + (high - low) / 2;
        comparisons += 1;
        match breaks[mid].cmp(&index) {
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
            std::cmp::Ordering::Equal => return (true, comparisons),
        }
    }
    (false, comparisons)
}

#[cfg(all(test, debug_assertions))]
#[path = "../tests/unit/counted_membership.rs"]
mod counted_membership;

type NotifyPose = fn(&PoseMap, (u32, bool), &Pose, &mut [Slot], &mut RenderCounters, u128);

type PoseUser = (usize, Scope, Owner, PoseUse, u32);
/// Logical poses and subscriptions kept separate from upload-buffer rotation.
/// A single world-scope pose-ordered record sits inline in `world_sub`.
#[derive(Default)]
pub(crate) struct PoseMap {
    logical: [Vec<Pose>; 2],
    world_sub: Vec<(u32, u32, u32)>,
    extra: [Vec<Vec<PoseUser>>; 2],
    sub_count: usize,
}

impl PoseMap {
    pub(crate) fn used(&self, slot: u32) -> bool {
        let (r, i) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        (r == 0 && self.world_sub.get(i).is_some_and(|s| s.2 != 0))
            || self.extra[r].get(i).is_some_and(|users| !users.is_empty())
    }

    fn set(&mut self, slot: u32, pose: Pose) {
        let (r, i) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        self.logical[r].resize(self.logical[r].len().max(i + 1), Pose::IDENTITY);
        self.logical[r][i] = pose;
    }

    pub(crate) fn get(&self, slot: u32) -> Pose {
        let (r, i) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        self.logical[r].get(i).copied().unwrap_or(Pose::IDENTITY)
    }

    #[inline]
    pub(crate) fn notify<const SPATIAL: bool>(
        &self,
        (slot, equal): (u32, bool),
        pose: &Pose,
        slots: &mut [Slot],
        counters: &mut RenderCounters,
        faults: u128,
    ) {
        let has = |f: RenderFault| cfg!(debug_assertions) && faults & (1 << f as u32) != 0;
        let equal = equal && !has(RenderFault::BreakNotifiesEveryPose);
        let (scan, eager) = (
            has(RenderFault::PoseScan),
            has(RenderFault::EvaluatePoseBeforeLook),
        );
        let fire = |s: &mut [Slot], c: &mut RenderCounters, p: usize, sc: Scope, r: u32| {
            if equal {
                return;
            }
            if s[p].registered.pose_order_y
                && self.get(slot).translation.y == pose.translation.y
                && !has(RenderFault::PoseOrderEveryMove)
            {
                return;
            }
            if cfg!(debug_assertions) {
                c.producer_pose_probes += 1;
                c.producer_pose_visits += 1 + u64::from(scan) * s[p].store.drawn(sc).count() as u64;
            }
            let rule = s[p].registered.pose_order.filter(|_| eager);
            s[p].store.moved(sc, r, pose, rule);
        };
        let (range, idx) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        if range == 0 && idx < self.world_sub.len() && self.world_sub[idx].2 != 0 {
            let (p, r, _) = self.world_sub[idx];
            fire(slots, counters, p as usize, None, r);
        }
        for (p, scope, owner, rec, _) in self.extra[range].get(idx).into_iter().flatten() {
            if SPATIAL {
                if let PoseUse::Bound(index) = rec {
                    slots[*p]
                        .store
                        .seams
                        .as_mut()
                        .unwrap()
                        .moved_bound(*index, pose);
                    continue;
                }
            }
            if let PoseUse::Order(r) = rec {
                fire(slots, counters, *p, *scope, *r);
            } else {
                if (*rec == PoseUse::Sync && equal)
                    || (*rec == PoseUse::Break && !equal && slots[*p].registered.wants_poses)
                {
                    continue;
                }
                if cfg!(debug_assertions) {
                    counters.producer_pose_probes += 1;
                }
                let key = (*scope, owner.clone());
                if let Err(at) = slots[*p].moved.binary_search(&key) {
                    slots[*p].moved.insert(at, key);
                }
            }
        }
    }

    pub(crate) fn update(
        &mut self,
        producer: usize,
        store: &mut Store,
        poses: &Poses,
        counters: &mut RenderCounters,
    ) {
        for (scope, owner, pose, record, added) in store.owner_changes.drain(..) {
            let (r, i) = ((pose >> 31) as usize, (pose & 0x7fff_ffff) as usize);
            if added && !self.used(pose) {
                self.set(pose, poses.latest(pose));
                if cfg!(debug_assertions) {
                    counters.logical_pose_writes += 1;
                }
            }
            let step = |c: u32| if added { c + 1 } else { c - 1 };
            if let (0, None, PoseUse::Order(rec)) = (r, scope, record) {
                let cur = self.world_sub.get(i).copied().unwrap_or((0, 0, 0));
                let empty = cur.2 == 0 && added && self.extra[0].get(i).is_none_or(Vec::is_empty);
                if empty || (cur.2 > 0 && cur.0 as usize == producer && cur.1 == rec) {
                    self.world_sub
                        .resize(self.world_sub.len().max(i + 1), (0, 0, 0));
                    let next = step(cur.2);
                    self.world_sub[i] = (producer as u32, rec, next);
                    self.sub_count = self.sub_count + usize::from(empty) - usize::from(next == 0);
                    continue;
                }
            }
            self.extra[r].resize_with(self.extra[r].len().max(i + 1), Vec::new);
            let users = &mut self.extra[r][i];
            let found = users
                .iter()
                .position(|u| u.0 == producer && u.1 == scope && u.2 == owner && u.3 == record);
            if let Some(p) = found {
                users[p].4 = step(users[p].4);
                if users[p].4 == 0 {
                    users.remove(p);
                    self.sub_count -= 1;
                }
            } else {
                assert!(added, "add a pose user before removing it");
                users.push((producer, scope, owner, record, 1));
                self.sub_count += 1;
            }
        }
    }
}
