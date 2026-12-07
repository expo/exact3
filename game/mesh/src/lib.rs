//! Unlit meshes of several parts (LLP 1183 D7): a look drawn from a model that a
//! game registers as data.
//!
//! A [`Model`] is vertices, indices and parts; a part is a range of the indices
//! with a pose of its own relative to the model and a tint. A game gives its
//! models to a [`Meshes`] producer, lists [`list`] in its registration and writes
//! [`Mesh`] looks in `present`. Each part of a mesh is one record, drawn at its
//! owner's pose composed with the part's.
//!
//! Every owner of a model shares its geometry, and every record of a part names
//! one payload: the part's pose and tint. A [`PartTint`] look changes a part's
//! tint for all of them with one payload write.
#![forbid(unsafe_code)]

mod refusal;

use exact_game_core::data::OrderedMap;
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::{components, Owner, ViewId};
use exact_game_render_core::{
    Batch, Changes, Draw, GeometryId, Pass, PayloadId, Pipeline, PipelineId, Placed, Producer,
    Records, Registrar, Reported, Role, VertexFormat, ViewMath,
};
use std::ops::Range;

/// A model a [`Meshes`] producer was given: its place among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelId(pub u32);

/// One vertex of a model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    /// Where it is, in the space of the part that draws it.
    pub position: Vec3,
    pub colour: [u8; 4],
}

/// One part of a model.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// The model's indices it draws, as triangles.
    pub indices: Range<u32>,
    /// Where the part is in the model.
    pub pose: Pose,
    /// Its material: multiplies each vertex's colour, channel by channel.
    pub tint: [u8; 4],
}

/// A mesh as data: vertices, the indices that draw them, and its parts.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub parts: Vec<Part>,
}

/// A model drawn at its owner's pose: on an entity, at the entity's world pose; on
/// a look instance, at the instance's `Place`.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    pub model: ModelId,
    /// Multiplies every part's colour for this owner alone.
    pub tint: [u8; 4],
}

/// A tint for one part of a model, in place of the one the model gives it, for
/// every owner of the model in every view. The part has its own tint again when
/// the look is gone. One look tints a part; a second for the same part is refused.
#[derive(Clone, Debug, PartialEq)]
pub struct PartTint {
    pub model: ModelId,
    pub part: u32,
    pub tint: [u8; 4],
}

components! {
    looks: [Mesh, PartTint],
}

/// A behaviour broken on purpose, for a check to refuse.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshFault {
    /// Every record is drawn with every part's range.
    EveryPart,
    /// Each record has a material of its own.
    MaterialEach,
    /// The last part's upper key overlaps the model bits.
    LastPartWrap,
    /// A transfer claims its destination before changed owners release theirs.
    TintBeforeRelease,
    /// A model is admitted after its record's model bits are full.
    ModelLimitIgnored,
    /// Tint targets are checked only after previous claims have been released.
    TintWithoutPreflight,
}

/// The bytes of a vertex: three floats and four bytes of colour.
const VERTEX: [VertexFormat; 2] = [VertexFormat::Float32x3, VertexFormat::Unorm8x4];
/// The bytes of a material: a part's pose and its tint, laid out as the shader's
/// `MeshMaterial`.
const MATERIAL: usize = 48;

#[cfg(not(exact_baked_shaders))]
const WGSL: &str = r#"struct MeshMaterial {
    translation: vec3f,
    tint: u32,
    rotation: vec4f,
    scale: vec3f,
    unused: u32,
}
@group(1) @binding(0) var<storage, read> mesh_materials: array<MeshMaterial>;

struct MeshOut {
    @builtin(position) position: vec4f,
    @location(0) colour: vec4f,
}

@vertex
fn mesh_vertex(@location(0) at: vec3f, @location(1) colour: vec4f,
    @builtin(instance_index) instance: u32) -> MeshOut {
    let record = exact_record(instance);
    let material = mesh_materials[record.payload];
    var part: ExactPose;
    part.translation = material.translation;
    part.rotation = material.rotation;
    part.scale = material.scale;
    var out: MeshOut;
    out.position = exact_clip(exact_world(exact_pose(record.pose), exact_world(part, at)));
    out.colour = colour * unpack4x8unorm(material.tint) * unpack4x8unorm(record.word0);
    return out;
}

@fragment
fn mesh_fragment(in: MeshOut) -> @location(0) vec4f {
    return in.colour;
}
"#;

/// A model as it is drawn: where its vertices and indices start among every
/// model's, and what each part covers.
struct Held {
    model: Model,
    first_index: u32,
    base_vertex: i32,
    /// Each part's box in its own space: its lowest and highest corners.
    boxes: Vec<(Vec3, Vec3)>,
    /// Each part's tint now, and its payload once a record names it.
    materials: Vec<([u8; 4], Option<PayloadId>)>,
}

