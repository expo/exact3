//! What each thing in the garden is drawn as: the one place a crop, its stage and
//! its fruit, the gardener, the keeper and the scenery become models (`art`),
//! posed in their owner's frame, and where no model exists, lit primitives.

use crate::art;
use crate::balance::{crop, CHILLED, FROZEN, GOLD, KINDS, RAINBOW, SHOCKED, WET};
use exact_game_3d::{Material, MaterialId, ModelLook, Shape, ShapeId, Solid, Solids};
use exact_game_asset::Model;
use exact_game_core::math::{sin_cos, Pose, Quat, Vec3};

/// The shapes a picture is drawn with, in the order [`solids`] registers them.
pub const CUBE: ShapeId = ShapeId(0);
pub const BALL: ShapeId = ShapeId(1);

/// The material, as [`solids`] registers it; a part's colour is its own.
pub const MATTE: MaterialId = MaterialId(0);

/// One primitive of something drawn: its shape and material, its pose in its
/// owner's frame (a unit shape scaled to its size), and its colour, linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub shape: ShapeId,
    pub material: MaterialId,
    pub pose: Pose,
    pub colour: [f32; 3],
    pub glow: f32,
}

impl Part {
    /// A matte part of scenery of a colour.
    pub fn scenery(shape: ShapeId, colour: [f32; 3]) -> Part {
        Part {
            shape,
            material: MATTE,
            pose: Pose::IDENTITY,
            colour,
            glow: 0.0,
        }
    }

    /// Sized `size` and centred at `at`, in its owner's frame.
    pub fn at(mut self, at: Vec3, size: Vec3) -> Part {
        self.pose.translation = at;
        self.pose.scale = size;
        self
    }

    /// The solid it draws.
    pub fn solid(&self) -> Solid {
        let [r, g, b] = self.colour;
        let mut solid = Solid::new(self.shape, self.material).base([r, g, b, 1.0]);
        if self.glow > 0.0 {
            solid.over.emissive = Some([r * self.glow, g * self.glow, b * self.glow]);
        }
        solid
    }
}

/// One thing drawn in its owner's frame: a model, or a primitive where the art
/// has none.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Model(Pose, ModelLook),
    Part(Part),
}

impl Piece {
    /// A model at `at`, turned `yaw` radians about the vertical and scaled.
    pub fn model(model: Model, at: Vec3, yaw: f32, scale: Vec3) -> Piece {
        let rotation = Quat::from_axis_angle(Vec3::Y, yaw);
        let pose = Pose {
            translation: at,
            rotation,
            scale,
        };
        Piece::Model(pose, ModelLook::of(model))
    }

    /// Its pose in its owner's frame.
    pub fn pose(&self) -> Pose {
        match self {
            Piece::Model(pose, _) => *pose,
            Piece::Part(part) => part.pose,
        }
    }
}

/// An sRGB colour as the linear one the shading reads (a square stands in for
/// the transfer curve: this is a palette, not a measurement).
pub const fn rgb(r: u8, g: u8, b: u8) -> [f32; 3] {
    [linear(r), linear(g), linear(b)]
}

const fn linear(c: u8) -> f32 {
    (c as f32 / 255.0) * (c as f32 / 255.0)
}

/// A point or a size in an owner's frame.
pub const fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// The producer of the garden's solids, given its shapes and material: what
/// the art has no model for.
pub fn solids() -> Solids {
    let mut solids = Solids::new();
    solids.shape(Shape::cuboid(Vec3::splat(0.5)));
    solids.shape(Shape::sphere(0.5, 14));
    solids.material(Material::new([1.0; 3]).roughness(0.9));
    solids
}

