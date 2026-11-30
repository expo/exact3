//! Parents, a hierarchy kept live, and poses that are continuous or a break
//! (LLP 1183 D4 and D5; LLP 1183.000 F4). Each check is a function; each
//! `seeded_` test is a failure it must refuse.

macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        let held: bool = $cond;
        if !held {
            return Err(format!($($why)+));
        }
    };
}

mod breaks;
mod compose;
mod copy;
mod follow;
mod history;
mod lists;
mod reads;
mod refusals;
mod subtrees;
mod work;

use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use std::collections::BTreeMap;

type Check = Result<(), String>;

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

#[track_caller]
fn refused(check: Check, why: &str) {
    let found = check.expect_err("the check passed a seeded failure");
    assert!(
        found.contains(why),
        "refused, but not because {why:?}: {found}"
    );
}

/// Breaks the engine on purpose, in a development build; a release injects none.
#[derive(Clone, Copy)]
#[cfg_attr(not(debug_assertions), allow(dead_code))]
enum Seed {
    Store(Fault),
    Hier(HierFault),
}

fn inject(_sim: &Sim, _seed: Option<Seed>) {
    #[cfg(debug_assertions)]
    match _seed {
        Some(Seed::Store(fault)) => _sim.inject(fault),
        Some(Seed::Hier(fault)) => _sim.inject_hier(fault),
        None => {}
    }
}

/// A saved marker every entity of these games has, so a query finds them all.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Node(pub u32);

/// What the next tick writes: up to four transforms, each moved, or each written
/// to the value it has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Plan {
    pub movers: [Option<Entity>; 4],
    pub same: bool,
}

/// A digest of what a tick read of an entity, saved on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Seen(pub u64);

/// A digest of what a tick read of the world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct SeenWorld(pub u64);

components! {
    saved: [Node, Seen],
    resources: [Plan, SeenWorld],
}

fn turn(axis: Vec3, degrees: f32) -> Quat {
    Quat::from_axis_angle(axis, degrees.to_radians())
}

fn pose(t: [f32; 3], rotation: Quat, s: [f32; 3]) -> Pose {
    Pose {
        translation: Vec3::new(t[0], t[1], t[2]),
        rotation,
        scale: Vec3::new(s[0], s[1], s[2]),
    }
}

/// A forest of `n` entities in trees of ten: a root, three children, and two
/// children under each. Entity `10 k` is tree `k`'s root, `10 k + 9` a leaf.
struct Forest;

impl Game for Forest {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, n: &u32) {
        w.insert_resource(Plan::default());
        let at = |i: u32, depth: u32| {
            let r = turn(Vec3::Z, 7.0 * i as f32);
            let s = [1.0 + depth as f32 * 0.25; 3];
            pose([i as f32, depth as f32, 0.5], r, s)
        };
        for tree in 0..n / 10 {
            let root = w.spawn((Transform(at(tree, 0)), Node(0)));
            for child in 0..3 {
                let c = w.spawn((Transform(at(child, 1)), Node(1)));
                w.set_parent(c, Some(root)).unwrap();
                for leaf in 0..2 {
                    let g = w.spawn((Transform(at(leaf, 2)), Node(2)));
                    w.set_parent(g, Some(c)).unwrap();
                }
            }
        }
    }
    fn tick(w: &mut World, _: &Input, _: &u32) {
        let plan = *w.resource::<Plan>();
        for e in plan.movers.into_iter().flatten() {
            let mut t = w.require_mut::<Transform>(e);
            if plan.same {
                let kept = *t;
                t.set_if_neq(kept);
            } else {
                t.0.translation.x += 1.0;
            }
        }
        *w.resource_mut::<Plan>() = Plan::default();
    }
}

fn forest(n: u32) -> Result<Sim, String> {
    Sim::new::<Forest>(n, 1, Identity::default()).map_err(text)
}

/// Every entity, in entity order.
fn entities(sim: &Sim) -> Vec<Entity> {
    let mut all = Vec::new();
    sim.world()
        .query::<&Node>()
        .for_each_entity(|e, _| all.push(e));
    all
}