/// The producer that draws [`Mesh`] looks.
#[derive(Default)]
pub struct Meshes {
    linear: bool,
    models: Vec<Held>,
    /// What it registered: the colour pipeline, the depth-only one, and every
    /// model's geometry.
    drawn: Option<([PipelineId; 2], GeometryId)>,
    /// Each part tinted by a look, and the look's scope and owner.
    tinted: OrderedMap<(u32, u32), (Option<ViewId>, Owner)>,
    faults: [bool; 6],
}

/// The sort key of the first record of a part of a model: a part's records are
/// together in the draw order, in the order of their owners.
fn key(model: u32, part: u32) -> u64 {
    (model as u64) << 40 | (part as u64) << 32
}

fn material(pose: &Pose, tint: [u8; 4]) -> [u8; MATERIAL] {
    let (t, r, s) = (pose.translation, pose.rotation, pose.scale);
    let mut out = [0; MATERIAL];
    let floats = [
        (0, [t.x, t.y, t.z, 0.0]),
        (16, [r.x, r.y, r.z, r.w]),
        (32, [s.x, s.y, s.z, 0.0]),
    ];
    for (at, four) in floats {
        for (i, float) in four.iter().enumerate() {
            out[at + i * 4..at + i * 4 + 4].copy_from_slice(&float.to_le_bytes());
        }
    }
    out[12..16].copy_from_slice(&tint);
    out
}

impl Meshes {
    /// A producer with no model.
    pub fn new() -> Meshes {
        Meshes::default()
    }

    /// Interprets mesh colours as linear light and draws into float scene targets.
    pub fn linear(mut self) -> Self {
        self.linear = true;
        self
    }

    /// Gives the producer a model, before it is added to a renderer. Models are
    /// numbered from zero in the order given.
    ///
    /// # Panics
    /// When the model has no part, more than 256, an index past its vertices, or
    /// a part that is empty, not whole triangles or past its indices.
    /// Raises E1200 when 65,536 models are held: share a model across instances
    /// or use a second producer.
    pub fn model(&mut self, model: Model) -> ModelId {
        let limited = self.models.len() >= 65_536;
        #[cfg(debug_assertions)]
        let limited = limited && !self.faults[MeshFault::ModelLimitIgnored as usize];
        if limited {
            refusal::model_limit(self.models.len(), 65_536);
        }
        let id = self.models.len() as u32;
        assert!(
            self.drawn.is_none(),
            "model {id} is given to a producer a renderer has: give every model first"
        );
        let vertices = model.vertices.len() as u32;
        assert!(
            model.indices.iter().all(|index| *index < vertices),
            "model {id} has an index past its {vertices} vertices: index the vertices given"
        );
        assert!(
            (1..=256).contains(&model.parts.len()),
            "model {id} has {} parts: a model has from 1 to 256",
            model.parts.len()
        );
        let mut boxes = Vec::new();
        for (n, part) in model.parts.iter().enumerate() {
            let Range { start, end } = part.indices;
            assert!(
                start < end && end as usize <= model.indices.len() && (end - start) % 3 == 0,
                "part {n} of model {id} draws indices {start}..{end} of {}: a part is whole \
                 triangles of the model's indices",
                model.indices.len()
            );
            let drawn = model.indices[start as usize..end as usize].iter();
            let at = drawn.map(|index| model.vertices[*index as usize].position);
            let each = |pick: fn(f32, f32) -> f32, from: f32| {
                at.clone().fold(Vec3::splat(from), |a, b| {
                    Vec3::new(pick(a.x, b.x), pick(a.y, b.y), pick(a.z, b.z))
                })
            };
            boxes.push((each(f32::min, f32::MAX), each(f32::max, f32::MIN)));
        }
        let before = self.models.iter();
        let (indices, vertices) = before.fold((0, 0), |(indices, vertices), held| {
            let model = &held.model;
            (
                indices + model.indices.len(),
                vertices + model.vertices.len(),
            )
        });
        self.models.push(Held {
            materials: model.parts.iter().map(|part| (part.tint, None)).collect(),
            model,
            first_index: indices as u32,
            base_vertex: vertices as i32,
            boxes,
        });
        ModelId(id)
    }

