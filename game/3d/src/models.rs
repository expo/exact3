//! Rigid model looks, fixed catalogue places and shared material records.

use super::*;
use exact_game_asset::model::{ModelRecord, Node, Part, NONE};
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
/// it allocates one payload shared by all of this instance's parts.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelLook {
    pub model: Model,
    pub material: u32,
    pub base: Option<[f32; 4]>,
    pub emissive: Option<[f32; 3]>,
}

impl ModelLook {
    pub fn of(model: Model) -> Self {
        Self {
            model,
            material: 0,
            base: None,
            emissive: None,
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
}

struct HeldModel {
    entry: Entry,
    first: u32,
    geometry: Option<GeometryId>,
    payloads: Vec<PayloadId>,
    parts: Vec<Part>,
    kinds: Vec<usize>,
    nodes: Vec<Node>,
    ready: bool,
    /// The owners drawing it unmirrored and mirrored: a winding no owner has
    /// is not drawn.
    drawn: [u32; 2],
}
struct State {
    shelf: Shelf,
    catalogue: Vec<u8>,
    models: Vec<HeldModel>,
    layers: [u32; 6],
    registered: bool,
}

/// Checked catalogue places shared by the lit producer and group arrival.
/// Geometry and pictures are shared by every instance, with no registry.
#[derive(Clone)]
pub struct ModelAssets(Rc<RefCell<State>>);

fn pool(e: &Entry) -> usize {
    (e.size[0].trailing_zeros() - 8) as usize + if e.border == 1 { 0 } else { 3 }
}

impl ModelAssets {
    /// Checks catalogue counts before reserving storage. Shares the host's shelf
    /// and arrival's digest checks; refuses malformed catalogue bytes.
    pub fn new(shelf: Shelf, catalogue: &[u8]) -> Result<Self, Refused> {
        let c = Catalogue::read(catalogue)?;
        let mut layers = [0; 6];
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
            }
        }
        let pool_bytes: u64 = layers
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let side = 256u64 << (i % 3);
                (side * side * 4 - 1) / 3 * 4 * u64::from(*n)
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
                drawn: [0; 2],
            });
            first += parts;
        }
        Ok(Self(Rc::new(RefCell::new(State {
            shelf,
            catalogue: catalogue.to_vec(),
            models,
            layers,
            registered: false,
        }))))
    }
    pub fn ready(&self, model: Model) -> bool {
        let s = self.0.borrow();
        s.models
            .binary_search_by_key(&model.0, |m| m.entry.handle)
            .is_ok_and(|i| s.models[i].ready)
    }
    /// Starts any declared group. A step writes at most `bound` device bytes;
    /// it must hold at least one material row and is refused below 256.
    pub fn group(&self, name: &str, bound: u32) -> Result<ModelArrival, Refused> {
        ModelArrival::new(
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

pub(crate) struct Attached {
    assets: ModelAssets,
    pixels: [Vec<Vec<u8>>; 6],
    pipelines: Vec<PipelineId>,
    at: [[usize; 3]; 2],
    placeholder: Option<GeometryId>,
    missing: Vec<PipelineId>,
    /// A seed: a move that turns an owner's handedness is not counted.
    turns_uncounted: bool,
}

type PoseOrder = fn(u64, &Pose) -> u64;

pub(crate) struct Hooks {
    pub register: fn(&mut Attached, &mut Solids, &mut Registrar<'_>),
    pub text: fn(&Attached, &mut String),
    pub sync: fn(&Attached, &Changes<'_>, &mut Records<'_>, PoseOrder),
    pub draw: fn(&Attached, Role, &mut Pass<'_>, usize, usize),
    pub report: fn(&Attached, &Solids, &ViewMath, &mut Reported<'_>),
    pub layer: fn(&mut Attached, u32, u32) -> &mut [u8],
}

static HOOKS: Hooks = Hooks {
    register: draw::register,
    text: draw::text,
    sync,
    draw: draw::draw,
    report: draw::report,
    layer: |m, binding, layer| &mut m.pixels[(binding - 2) as usize][layer as usize],
};

impl Solids {
    /// Adds rigid models before registration. Their pool, geometry and material
    /// rows are reserved from the catalogue; missing groups draw a magenta cube.
    pub fn models(&mut self, assets: ModelAssets) {
        self.unregistered("models", 0);
        assert!(self.models.is_none(), "M-pool: attach one model catalogue");
        self.panes();
        self.models = Some((
            Attached {
                assets,
                pixels: std::array::from_fn(|_| Vec::new()),
                pipelines: Vec::new(),
                at: [[0; 3]; 2],
                placeholder: None,
                missing: Vec::new(),
                turns_uncounted: false,
            },
            &HOOKS,
        ));
    }
}

/// Word 1's bit of a model's first part that says its owner is counted as
/// drawing it mirrored ([`HeldModel::drawn`]).
const TURNED: u32 = 1 << 30;

/// The winding a first part's record is counted in: 0 unmirrored, 1 mirrored.
fn winding(words: [u32; 2]) -> usize {
    usize::from(words[1] & TURNED != 0)
}

fn sync(a: &Attached, changes: &Changes<'_>, out: &mut Records<'_>, rule: fn(u64, &Pose) -> u64) {
    let mut s = a.assets.0.borrow_mut();
    for (owner, look) in changes.of::<ModelLook>() {
        let had = out.record(owner, 1);
        if let Some(h) = had {
            let drawn = &mut s.models[(h.words[1] & SHAPE) as usize].drawn[winding(h.words)];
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
                    .all(|f| (0.0..=1.0).contains(&f))
                    && look
                        .emissive
                        .into_iter()
                        .flatten()
                        .all(|f| f.is_finite() && (0.0..60000.0).contains(&f)),
                "M-factor: give finite base in 0..1 and emission in 0..60000"
            );
            i
        });
        let previous = had.map(|h| (h.words[1] & SHAPE) as usize);
        if let Some(i) = previous.filter(|i| Some(*i) != next) {
            for part in 0..s.models[i].payloads.len() {
                out.remove(owner, part as u32 + 1);
            }
        }
        let Some((look, i)) = look.zip(next) else {
            if let Some(own) = own {
                out.free_payload(own);
            }
            continue;
        };
        let overrides = look.base.is_some() || look.emissive.is_some();
        let payload = overrides.then(|| {
            let mut slots = [0.0; 32];
            slots[..4].copy_from_slice(&look.base.unwrap_or([0.0; 4]));
            slots[4..7].copy_from_slice(&look.emissive.unwrap_or([0.0; 3]));
            slots[11] = look.material as f32;
            slots[12] = (look.base.is_some() as u32 | (look.emissive.is_some() as u32) << 1) as f32;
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
        m.drawn[usize::from(turned)] += 1;
        for (part, &shared) in m.payloads.iter().enumerate() {
            let sort = rule(
                CLASS << 56 | u64::from(m.first + part as u32) << 32 | u64::from(tie),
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
    let moved = changes.changed_poses().filter(|_| !a.turns_uncounted);
    for (owner, pose) in moved {
        let Some(h) = out
            .record(owner, 1)
            .filter(|h| h.sort >> 56 & !MIRRORED == CLASS)
        else {
            continue;
        };
        let turned = rule(CLASS << 56, pose) >> 56 & MIRRORED != 0;
        let was = winding(h.words);
        if usize::from(turned) == was {
            continue;
        }
        let drawn = &mut s.models[(h.words[1] & SHAPE) as usize].drawn;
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
}
