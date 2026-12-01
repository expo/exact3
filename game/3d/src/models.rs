//! Rigid model looks, fixed catalogue places and shared material records.

use super::*;
use exact_game_asset::model::{ModelRecord, Node, Part, NONE};
use exact_game_asset::record::ReadSeed;
use exact_game_asset::{Arrival, Catalogue, Cells, Entry, Kind, Model, Refused, Shelf};
use exact_gpu_device::{AddressMode, Format};
use std::cell::RefCell;
use std::rc::Rc;

#[path = "model_arrival.rs"]
mod arrival;
pub use arrival::{ArrivalFault, ModelArrival};
#[path = "model_draw.rs"]
mod draw;

const CLASS: u64 = 64;
const LAYOUT: [VertexFormat; 4] = [
    VertexFormat::Float32x3,
    VertexFormat::Float32x3,
    VertexFormat::Unorm8x4,
    VertexFormat::Float32x2,
];
const POOLS: [&str; 6] = [
    "models.colour.256",
    "models.colour.512",
    "models.colour.1024",
    "models.data.256",
    "models.data.512",
    "models.data.1024",
];

/// A rigid asset at its owner's pose. An override names one material index;
/// it allocates one payload shared by all of this instance's parts. Until the
/// model's group has arrived its stand-in is drawn, a solid of the producer's
/// (under 256 shapes and 65,536 models), or with none the placeholder.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelLook {
    pub model: Model,
    pub material: u32,
    pub base: Option<[f32; 4]>,
    pub emissive: Option<[f32; 3]>,
    pub metallic: Option<f32>,
    pub roughness: Option<f32>,
    pub stand_in: Option<Solid>,
}

impl ModelLook {
    pub fn of(model: Model) -> Self {
        Self {
            model,
            material: 0,
            base: None,
            emissive: None,
            metallic: None,
            roughness: None,
            stand_in: None,
        }
    }
    pub fn material(mut self, index: u32) -> Self {
        self.material = index;
        self
    }
    pub fn base(mut self, colour: [f32; 4]) -> Self {
        self.base = Some(colour);
        self
    }
    pub fn emissive(mut self, colour: [f32; 3]) -> Self {
        self.emissive = Some(colour);
        self
    }
    pub fn metallic(mut self, metallic: f32) -> Self {
        self.metallic = Some(metallic);
        self
    }
    pub fn roughness(mut self, roughness: f32) -> Self {
        self.roughness = Some(roughness);
        self
    }
    pub fn stand_in(mut self, solid: Solid) -> Self {
        self.stand_in = Some(solid);
        self
    }
}

#[derive(Clone)]
struct HeldModel {
    entry: Entry,
    first: u32,
    geometry: Option<GeometryId>,
    payloads: Vec<PayloadId>,
    parts: Vec<Part>,
    kinds: Vec<usize>,
    nodes: Vec<Node>,
    ready: bool,
    /// The owners drawing its parts, plain and [`STOOD`], unmirrored and
    /// mirrored: a class and winding no owner has is not drawn.
    drawn: [[u32; 2]; 2],
    /// Its owners' stand-ins by class and shape, ordered: what is drawn of them.
    stands: Vec<((u64, usize), u32)>,
}
struct State {
    shelf: Shelf,
    catalogue: Vec<u8>,
    models: Vec<HeldModel>,
    layers: [u32; 6],
    /// Empty pools whose white texels still need the first group upload.
    unwritten_placeholders: u8,
    /// Each pool's layers a completed write holds, a bit a layer.
    resident: [[u64; 4]; 6],
    /// Development counts: batches given to passes, and owners visited at sync.
    work: [std::cell::Cell<u64>; 2],
    registered: bool,
}