/// Each crop's fruit as the art paints it, its colour authored by eye (squared
/// for light) and its radius in metres at its base weight: the rows of
/// `art/crops.json` that the game reads.
pub const FRUIT_ART: [([f32; 3], f32); KINDS] = [
    ([0.95, 0.5, 0.1], 0.22),
    ([0.9, 0.12, 0.15], 0.14),
    ([0.25, 0.3, 0.85], 0.12),
    ([0.85, 0.15, 0.1], 0.2),
    ([0.95, 0.85, 0.25], 0.18),
    ([0.2, 0.6, 0.25], 0.55),
    ([0.95, 0.55, 0.1], 0.5),
    ([0.8, 0.1, 0.12], 0.2),
    ([0.5, 0.8, 0.35], 0.25),
    ([0.45, 0.3, 0.15], 0.28),
    ([0.9, 0.4, 0.6], 0.2),
    ([0.95, 0.2, 0.55], 0.24),
    ([1.0, 0.65, 0.15], 0.24),
    ([0.45, 0.15, 0.55], 0.16),
];

/// A plant's turn about the vertical, by its tile, so a row of one crop is not
/// a row of copies.
fn yaw(tile: [u16; 2]) -> f32 {
    let h = u32::from(tile[0])
        .wrapping_mul(73_856_093)
        .wrapping_add(u32::from(tile[1]).wrapping_mul(19_349_663));
    ((h >> 8) % 360) as f32 * core::f32::consts::PI / 180.0
}

/// The plant's frame on its anchor: turned by its tile.
pub fn plant_frame(anchor: Vec3, tile: [u16; 2]) -> Pose {
    Pose {
        translation: anchor,
        rotation: Quat::from_axis_angle(Vec3::Y, yaw(tile)),
        ..Pose::IDENTITY
    }
}

/// A stage's height as the art draws it, a fraction of the mature plant's.
fn height(grown: f32) -> f32 {
    0.3 + 0.7 * grown.clamp(0.0, 1.0)
}

/// How much larger than its stage's model a plant `within` of the way
/// through its stage (0 to 1) is drawn: from its stage's own size to the next
/// stage's, which it reaches as the stage ends. A mature plant is its model's
/// size.
pub fn stage_scale(stage: u8, within: f32) -> f32 {
    if stage >= 4 {
        return 1.0;
    }
    let drawn = f32::from(stage) / 4.0;
    height(drawn + 0.25 * within.clamp(0.0, 1.0)) / height(drawn)
}

/// The top of a plant's soil mound, where its model's origin stands.
pub const MOUND_TOP: f32 = 0.08;

/// The soil mound a crop's plant stands on: a tree's and a palm's is wider.
pub fn mound(kind: u8) -> Model {
    match art::IDS[kind as usize] {
        "apple" | "mango" | "coconut" => art::MOUND_TREE,
        _ => art::MOUND,
    }
}

/// A plant in its frame (its anchor, turned by its tile): its soil mound, its
/// soil (material 0) darker while watered, and on it its crop's model at its
/// stage, grown `within` of the way through that stage ([`stage_scale`]).
/// The mound is its own size at every stage.
pub fn plant(kind: u8, stage: u8, within: f32, watered: bool) -> [Piece; 2] {
    let stage = stage.min(4);
    let scale = stage_scale(stage, within);
    let model = art::PLANTS[kind as usize][stage as usize];
    let mut soil = Piece::model(mound(kind), Vec3::ZERO, 0.0, Vec3::ONE);
    if let (true, Piece::Model(_, look)) = (watered, &mut soil) {
        *look = look.clone().material(0).base([0.55, 0.55, 0.55, 1.0]);
    }
    let top = v(0.0, MOUND_TOP, 0.0);
    [soil, Piece::model(model, top, 0.0, Vec3::splat(scale))]
}