    /// Breaks a behaviour on purpose, for a check to refuse.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject(&mut self, fault: MeshFault) {
        self.faults[fault as usize] = true;
    }

    /// The model a look names.
    fn held(&self, model: ModelId, parts: Range<u32>) -> &Held {
        let held = self.models.get(model.0 as usize);
        let fits = |held: &&Held| parts.end as usize <= held.model.parts.len();
        held.filter(fits).unwrap_or_else(|| {
            panic!(
                "a look names part {} of model {}, and the producer was given {} models: \
                 name a part of a model given to `Meshes::model`",
                parts.start,
                model.0,
                self.models.len()
            )
        })
    }

    /// Makes a part's tint `tint`, or its model's when `tint` is `None`.
    fn tint(&mut self, out: &mut Records<'_>, (model, part): (u32, u32), tint: Option<[u8; 4]>) {
        let held = &mut self.models[model as usize];
        let of = &held.model.parts[part as usize];
        let tint = tint.unwrap_or(of.tint);
        let (now, payload) = &mut held.materials[part as usize];
        if *now != tint {
            *now = tint;
            if let Some(payload) = payload {
                out.update_payload(*payload, &material(&of.pose, tint));
            }
        }
    }
}

impl Producer for Meshes {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("meshes");
        r.look::<Mesh>();
        r.look::<PartTint>();
        #[cfg(not(exact_baked_shaders))]
        r.shader(WGSL);
        #[cfg(exact_baked_shaders)]
        r.shader("");
        r.shader_part(1, &[]);
        r.payload(MATERIAL);
        // Every model's vertices and indices are one geometry: a batch draws a
        // part's indices from its model's base vertex.
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for held in &self.models {
            for vertex in &held.model.vertices {
                let at = vertex.position;
                vertices.extend([at.x, at.y, at.z].iter().flat_map(|f| f.to_le_bytes()));
                vertices.extend(vertex.colour);
            }
            indices.extend(&held.model.indices);
        }
        assert!(
            !indices.is_empty(),
            "a `Meshes` producer has no model: give it one (`Meshes::model`) before it is \
             added"
        );
        let geometry = r.geometry(&VERTEX, vertices, Some(indices));
        let colour = Pipeline::new(Role::Color, "mesh_vertex", &VERTEX).fragment("mesh_fragment");
        let colour = if self.linear {
            r.scene_pipeline(colour)
        } else {
            r.pipeline(colour)
        };
        let depth = Pipeline::new(Role::DepthOnly, "mesh_vertex", &VERTEX);
        self.drawn = Some(([colour, r.pipeline(depth)], geometry));
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let scope = out.view();
        let meshes: Vec<_> = changes.of::<Mesh>().collect();
        let tints: Vec<_> = changes.of::<PartTint>().collect();
        #[cfg(not(debug_assertions))]
        let preflight = true;
        #[cfg(debug_assertions)]
        let preflight = !self.faults[MeshFault::TintWithoutPreflight as usize];
        if preflight {
            for &(_, mesh) in &meshes {
                if let Some(mesh) = mesh {
                    self.held(mesh.model, 0..0);
                }
            }
            let mut owners = OrderedMap::new();
            let mut targets = OrderedMap::new();
            for &(owner, tint) in &tints {
                owners.insert(owner, tint);
            }
            for (&owner, &tint) in owners.iter() {
                let Some(tint) = tint else { continue };
                self.held(tint.model, tint.part..tint.part + 1);
                let target = (tint.model.0, tint.part);
                let changed = self.tinted.get(&target).is_none_or(|(by_scope, by)| {
                    *by_scope == scope
                        && (by == owner
                            || owners.get(&by).is_some_and(|next| {
                                next.is_none_or(|next| (next.model.0, next.part) != target)
                            }))
                });
                let unique = targets.insert(target, owner).is_none();
                assert!(
                    changed && unique,
                    "two `PartTint` looks tint part {} of model {}: declare one a part",
                    tint.part,
                    tint.model.0
                );
            }
        }
        if !self.faults[MeshFault::TintBeforeRelease as usize] {
            for &(owner, tint) in &tints {
                let was = self
                    .tinted
                    .iter()
                    .find(|(_, (by_scope, by))| *by_scope == scope && by == owner);
                let was = was.map(|(part, _)| *part);
                let now = tint.map(|tint| (tint.model.0, tint.part));
                if let Some(part) = was.filter(|was| now != Some(*was)) {
                    self.tinted.remove(&part);
                    self.tint(out, part, None);
                }
            }
        }
        for (owner, tint) in tints {
            let now = tint.map(|tint| (tint.model.0, tint.part));
            if let Some((model, part)) = now {
                self.held(ModelId(model), part..part + 1);
            }
            #[cfg(debug_assertions)]
            if self.faults[MeshFault::TintBeforeRelease as usize] {
                let was = self
                    .tinted
                    .iter()
                    .find(|(_, (by_scope, by))| *by_scope == scope && by == owner)
                    .map(|(part, _)| *part);
                if let Some(part) = was.filter(|was| now != Some(*was)) {
                    self.tinted.remove(&part);
                    self.tint(out, part, None);
                }
            }
            if let (Some(part), Some(tint)) = (now, tint) {
                if self.tinted.get(&part).is_none() {
                    self.tinted.insert(part, (scope, owner.clone()));
                }
                let by = self.tinted.get(&part).expect("the part tint just inserted");
                assert!(
                    by.0 == scope && by.1 == *owner,
                    "two `PartTint` looks tint part {} of model {}: declare one a part",
                    part.1,
                    part.0
                );
                self.tint(out, part, Some(tint.tint));
            }
        }
        for (owner, mesh) in meshes {
            // The second word of a record is its model and its part.
            let had = out.record(owner, 0).map(|record| record.words[1] >> 16);
            let keeps = mesh.map_or(0, |mesh| self.held(mesh.model, 0..0).model.parts.len());
            // An owner that shows another model, or none, loses the parts of the
            // one it showed.
            if let Some(had) = had.filter(|had| mesh.is_none_or(|mesh| mesh.model.0 != *had)) {
                for part in 0..self.models[had as usize].model.parts.len() as u32 {
                    out.remove(owner, part);
                }
            }
            let Some(mesh) = mesh else {
                continue;
            };
            let index = match owner {
                Owner::Entity(entity) => entity.index,
                Owner::Instance { .. } => u32::MAX,
            };
            let model = mesh.model.0;
            for part in 0..keeps as u32 {
                let held = &mut self.models[model as usize];
                let (tint, payload) = &mut held.materials[part as usize];
                let bytes = material(&held.model.parts[part as usize].pose, *tint);
                let payload = match self.faults[MeshFault::MaterialEach as usize] {
                    true => out.payload(&bytes),
                    false => *payload.get_or_insert_with(|| out.payload(&bytes)),
                };
                let words = [u32::from_le_bytes(mesh.tint), model << 16 | part];
                let draw = Draw::new(key(model, part) | index as u64);
                out.set(owner, part, draw.payload(payload).words(words));
            }
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        let ([colour, depth], geometry) = self.drawn.expect("a registered producer");
        let pipeline = match role {
            Role::DepthOnly => depth,
            _ => colour,
        };
        for (model, held) in self.models.iter().enumerate() {
            for (part, of) in held.model.parts.iter().enumerate() {
                let (model, part) = (model as u32, part as u32);
                let keys = match self.faults[MeshFault::EveryPart as usize] {
                    true => key(model, 0)..key(model + 1, 0),
                    false => {
                        key(model, part)..if self.faults[MeshFault::LastPartWrap as usize] {
                            key(model, part + 1)
                        } else {
                            key(model, part) + (1u64 << 32)
                        }
                    }
                };
                let first = held.first_index + of.indices.start;
                let batch = Batch::new(pipeline, geometry)
                    .range(first, of.indices.end - of.indices.start)
                    .base_vertex(held.base_vertex);
                pass.draw(batch.keys(keys));
            }
        }
    }