pub trait Motion {
    fn sockets(&self) -> bool;
    fn admit(
        &self,
        arrival: &mut Arrival,
        digest: u64,
        bytes: Vec<u8>,
    ) -> Result<(), exact_game_asset::Missed>;
    fn open(&mut self, handle: u64, bytes: Vec<u8>) -> Result<Vec<u8>, Refused>;
    fn material(&self, handle: u64, part: usize, bytes: &mut [u8]);
    fn register(&mut self, r: &mut Registrar<'_>);
    fn pipeline(&mut self, r: &mut Registrar<'_>, p: Pipeline) -> PipelineId;
    fn pick(&self, original: PipelineId, handle: u64) -> PipelineId;
    fn text(&self, text: &mut String);
    fn row(&mut self, scope: Option<ViewId>, owner: &Owner, model: Option<u64>) -> Option<u32>;
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>);
    fn frame(&mut self, at: &FrameAt, out: &mut exact_game_render_core::FrameData<'_>);
    fn until(&self, view: ViewId) -> Option<exact_game_core::Tick>;
    fn lamps(
        &mut self,
        lamps: &mut crate::lamps::Lamps,
        hooks: &crate::lamps::Hooks,
        at: &FrameAt,
        out: &mut exact_game_render_core::FrameData<'_>,
        splits: Option<crate::Shadows>,
    ) {
        (hooks.frame)(lamps, at, out, splits);
    }
    fn light(
        &mut self,
        _scope: Option<ViewId>,
        _owner: &Owner,
        _time: (exact_game_core::Tick, f32),
    ) -> Option<Option<exact_game_asset::skeleton::Matrix>> {
        None
    }
    fn stand(&mut self, _scope: Option<ViewId>, _owner: &Owner, _blended: bool) {}
    fn forget(&mut self, view: ViewId);
    fn report(
        &mut self,
        handle: u64,
        part: usize,
        posed: &Posed<'_>,
        at: (Option<ViewId>, (exact_game_core::Tick, f32)),
        view: &ViewMath,
    ) -> Option<Option<Placed>>;
    fn refusals(&mut self, out: &mut Reported<'_>);
}

/// Checked catalogue places shared by the lit producer and group arrival.
/// Geometry and pictures are shared by every instance, with no registry.
#[derive(Clone)]
pub struct ModelAssets<M: Mode = ()>(Rc<RefCell<State>>, M);

fn pool(e: &Entry) -> usize {
    (e.size[0].trailing_zeros() - 8) as usize + if e.border == 1 { 0 } else { 3 }
}

/// The allocated side, layer count and bytes per mip chain of a model pool.
fn pool_shape(i: usize, count: u32) -> (u32, u32, u32) {
    let side = if count == 0 { 1 } else { 256u32 << (i % 3) };
    (side, count.max(1), (side * side * 4 - 1) / 3 * 4)
}

impl ModelAssets {
    /// Checks catalogue counts before reserving storage. Shares the host's shelf
    /// and arrival's digest checks; refuses malformed catalogue bytes, and panics
    /// naming two pictures placed on one layer.
    pub fn new(shelf: Shelf, catalogue: &[u8]) -> Result<Self, Refused> {
        let c = Catalogue::read(catalogue)?;
        let mut layers = [0; 6];
        let mut on = vec![None; 6 * 256];
        let mut first = 0;
        let mut geometry_bytes = 0u64;
        for i in 0..c.len() {
            let e = c.entry(i).ok_or(Refused::Index)?;
            if e.kind == Kind::Model {
                geometry_bytes += u64::from(e.size[0]) * 36 + u64::from(e.size[1]) * 8;
                if e.bytes as usize > exact_game_asset::model::MAX_BYTES
                    || geometry_bytes > 512 << 20
                {
                    return Err(Refused::Bound);
                }
                let Cells::Grid([parts, _]) = e.cells else {
                    return Err(Refused::Field);
                };
                first += u64::from(parts);
                if first >= 1 << 24 {
                    return Err(Refused::Bound);
                }
            } else if e.kind == Kind::ModelPicture {
                let count = e.layer.checked_add(1).ok_or(Refused::Overflow)?;
                if count > 256 {
                    return Err(Refused::Bound);
                }
                layers[pool(&e)] = layers[pool(&e)].max(count);
                let (digest, handle) =
                    *on[pool(&e) * 256 + e.layer as usize].get_or_insert((e.digest, e.handle));
                let (other, layer, pool) = (e.handle, e.layer, POOLS[pool(&e)]);
                assert!(
                    digest == e.digest || shelf.seeded(ReadSeed::PlaceUnchecked),
                    "M-layer: pictures {handle:#x} and {other:#x} are both on layer {layer} of {pool}: bake each picture into a layer of its own"
                );
            }
        }
        let pool_bytes: u64 = layers
            .iter()
            .enumerate()
            .map(|(i, &n)| {
                let (_, layers, length) = pool_shape(i, n);
                u64::from(layers) * u64::from(length)
            })
            .sum();
        if pool_bytes + geometry_bytes > 512 << 20 {
            return Err(Refused::Bound);
        }
        let _ = Arrival::models(&shelf, catalogue.to_vec(), 0, 256)?;
        let mut models = Vec::new();
        let mut first = 0;
        for e in (0..c.len())
            .filter_map(|i| c.entry(i))
            .filter(|e| e.kind == Kind::Model)
        {
            let Cells::Grid([parts, _]) = e.cells else {
                unreachable!()
            };
            models.push(HeldModel {
                entry: e,
                first,
                geometry: None,
                payloads: Vec::new(),
                parts: Vec::new(),
                kinds: vec![0; parts as usize],
                nodes: Vec::new(),
                ready: false,
                drawn: [[0; 2]; 2],
                stands: Vec::new(),
            });
            first += parts;
        }
        Ok(Self(
            Rc::new(RefCell::new(State {
                shelf,
                catalogue: catalogue.to_vec(),
                models,
                layers,
                unwritten_placeholders: layers
                    .iter()
                    .enumerate()
                    .fold(0, |mask, (i, &n)| mask | (u8::from(n == 0) << i)),
                resident: [[0; 4]; 6],
                work: Default::default(),
                registered: false,
            })),
            (),
        ))
    }
}

macro_rules! assets {
    ($mode:ty; $($generic:tt)*) => {
        impl $($generic)* ModelAssets<$mode> {
            /// The batches its models gave passes and the owners their syncs visited,
            /// counted in development builds.
            #[doc(hidden)]
            pub fn work(&self) -> [u64; 2] {
                let s = self.0.borrow();
                [s.work[0].get(), s.work[1].get()]
            }
            pub fn ready(&self, model: Model) -> bool {
                let s = self.0.borrow();
                s.models
                    .binary_search_by_key(&model.0, |m| m.entry.handle)
                    .is_ok_and(|i| s.models[i].ready)
            }
            /// Starts any declared group. A step writes at most `bound` device bytes;
            /// it must hold at least one material row and is refused below 256.
            pub fn group(&self, name: &str, bound: u32) -> Result<ModelArrival<$mode>, Refused> {
                ModelArrival::<$mode>::new(
                    self.clone(),
                    exact_game_core::data::fnv1a(name.as_bytes()),
                    bound,
                )
            }
            /// A named socket's model-space matrix after arrival. Static nodes are
            /// metadata shared by instances, never per-instance draw records.
            pub fn socket(&self, model: Model, name: &str) -> Option<[f32; 16]> {
                let s = self.0.borrow();
                let m = &s.models[s
                    .models
                    .binary_search_by_key(&model.0, |m| m.entry.handle)
                    .ok()?];
                if !m.ready {
                    return None;
                }
                let mut i = m
                    .nodes
                    .iter()
                    .position(|n| n.name == exact_game_core::data::fnv1a(name.as_bytes()))?;
                let mut matrix = m.nodes[i].matrix;
                while m.nodes[i].parent != NONE {
                    i = m.nodes[i].parent as usize;
                    let a = m.nodes[i].matrix;
                    matrix = std::array::from_fn(|j| {
                        (0..4)
                            .map(|k| a[k * 4 + j % 4] * matrix[j / 4 * 4 + k])
                            .sum()
                    });
                }
                Some(matrix)
            }
        }
    };
}
assets!((););
assets!(M; <M: Moving>);

pub(crate) struct Attached<M: Mode> {
    assets: ModelAssets<M>,
    pixels: [Vec<Vec<u8>>; 6],
    pipelines: Vec<PipelineId>,
    at: [[usize; 3]; 2],
    placeholder: Option<GeometryId>,
    missing: Vec<PipelineId>,
    /// The producer's seeded faults, as it was given them.
    faults: u64,
    motion: M,
}

type PoseOrder = fn(u64, &Pose) -> u64;

/// Each owner whose stand-in is written (`Some`) or removed, and its key's bits.
type StandIns = Vec<(Owner, Option<Solid>, u64)>;

pub(crate) struct Hooks<M: Mode> {
    pub register: fn(&mut Attached<M>, &mut Solids<M>, &mut Registrar<'_>),
    pub text: fn(&Attached<M>, &mut String),
    pub sync: fn(&Attached<M>, &Changes<'_>, &mut Records<'_>, PoseOrder, &mut StandIns),
    pub count: fn(&Attached<M>, Option<u64>, Option<u64>),
    pub draw: fn(&Attached<M>, &Solids<M>, Role, &mut Pass<'_>, [usize; 2]),
    pub report: fn(&Attached<M>, &Solids<M>, &ViewMath, &mut Reported<'_>),
    pub layer: fn(&mut Attached<M>, u32, u32) -> &mut [u8],
}

static HOOKS: Hooks<()> = Hooks {
    register: draw::register,
    text: draw::text,
    sync,
    count,
    draw: draw::draw,
    report: draw::report,
    layer: |m, binding, layer| &mut m.pixels[(binding - 2) as usize][layer as usize],
};
impl<M: Moving> Hooks<M> {
    const VALUE: Self = Self {
        register: draw::animated::register::<M>,
        text: draw::animated::text::<M>,
        sync: animated_state::sync::<M>,
        count: animated_state::count::<M>,
        draw: draw::animated::draw::<M>,
        report: draw::animated::report::<M>,
        layer: |m, binding, layer| &mut m.pixels[(binding - 2) as usize][layer as usize],
    };
}

macro_rules! attached {
    ($mode:ty; $($generic:tt)*) => {
        impl $($generic)* Attached<$mode> {
            pub(super) fn frame(
                &self,
                at: &FrameAt,
                out: &mut exact_game_render_core::FrameData<'_>,
            ) {
                if let Some(motion) = self.motion.motion() {
                    motion.borrow_mut().frame(at, out);
                }
            }
            pub(super) fn forget(&self, view: ViewId) {
                if let Some(motion) = self.motion.motion() {
                    motion.borrow_mut().forget(view);
                }
            }

            fn seeded(&self, fault: SolidsFault) -> bool {
                cfg!(debug_assertions) && self.faults & 1 << fault as u64 != 0
            }
        }
    };
}
attached!((););
attached!(M; <M: Moving>);

impl Solids {
    pub(crate) fn sockets(&self) -> bool {
        false
    }
}
impl<M: Moving> Solids<M> {
    pub(crate) fn sockets(&self) -> bool {
        self.models
            .as_ref()
            .is_some_and(|(m, _)| m.motion.animation().borrow().sockets())
    }
}
impl<M: Moving> Attached<M> {
    pub(super) fn stand(&self, scope: Option<ViewId>, owner: &Owner, blended: bool) {
        self.motion
            .animation()
            .borrow_mut()
            .stand(scope, owner, blended);
    }

    pub(super) fn until(&self, view: ViewId) -> Option<exact_game_core::Tick> {
        self.motion.animation().borrow().until(view)
    }
    pub(super) fn lamps(
        &self,
        lamps: &mut crate::lamps::Lamps,
        hooks: &crate::lamps::Hooks,
        at: &FrameAt,
        out: &mut exact_game_render_core::FrameData<'_>,
        splits: Option<crate::Shadows>,
    ) {
        self.motion
            .animation()
            .borrow_mut()
            .lamps(lamps, hooks, at, out, splits);
    }
    pub(super) fn light(
        &self,
        scope: Option<ViewId>,
        owner: &Owner,
        time: (exact_game_core::Tick, f32),
    ) -> Option<Option<exact_game_asset::skeleton::Matrix>> {
        self.motion
            .animation()
            .borrow_mut()
            .light(scope, owner, time)
    }
}

macro_rules! models {
    ($mode:ty, $hooks:path; $($generic:tt)*) => {
        impl $($generic)* Solids<$mode> {
            /// Adds models before registration, with storage reserved from the catalogue.
            pub fn models(&mut self, assets: ModelAssets<$mode>) {
                self.unregistered("models", 0);
                assert!(self.models.is_none(), "M-pool: attach one model catalogue");
                self.panes();
                let motion = assets.extension();
                self.models = Some((
                    Attached {
                        motion,
                        assets,
                        pixels: std::array::from_fn(|_| Vec::new()),
                        pipelines: Vec::new(),
                        at: [[0; 3]; 2],
                        placeholder: None,
                        missing: Vec::new(),
                        faults: 0,
                    },
                    &$hooks,
                ));
            }
        }
    };
}
models!((), HOOKS;);
models!(M, Hooks::<M>::VALUE; <M: Moving>);

/// Word 1's bit of a model's first part that says its owner is counted as
/// drawing it mirrored ([`HeldModel::drawn`]).
const TURNED: u32 = 1 << 30;
/// The class bit of a model's parts whose owner's stand-in was written: not
/// drawn until the model has arrived, when the placeholder is not.
const STOOD: u64 = 8;
/// The class bit of a stand-in: a solid's class and shape, then its model's
/// index above the shape's eight bits.
const STAND: u64 = 128;

/// The winding a first part's record is counted in: 0 unmirrored, 1 mirrored.
fn winding(words: [u32; 2]) -> usize {
    usize::from(words[1] & TURNED != 0)
}

impl ModelAssets {
    pub(crate) fn animated<M: Moving>(&self, motion: M) -> ModelAssets<M> {
        let s = self.0.borrow();
        assert!(!s.registered, "M-owner: animate before registration");
        ModelAssets(
            Rc::new(RefCell::new(State {
                shelf: s.shelf.clone(),
                catalogue: s.catalogue.clone(),
                models: s.models.clone(),
                layers: s.layers,
                unwritten_placeholders: s.unwritten_placeholders,
                resident: s.resident,
                work: Default::default(),
                registered: false,
            })),
            motion,
        )
    }
}

impl Solids {
    pub(crate) fn moving_models<M: Moving>(self, assets: ModelAssets<M>) -> Solids<M> {
        let Self {
            lamps,
            glows,
            models,
            shapes,
            materials,
            drawn,
            light,
            sun,
            fill,
            environment,
            shadows,
            panes,
            fits,
            fitted,
            faults,
            visits,
        } = self;
        assert!(models.is_none(), "M-pool: attach one model catalogue");
        let mut solids = Solids::<M> {
            lamps,
            glows,
            models: None,
            shapes,
            materials,
            drawn,
            light,
            sun,
            fill,
            environment,
            shadows: shadows.map(|(s, _)| (s, &Parts::<M>::VALUE)),
            panes: panes.map(|_| &Panes::<M>::VALUE),
            fits,
            fitted,
            faults,
            visits,
        };
        solids.models(assets);
        solids
    }
}

/// The model extension selected when constructing a producer.
#[doc(hidden)]
pub trait Mode: Clone + 'static {
    fn motion(&self) -> Option<&Rc<RefCell<dyn Motion>>>;
}
impl Mode for () {
    fn motion(&self) -> Option<&Rc<RefCell<dyn Motion>>> {
        None
    }
}
/// Animation state owned only by an animated producer and its arrival handle.
#[derive(Clone)]
pub struct Animated(pub(crate) Rc<RefCell<dyn Motion>>);
impl Mode for Animated {
    fn motion(&self) -> Option<&Rc<RefCell<dyn Motion>>> {
        Some(&self.0)
    }
}

fn count(a: &Attached<()>, old: Option<u64>, new: Option<u64>) {
    let mut s = a.assets.0.borrow_mut();
    for (sort, up) in [(old, false), (new, true)].iter().filter(|_| old != new) {
        let Some(sort) = sort else { continue };
        let key = (sort >> 56 & !STAND, (sort >> 32 & 255) as usize);
        let stands = &mut s.models[(sort >> 40 & 0xffff) as usize].stands;
        match (stands.binary_search_by_key(&key, |e| e.0), up) {
            (Ok(i), true) => stands[i].1 += 1,
            (Err(i), true) => stands.insert(i, (key, 1)),
            (Ok(i), false) if stands[i].1 > 1 => stands[i].1 -= 1,
            (at, false) => drop(stands.remove(at.expect("a stand-in counted"))),
        }
    }
}
fn sync(
    a: &Attached<()>,
    changes: &Changes<'_>,
    out: &mut Records<'_>,
    rule: PoseOrder,
    stand: &mut StandIns,
) {
    let mut s = a.assets.0.borrow_mut();
    let stand_part = [STAND_PART, SPOT_PART][usize::from(a.seeded(SolidsFault::StandInOnSpot))];
    let mut visits = 0;
    for (owner, look) in changes.of::<ModelLook>() {
        visits += 1;
        let had = out.record(owner, 1);
        if let Some(h) = had {
            let m = &mut s.models[(h.words[1] & SHAPE) as usize];
            let drawn = &mut m.drawn[usize::from(h.sort >> 56 & STOOD != 0)][winding(h.words)];
            *drawn = drawn.saturating_sub(1);
        }
        let own = had
            .filter(|h| h.words[1] & OWN != 0)
            .and_then(|h| h.payload);
        let next = look.map(|look| {
            let i = s
                .models
                .binary_search_by_key(&look.model.0, |m| m.entry.handle)
                .expect("M-absent: declare the model in assets");
            let Cells::Grid([_, materials]) = s.models[i].entry.cells else {
                unreachable!()
            };
            assert!(
                look.material < materials,
                "M-material: name a material index in the model"
            );
            assert!(
                look.base
                    .into_iter()
                    .flatten()
                    .chain(look.metallic)
                    .chain(look.roughness)
                    .all(|f| (0.0..=1.0).contains(&f))
                    && look
                        .emissive
                        .into_iter()
                        .flatten()
                        .all(|f| f.is_finite() && (0.0..60000.0).contains(&f)),
                "M-factor: give finite base, metallic and roughness in 0..1 and emission in 0..60000"
            );
            i
        });
        let previous = had.map(|h| (h.words[1] & SHAPE) as usize);
        if let Some(i) = previous.filter(|i| Some(*i) != next) {
            for part in 0..s.models[i].payloads.len() {
                out.remove(owner, part as u32 + 1);
            }
        }
        // A stand-in while the model has not arrived; one written before is kept
        // until its owner's look changes, and not drawn once the model is.
        let stands = look
            .zip(next)
            .and_then(|(l, i)| l.stand_in.clone().filter(|_| !s.models[i].ready));
        if stands.is_some() || out.record(owner, stand_part).is_some() {
            let i = next.unwrap_or(0);
            assert!(
                i < 1 << 16 && stands.as_ref().is_none_or(|solid| solid.shape.0 < 256),
                "M-stand: a stand-in names shape {:?} of model {i}: give one of the first 256 shapes, under 65,536 models",
                stands.as_ref().map(|solid| solid.shape.0)
            );
            stand.push((
                owner.clone(),
                stands.clone(),
                STAND << 56 | (i as u64) << 40,
            ));
        }
        let Some((look, i)) = look.zip(next) else {
            if let Some(own) = own {
                out.free_payload(own);
            }
            continue;
        };
        let unready = a.seeded(SolidsFault::StoodWithoutStandIn) && !s.models[i].ready;
        let class = CLASS | (STOOD * u64::from(stands.is_some() || unready));
        let set = [
            look.base.is_some(),
            look.emissive.is_some(),
            look.metallic.is_some(),
            look.roughness.is_some(),
        ];
        let overrides = set.iter().any(|&set| set);
        let payload = overrides.then(|| {
            let mut slots = [0.0; 32];
            slots[..4].copy_from_slice(&look.base.unwrap_or([0.0; 4]));
            slots[4..7].copy_from_slice(&look.emissive.unwrap_or([0.0; 3]));
            slots[7] = look.metallic.unwrap_or(0.0);
            slots[8] = look.roughness.unwrap_or(0.0);
            slots[11] = look.material as f32;
            slots[12] = (0..4).map(|b| u32::from(set[b]) << b).sum::<u32>() as f32;
            let bytes = bytes(&slots);
            match own {
                Some(p) => {
                    out.update_payload(p, &bytes);
                    p
                }
                None => out.payload(&bytes),
            }
        });
        let m = &mut s.models[i];
        let tie = match owner {
            Owner::Entity(e) => e.index,
            Owner::Instance { .. } => u32::MAX,
        };
        let pose = changes.pose(owner);
        let turned = rule(CLASS << 56, &pose) >> 56 & MIRRORED != 0;
        m.drawn[usize::from(class != CLASS)][usize::from(turned)] += 1;
        for (part, &shared) in m.payloads.iter().enumerate() {
            let sort = rule(
                class << 56 | u64::from(m.first + part as u32) << 32 | u64::from(tie),
                &pose,
            );
            let counted = if part == 0 && turned { TURNED } else { 0 };
            let words = [
                shared.index(),
                i as u32 | (overrides as u32 * OWN) | counted,
            ];
            let draw = Draw::new(sort)
                .payload(payload.unwrap_or(shared))
                .words(words)
                .ordered_by_pose(true);
            let old = out.record(owner, part as u32 + 1);
            if old.is_none_or(|old| {
                old.sort != sort
                    || old.payload != Some(payload.unwrap_or(shared))
                    || old.words != words
            }) {
                out.set(owner, part as u32 + 1, draw);
            }
        }
        if let Some(own) = own.filter(|p| Some(*p) != payload) {
            out.free_payload(own);
        }
    }
    // A move that turns an owner's handedness moves it to the other winding's count.
    let moved = changes
        .changed_poses()
        .filter(|_| !a.seeded(SolidsFault::TurnsUncounted));
    for (owner, pose) in moved {
        visits += 1;
        let Some(h) = out
            .record(owner, 1)
            .filter(|h| h.sort >> 56 & !(MIRRORED | STOOD) == CLASS)
        else {
            continue;
        };
        let turned = rule(CLASS << 56, pose) >> 56 & MIRRORED != 0;
        let was = winding(h.words);
        if usize::from(turned) == was {
            continue;
        }
        let stood = usize::from(h.sort >> 56 & STOOD != 0);
        let drawn = &mut s.models[(h.words[1] & SHAPE) as usize].drawn[stood];
        drawn[was] = drawn[was].saturating_sub(1);
        drawn[usize::from(turned)] += 1;
        let sort = rule(h.sort, pose);
        let payload = h.payload.expect("a model's record names its payload");
        let words = [h.words[0], h.words[1] ^ TURNED];
        out.set(
            owner,
            1,
            Draw::new(sort)
                .payload(payload)
                .words(words)
                .ordered_by_pose(true),
        );
    }
    if cfg!(debug_assertions) {
        s.work[1].set(s.work[1].get() + visits);
    }
}
mod animated_state {
    use super::*;
    /// Moves a stand-in's record from the count of its old class and shape to its new.
    pub(super) fn count<M: Moving>(a: &Attached<M>, old: Option<u64>, new: Option<u64>) {
        let mut s = a.assets.0.borrow_mut();
        for (sort, up) in [(old, false), (new, true)].iter().filter(|_| old != new) {
            let Some(sort) = sort else { continue };
            let key = (sort >> 56 & !STAND, (sort >> 32 & 255) as usize);
            let stands = &mut s.models[(sort >> 40 & 0xffff) as usize].stands;
            match (stands.binary_search_by_key(&key, |e| e.0), up) {
                (Ok(i), true) => stands[i].1 += 1,
                (Err(i), true) => stands.insert(i, (key, 1)),
                (Ok(i), false) if stands[i].1 > 1 => stands[i].1 -= 1,
                (at, false) => drop(stands.remove(at.expect("a stand-in counted"))),
            }
        }
    }
    pub(super) fn sync<M: Moving>(
        a: &Attached<M>,
        changes: &Changes<'_>,
        out: &mut Records<'_>,
        rule: PoseOrder,
        stand: &mut StandIns,
    ) {
        let mut s = a.assets.0.borrow_mut();
        let stand_part = [STAND_PART, SPOT_PART][usize::from(a.seeded(SolidsFault::StandInOnSpot))];
        let mut visits = 0;
        for (owner, look) in changes.of::<ModelLook>() {
            visits += 1;
            let had = out.record(owner, 1);
            if let Some(h) = had {
                let m = &mut s.models[(h.words[1] & SHAPE) as usize];
                let drawn = &mut m.drawn[usize::from(h.sort >> 56 & STOOD != 0)][winding(h.words)];
                *drawn = drawn.saturating_sub(1);
            }
            let own = had
                .filter(|h| h.words[1] & OWN != 0)
                .and_then(|h| h.payload);
            let next = look.map(|look| {
            let i = s
                .models
                .binary_search_by_key(&look.model.0, |m| m.entry.handle)
                .expect("M-absent: declare the model in assets");
            let Cells::Grid([_, materials]) = s.models[i].entry.cells else {
                unreachable!()
            };
            assert!(
                look.material < materials,
                "M-material: name a material index in the model"
            );
            assert!(
                look.base
                    .into_iter()
                    .flatten()
                    .chain(look.metallic)
                    .chain(look.roughness)
                    .all(|f| (0.0..=1.0).contains(&f))
                    && look
                        .emissive
                        .into_iter()
                        .flatten()
                        .all(|f| f.is_finite() && (0.0..60000.0).contains(&f)),
                "M-factor: give finite base, metallic and roughness in 0..1 and emission in 0..60000"
            );
            i
        });
            let first_row = a.motion.motion().and_then(|motion| {
                motion
                    .borrow_mut()
                    .row(out.view(), owner, next.map(|i| s.models[i].entry.handle))
            });
            let previous = had.map(|h| (h.words[1] & SHAPE) as usize);
            if let Some(i) = previous.filter(|i| Some(*i) != next) {
                for part in 0..s.models[i].payloads.len() {
                    out.remove(owner, part as u32 + 1);
                }
            }
            // A stand-in while the model has not arrived; one written before is kept
            // until its owner's look changes, and not drawn once the model is.
            let stands = look
                .zip(next)
                .and_then(|(l, i)| l.stand_in.clone().filter(|_| !s.models[i].ready));
            if stands.is_some() || out.record(owner, stand_part).is_some() {
                let i = next.unwrap_or(0);
                assert!(
                i < 1 << 16 && stands.as_ref().is_none_or(|solid| solid.shape.0 < 256),
                "M-stand: a stand-in names shape {:?} of model {i}: give one of the first 256 shapes, under 65,536 models",
                stands.as_ref().map(|solid| solid.shape.0)
            );
                stand.push((
                    owner.clone(),
                    stands.clone(),
                    STAND << 56 | (i as u64) << 40,
                ));
            }
            let Some((look, i)) = look.zip(next) else {
                if let Some(own) = own {
                    out.free_payload(own);
                }
                continue;
            };
            let unready = a.seeded(SolidsFault::StoodWithoutStandIn) && !s.models[i].ready;
            let class = CLASS | (STOOD * u64::from(stands.is_some() || unready));
            let set = [
                look.base.is_some(),
                look.emissive.is_some(),
                look.metallic.is_some(),
                look.roughness.is_some(),
            ];
            let overrides = set.iter().any(|&set| set) || first_row.is_some();
            let payload = overrides.then(|| {
                let mut slots = [0.0; 32];
                slots[..4].copy_from_slice(&look.base.unwrap_or([0.0; 4]));
                slots[4..7].copy_from_slice(&look.emissive.unwrap_or([0.0; 3]));
                slots[7] = look.metallic.unwrap_or(0.0);
                slots[8] = look.roughness.unwrap_or(0.0);
                slots[11] = look.material as f32;
                slots[12] = (0..4).map(|b| u32::from(set[b]) << b).sum::<u32>() as f32;
                slots[16] = first_row.unwrap_or(0) as f32;
                let bytes = bytes(&slots);
                match own {
                    Some(p) => {
                        out.update_payload(p, &bytes);
                        p
                    }
                    None => out.payload(&bytes),
                }
            });
            let m = &mut s.models[i];
            let tie = match owner {
                Owner::Entity(e) => e.index,
                Owner::Instance { .. } => u32::MAX,
            };
            let pose = changes.pose(owner);
            let turned = rule(CLASS << 56, &pose) >> 56 & MIRRORED != 0;
            m.drawn[usize::from(class != CLASS)][usize::from(turned)] += 1;
            for (part, &shared) in m.payloads.iter().enumerate() {
                let sort = rule(
                    class << 56 | u64::from(m.first + part as u32) << 32 | u64::from(tie),
                    &pose,
                );
                let counted = if part == 0 && turned { TURNED } else { 0 };
                let words = [
                    shared.index(),
                    i as u32 | (overrides as u32 * OWN) | counted,
                ];
                let draw = Draw::new(sort)
                    .payload(payload.unwrap_or(shared))
                    .words(words)
                    .ordered_by_pose(true);
                let old = out.record(owner, part as u32 + 1);
                if old.is_none_or(|old| {
                    old.sort != sort
                        || old.payload != Some(payload.unwrap_or(shared))
                        || old.words != words
                }) {
                    out.set(owner, part as u32 + 1, draw);
                }
            }
            if let Some(own) = own.filter(|p| Some(*p) != payload) {
                out.free_payload(own);
            }
        }
        // A move that turns an owner's handedness moves it to the other winding's count.
        let moved = changes
            .changed_poses()
            .filter(|_| !a.seeded(SolidsFault::TurnsUncounted));
        for (owner, pose) in moved {
            visits += 1;
            let Some(h) = out
                .record(owner, 1)
                .filter(|h| h.sort >> 56 & !(MIRRORED | STOOD) == CLASS)
            else {
                continue;
            };
            let turned = rule(CLASS << 56, pose) >> 56 & MIRRORED != 0;
            let was = winding(h.words);
            if usize::from(turned) == was {
                continue;
            }
            let stood = usize::from(h.sort >> 56 & STOOD != 0);
            let drawn = &mut s.models[(h.words[1] & SHAPE) as usize].drawn[stood];
            drawn[was] = drawn[was].saturating_sub(1);
            drawn[usize::from(turned)] += 1;
            let sort = rule(h.sort, pose);
            let payload = h.payload.expect("a model's record names its payload");
            let words = [h.words[0], h.words[1] ^ TURNED];
            out.set(
                owner,
                1,
                Draw::new(sort)
                    .payload(payload)
                    .words(words)
                    .ordered_by_pose(true),
            );
        }
        if cfg!(debug_assertions) {
            s.work[1].set(s.work[1].get() + visits);
        }
        drop(s);
        if let Some(motion) = a.motion.motion() {
            motion.borrow_mut().sync(changes, out);
        }
    }
}

impl ModelAssets {
    pub(crate) fn animation_counts(&self) -> Option<(u32, u32)> {
        let s = self.0.borrow();
        Some((
            u32::try_from(s.models.len()).ok()?,
            s.models
                .iter()
                .try_fold(0u32, |n, m| n.checked_add(m.entry.size[0]))?,
        ))
    }
    pub(crate) fn entries(&self) -> Vec<(u64, u32)> {
        self.0
            .borrow()
            .models
            .iter()
            .map(|m| (m.entry.handle, m.entry.size[0]))
            .collect()
    }
    fn extension(&self) {}
}
impl<M: Moving> ModelAssets<M> {
    fn extension(&self) -> M {
        self.1.clone()
    }
}

/// The extension instantiated only by an animated producer.
#[doc(hidden)]
pub trait Moving: Mode {
    fn animation(&self) -> &Rc<RefCell<dyn Motion>>;
}
impl Moving for Animated {
    fn animation(&self) -> &Rc<RefCell<dyn Motion>> {
        &self.0
    }
}