/// Where a slot's fruit hangs in its plant's frame: on the shapes the art
/// draws (its soil mound's top, a tree's canopy, a palm's crown).
pub fn fruit_offset(kind: u8, slot: u8) -> Vec3 {
    const Y0: f32 = MOUND_TOP;
    let c = crop(kind);
    let (h, n, size) = (c.height, f32::from(c.slots), FRUIT_ART[kind as usize].1);
    let a = f32::from(slot) / n * core::f32::consts::TAU + 0.4;
    let k = f32::from(slot % 3) / 2.0;
    let (sin, cos) = sin_cos(a);
    let ring = |r: f32, y: f32| v(cos * r, y, sin * r);
    let canopy = |y: f32, r: f32| {
        let (se, ce) = sin_cos([-0.35f32, 0.05, 0.4][usize::from(slot % 3)]);
        v(0.0, y, 0.0) + ring(r * ce * 0.98, 0.0) + Vec3::Y * (r * 0.9 * se)
    };
    match art::IDS[kind as usize] {
        "carrot" => v(0.0, 0.04, 0.0),
        "watermelon" => v(0.0, size * 0.78 + 0.03, 0.0),
        "pumpkin" => v(0.0, size * 0.7 + 0.03, 0.0),
        "bamboo" => v(0.3, 0.06, 0.18),
        "strawberry" => ring(0.36, 0.13 + 0.12 * k),
        "blueberry" => ring(0.33, 0.2 + 0.22 * k),
        "tomato" => ring(0.27, 0.3 + h * 0.48 * k),
        "corn" => {
            let s = f32::from(slot);
            let z = f32::from(slot % 2) * 0.1 - 0.05 + 0.07;
            v((s - 1.5) * 0.14 + 0.05, Y0 + h * (0.4 + 0.12 * s), z)
        }
        "apple" => canopy(1.78, 0.8),
        "mango" => canopy(1.95, 0.85),
        "coconut" => {
            let (lean, trunk) = (0.12f32, 2.88f32);
            let (sl, cl) = sin_cos(lean);
            v(-sl * trunk, Y0 + cl * trunk - 0.2, 0.0) + ring(0.2, 0.0)
        }
        "grape" => v((f32::from(slot) / (n - 1.0) - 0.5) * 0.8, h * 0.88, -0.24),
        "cactus" => ring(0.21, Y0 + h * (0.5 + 0.3 * k)),
        "dragon" => ring(0.17, Y0 + h * (0.5 + 0.35 * k)),
        _ => ring(0.3, h * 0.5),
    }
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)].map(|c| c * c)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// A ripe fruit's skin (material 0) under its strongest mutation: its colour
/// and its light, or none for a plain fruit.
fn mutation(kind: u8, muts: u8) -> Option<([f32; 3], [f32; 3])> {
    let base = FRUIT_ART[kind as usize].0.map(|c| c * c);
    if muts & RAINBOW != 0 {
        let c = hsv(f32::from(kind) / KINDS as f32, 0.7, 1.0);
        Some((c, c.map(|v| v * 0.7)))
    } else if muts & GOLD != 0 {
        Some(([1.0, 0.7, 0.16], [0.14, 0.09, 0.012].map(|v| v * 0.55)))
    } else if muts & SHOCKED != 0 {
        Some(([1.0, 0.95, 0.55], [2.4, 2.1, 0.5]))
    } else if muts & FROZEN != 0 {
        Some(([0.62, 0.86, 1.0], [0.08, 0.22, 0.42]))
    } else if muts & WET != 0 {
        Some((base.map(|c| c * 0.6 + 0.015), [0.0; 3]))
    } else if muts & CHILLED != 0 {
        Some((mix(base, [0.7, 0.86, 1.0], 0.45), [0.0; 3]))
    } else {
        None
    }
}

/// An unripe fruit's skin: its crop's colour mostly turned to a leaf's green.
fn unripe(kind: u8) -> [f32; 3] {
    let base = FRUIT_ART[kind as usize].0.map(|c| c * c);
    mix(base, [0.55f32, 0.78, 0.3].map(|c| c * c), 0.72)
}