fn plan(sim: &mut Sim, movers: &[Entity], same: bool) {
    let mut plan = Plan {
        same,
        ..Plan::default()
    };
    for (slot, e) in plan.movers.iter_mut().zip(movers) {
        *slot = Some(*e);
    }
    sim.edit(|w| *w.resource_mut::<Plan>() = plan);
}

// The reference: 4 × 4 products in f64, row by row, from the standard rotation
// matrix of a quaternion.

type M4 = [[f64; 4]; 4];

fn matrix(p: Pose) -> M4 {
    let q = p.rotation;
    let (x, y, z, w) = (q.x as f64, q.y as f64, q.z as f64, q.w as f64);
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let s = [p.scale.x as f64, p.scale.y as f64, p.scale.z as f64];
    let t = [p.translation.x, p.translation.y, p.translation.z];
    let mut m = [[0.0; 4]; 4];
    for row in 0..3 {
        for col in 0..3 {
            m[row][col] = r[row][col] * s[col];
        }
        m[row][3] = t[row] as f64;
    }
    m[3][3] = 1.0;
    m
}

fn product(a: M4, b: M4) -> M4 {
    let mut m = [[0.0; 4]; 4];
    for (row, out) in m.iter_mut().enumerate() {
        for (col, cell) in out.iter_mut().enumerate() {
            *cell = (0..4).map(|k| a[row][k] * b[k][col]).sum();
        }
    }
    m
}

/// A matrix the engine wrote, by columns, as rows.
fn rows(columns: [[f32; 4]; 4]) -> M4 {
    let mut m = [[0.0; 4]; 4];
    for (col, column) in columns.iter().enumerate() {
        for (row, value) in column.iter().enumerate() {
            m[row][col] = *value as f64;
        }
    }
    m
}

fn distance(a: M4, b: M4) -> f64 {
    let squares = (0..16).map(|i| (a[i / 4][i % 4] - b[i / 4][i % 4]).powi(2));
    squares.sum::<f64>().sqrt()
}

/// A game whose setup builds nothing: each check builds its world by edits.
struct Empty;