    /// The rectangle around a part's box, where its owner's pose and its own put
    /// it, and the colour its first vertex has.
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        out.each(|posed| {
            let (model, part) = (posed.record.words[1] >> 16, posed.record.words[1] & 0xffff);
            let held = &self.models[model as usize];
            // The part's pose and tint, from the payload the shader reads.
            let p = posed.payload;
            let float = |at: usize| f32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]]);
            let vec = |at: usize| Vec3::new(float(at), float(at + 4), float(at + 8));
            let rotation = Quat {
                x: float(16),
                y: float(20),
                z: float(24),
                w: float(28),
            };
            let pose = Pose {
                translation: vec(0),
                rotation,
                scale: vec(32),
            };
            let (low, high) = held.boxes[part as usize];
            let place = |at: Vec3| view.project(posed.pose.transform(pose.transform(at)));
            let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for corner in 0..8 {
                let pick = |bit: u32, low: f32, high: f32| match corner >> bit & 1 {
                    0 => low,
                    _ => high,
                };
                let at = Vec3::new(
                    pick(0, low.x, high.x),
                    pick(1, low.y, high.y),
                    pick(2, low.z, high.z),
                );
                let [x, y, _] = place(at)?;
                rect = [
                    rect[0].min(x),
                    rect[1].min(y),
                    rect[2].max(x),
                    rect[3].max(y),
                ];
            }
            let depth = place((low + high) * 0.5)?[2];
            let first = held.model.parts[part as usize].indices.start as usize;
            let vertex = held.model.vertices[held.model.indices[first] as usize].colour;
            let look = posed.record.words[0].to_le_bytes();
            // The colour the target holds: the three multiplied, and rounded.
            let tint = [0, 1, 2, 3].map(|c| {
                let product = vertex[c] as u32 * p[12 + c] as u32 * look[c] as u32;
                ((product * 2 + 255 * 255) / (2 * 255 * 255)) as u8
            });
            Some(Placed::new(rect, depth).tint(tint))
        });
    }
}