/// A fruit in its own frame, at its size (√ of its weight's ratio) and ripened
/// `ripened` of the way from set (0) to ripe (1): the crop's fruit, its skin
/// (material 0) green while unripe, gold-skinned when gold, and recoloured by
/// its mutation once ripe.
pub fn fruit(kind: u8, ripe: bool, muts: u8, size: f32, ripened: f32) -> Piece {
    let grown = if ripe {
        1.0
    } else {
        0.35 + 0.55 * ripened.clamp(0.0, 1.0)
    };
    let gold = ripe && muts & (GOLD | RAINBOW) == GOLD;
    let model = art::FRUIT[kind as usize][usize::from(gold)];
    let mut piece = Piece::model(model, Vec3::ZERO, 0.0, Vec3::splat(size * grown));
    let skin = match ripe {
        true => mutation(kind, muts),
        false => Some((unripe(kind), [0.0; 3])),
    };
    if let (Some((colour, light)), Piece::Model(_, look)) = (skin, &mut piece) {
        let [r, g, b] = colour;
        let skinned = look.clone().material(0).base([r, g, b, 1.0]);
        *look = if ripe {
            skinned.emissive(light)
        } else {
            skinned
        };
    }
    piece
}

/// The gardener's hands' tool for a gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Nothing,
    Can,
    Pouch,
    Seed,
}

/// A body, its arms and legs on one rig, in its frame (feet at the origin,
/// facing +z): the body hangs from its centre 0.9 m up, the arms pivot at the
/// shoulders and the legs at the hips, each turned about x by its angle.
fn rigged(parts: [Model; 3], arms: [f32; 2], legs: [f32; 2]) -> Vec<Piece> {
    let [body, arm, leg] = parts;
    let turned = |model, at: Vec3, angle| {
        let rotation = Quat::from_axis_angle(Vec3::X, angle);
        let pose = Pose {
            translation: at,
            rotation,
            ..Pose::IDENTITY
        };
        Piece::Model(pose, ModelLook::of(model))
    };
    let mut pieces = vec![Piece::model(body, v(0.0, 0.9, 0.0), 0.0, Vec3::ONE)];
    for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        pieces.push(turned(leg, v(0.18 * side, 0.62, 0.0), legs[i]));
        pieces.push(turned(arm, v(0.38 * side, 1.08, 0.0), arms[i]));
    }
    pieces
}

/// The gardener in their frame: legs that swing with the stride's phase as
/// fast as they walk, arms that swing against them or reach while a gesture
/// lasts (`reach` from 0 to 1 and back), and the tool the gesture holds.
pub fn gardener(stride: f32, pace: f32, reach: f32, held: Held) -> Vec<Piece> {
    let (swing, _) = sin_cos(stride);
    let swing = swing * 0.6 * pace;
    let arms = [1.0f32, -1.0].map(|side| swing * side - 1.4 * reach);
    let parts = [art::FARMER_BODY, art::FARMER_ARM, art::FARMER_LEG];
    let mut pieces = rigged(parts, arms, [-swing, swing]);
    let (sin, cos) = sin_cos(arms[1]);
    let hand = v(0.38, 1.08 - 0.5 * cos, -0.5 * sin);
    let part = |shape, colour, size| Piece::Part(Part::scenery(shape, colour).at(hand, size));
    pieces.extend(match held {
        Held::Nothing => None,
        Held::Can => Some(Piece::model(art::CAN, hand, 0.0, Vec3::ONE)),
        Held::Pouch => Some(part(CUBE, rgb(150, 100, 160), Vec3::splat(0.14))),
        Held::Seed => Some(part(BALL, rgb(200, 170, 100), Vec3::splat(0.07))),
    });
    pieces
}

/// The stall's keeper in their frame, standing.
pub fn keeper() -> Vec<Piece> {
    let parts = [art::KEEPER_BODY, art::KEEPER_ARM, art::KEEPER_LEG];
    rigged(parts, [0.0; 2], [0.0; 2])
}