impl Game for Empty {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn empty(seed: Option<Seed>) -> Result<Sim, String> {
    let sim = Sim::new::<Empty>((), 1, Identity::default()).map_err(text)?;
    inject(&sim, seed);
    Ok(sim)
}

fn chain(w: &mut World, poses: &[Pose]) -> Vec<Entity> {
    let mut out: Vec<Entity> = Vec::new();
    for (i, p) in poses.iter().enumerate() {
        let e = w.spawn((Transform(*p), Node(i as u32)));
        if let Some(parent) = out.last() {
            w.set_parent(e, Some(*parent)).unwrap();
        }
        out.push(e);
    }
    out
}

/// A fixed sequence of numbers from a seed.
struct Roll(u64);

impl Roll {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The definition the engine is held to: each entity's parent, and each one's
/// children in the order they were attached.
#[derive(Default)]
struct Model {
    parent: BTreeMap<Entity, Option<Entity>>,
    children: BTreeMap<Entity, Vec<Entity>>,
}

impl Model {
    fn spawn(&mut self, e: Entity) {
        self.parent.insert(e, None);
        self.children.insert(e, Vec::new());
    }
    fn under(&self, e: Entity, top: Entity) -> bool {
        let mut at = Some(e);
        while let Some(x) = at {
            if x == top {
                return true;
            }
            at = self.parent[&x];
        }
        false
    }
    fn refusal(&self, child: Entity, parent: Option<Entity>) -> Option<ParentRefused> {
        let mut named = [Some(child), parent].into_iter().flatten();
        if let Some(e) = named.find(|e| !self.parent.contains_key(e)) {
            return Some(ParentRefused::Dead(e));
        }
        match parent {
            Some(p) if p == child => Some(ParentRefused::ItsOwnParent(child)),
            Some(p) if self.under(p, child) => Some(ParentRefused::Cycle { child, parent: p }),
            _ => None,
        }
    }
    fn set_parent(&mut self, child: Entity, parent: Option<Entity>) {
        if self.parent[&child] == parent {
            return;
        }
        if let Some(old) = self.parent[&child] {
            self.children.get_mut(&old).unwrap().retain(|c| *c != child);
        }
        if let Some(p) = parent {
            self.children.get_mut(&p).unwrap().push(child);
        }
        self.parent.insert(child, parent);
    }
    /// The entity and everything under it, which a despawn takes.
    fn despawn(&mut self, e: Entity) -> Vec<Entity> {
        self.set_parent(e, None);
        let mut order = vec![e];
        self.descendants(e, &mut order);
        for x in &order {
            self.parent.remove(x);
            self.children.remove(x);
        }
        order
    }
    fn descendants(&self, e: Entity, out: &mut Vec<Entity>) {
        for c in &self.children[&e] {
            out.push(*c);
            self.descendants(*c, out);
        }
    }
}

/// Walks every list the engine holds, from its first child forward and from its
/// last backward, and compares it with the model: each entity's parent, children
/// and descendants, and that nothing names an entity that is not alive.
fn lists_agree(sim: &Sim, model: &Model, when: &str) -> Check {
    let w = sim.world();
    let most = model.parent.len() + 1;
    for (e, parent) in &model.parent {
        ensure!(w.alive(*e), "{when}: {e} should be alive");
        ensure!(
            w.parent(*e) == *parent,
            "{when}: the parent of {e} is {:?}, not {parent:?}",
            w.parent(*e)
        );
        let children: Vec<Entity> = w.children(*e).take(most).collect();
        ensure!(
            children == model.children[e],
            "{when}: the children of {e} are {children:?}, not in attachment order {:?}",
            model.children[e]
        );
        let mut backward: Vec<Entity> = w.children(*e).rev().take(most).collect();
        backward.reverse();
        ensure!(
            backward == model.children[e],
            "{when}: the children of {e}, read from the last, are {backward:?}, not {:?}",
            model.children[e]
        );
        let mut expected = Vec::new();
        model.descendants(*e, &mut expected);
        let found: Vec<Entity> = w.descendants(*e).take(most).collect();
        ensure!(
            found == expected,
            "{when}: the descendants of {e} are {found:?}"
        );
        for c in children {
            ensure!(
                w.alive(c),
                "{when}: {e} names a child {c} that is not alive"
            );
        }
    }
    let named = entities(sim)
        .into_iter()
        .filter_map(|e| Some((e, w.parent(e)?)));
    for (e, parent) in named {
        ensure!(
            w.alive(parent) && model.parent.contains_key(&e),
            "{when}: {e} names a parent {parent} that is not alive"
        );
    }
    Ok(())
}

/// The world poses and matrices, by entity.
type Poses = Vec<(Entity, Option<Pose>, Option<[[f32; 4]; 4]>)>;

fn poses(sim: &Sim) -> Poses {
    let w = sim.world();
    let row = |e: Entity| {
        let matrix = w.get::<WorldMatrix>(e).map(|m| m.0);
        (e, w.get::<WorldPose>(e).map(|p| p.0), matrix)
    };
    entities(sim).into_iter().map(row).collect()
}

fn a_pose(roll: &mut Roll) -> Pose {
    let f = |roll: &mut Roll, span: f32| (roll.below(2001) as f32 / 1000.0 - 1.0) * span;
    let axis = [Vec3::X, Vec3::Y, Vec3::Z][roll.below(3)];
    let rotation = match roll.below(3) {
        0 => Quat::IDENTITY,
        _ => turn(axis, f(roll, 180.0)),
    };
    let scale = match roll.below(4) {
        0 => [
            1.0 + roll.below(3) as f32 * 0.5,
            1.0,
            0.5 + roll.below(2) as f32,
        ],
        _ => [1.0 + roll.below(3) as f32 * 0.25; 3],
    };
    let t = [f(roll, 4.0), f(roll, 4.0), f(roll, 4.0)];
    pose(t, rotation, scale)
}
