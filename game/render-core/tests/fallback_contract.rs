//! What the renderer's pose sync sends for a root whose world pose falls back to
//! its `Transform` (LLP 1183.005 P2; LLP 1183 D4's two generations): the bits of
//! each slot against what the pose step gave a root before, each change of
//! parent or transform at the tick it happens and the tick after, and what this
//! machine's GPU draws for a root whose rotation has no length.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use common::device::{attach, draw, open};
use common::{actor, renderer, stage, target, view, GREY};
use exact_game_core::math::{Lerp, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_render_core::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Node(u32);
#[derive(Clone, Debug, PartialEq)]
struct Mark;
components! { saved: [Node], looks: [Mark] }

/// Every entity with a `Node` is drawn as a `Mark`.
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Node>(w, |_, _, out| {
            out.look(Mark);
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(64.0)));
    }
}

type Pairs = Rc<RefCell<Vec<(Owner, (Pose, Pose))>>>;
type Moves = Rc<RefCell<Vec<(Owner, Pose)>>>;

/// A producer that draws nothing: it keeps a record for each mark, writes down
/// each pose the renderer tells it moved, and reads both generations of each
/// record's slot in the look report.
struct Slots {
    pairs: Pairs,
    moves: Moves,
    initial: Moves,
    reported: Moves,
}

impl Producer for Slots {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("fallback-slots");
        r.look::<Mark>();
        r.poses();
        r.pipeline(Pipeline::new(Role::DepthOnly, "vertex", &[]));
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, mark) in changes.of::<Mark>() {
            if mark.is_some() {
                self.initial
                    .borrow_mut()
                    .push((owner.clone(), changes.pose(owner)));
                out.set(owner, 0, Draw::new(0));
            } else {
                out.remove(owner, 0);
            }
        }
        for (owner, pose) in changes.changed_poses() {
            self.moves.borrow_mut().push((owner.clone(), *pose));
        }
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, out: &mut Reported<'_>) {
        out.each(|posed| {
            let pair = posed.pair();
            self.reported
                .borrow_mut()
                .push((posed.owner.clone(), posed.pose));
            self.pairs.borrow_mut().push((posed.owner.clone(), pair));
            None
        });
    }
}

struct Rig {
    sim: Sim,
    view: View,
    renderer: Renderer,
    pairs: Pairs,
    moves: Moves,
    initial: Moves,
    reported: Moves,
}

impl Rig {
    fn new() -> Rig {
        let (pairs, moves) = (Pairs::default(), Moves::default());
        let (initial, reported) = (Moves::default(), Moves::default());
        let mut renderer = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
        renderer.add(Slots {
            pairs: pairs.clone(),
            moves: moves.clone(),
            initial: initial.clone(),
            reported: reported.clone(),
        });
        let sim = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
        let size = Size {
            width: 64.0,
            height: 64.0,
        };
        let view = View::new(ViewId(0), size, 1.0);
        Rig {
            sim,
            view,
            renderer,
            pairs,
            moves,
            initial,
            reported,
        }
    }

    /// One tick drawn, as a host advances; the poses the producer was told of.
    fn advance(&mut self) -> Vec<(Owner, Pose)> {
        self.moves.borrow_mut().clear();
        let (sim, views) = (&mut self.sim, &mut [&mut self.view]);
        self.renderer.advance(sim, views, 1, &Settings::default());
        self.moves.borrow().clone()
    }

    /// Both generations of an entity's slot, if it has a record.
    fn pair(&self, e: Entity) -> Option<([u32; 10], [u32; 10])> {
        self.pairs.borrow_mut().clear();
        let _ = self.renderer.report(&self.sim, &self.view, 1.0);
        let pairs = self.pairs.borrow();
        let found = pairs.iter().find(|(owner, _)| *owner == Owner::Entity(e));
        found.map(|(_, (before, now))| (bits(*before), bits(*now)))
    }

    fn reported(&self, e: Entity, phase: f32) -> [u32; 10] {
        self.reported.borrow_mut().clear();
        self.renderer.report(&self.sim, &self.view, phase);
        let reports = self.reported.borrow();
        bits(
            reports
                .iter()
                .find(|(owner, _)| *owner == Owner::Entity(e))
                .unwrap()
                .1,
        )
    }

    fn world_pose(&self, e: Entity) -> Option<[u32; 10]> {
        self.sim.world().get::<WorldPose>(e).map(|p| bits(p.0))
    }
}

fn bits(p: Pose) -> [u32; 10] {
    let (t, r, s) = (p.translation, p.rotation, p.scale);
    [t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z].map(f32::to_bits)
}

/// What the pose step gave a root before its world pose fell back to its
/// transform: the world's frame composed with it, the rotation first admitted
/// at length one.
fn composed(local: Pose) -> Pose {
    let local = Pose {
        rotation: local.rotation.unit(),
        ..local
    };
    Pose::IDENTITY.compose(local)
}

fn with(rotation: Quat) -> Pose {
    Pose {
        translation: Vec3::new(1.5, -2.25, 3.0),
        rotation,
        scale: Vec3::ONE,
    }
}

fn quat(x: f32, y: f32, z: f32, w: f32) -> Quat {
    Quat { x, y, z, w }
}

/// The transforms whose root world pose moved, and one that did not.
fn cases() -> Vec<(&'static str, Pose)> {
    let past = quat(
        f32::from_bits(0x3ec4_7177),
        f32::from_bits(0x3f61_8408),
        f32::from_bits(0x3d96_1c19),
        f32::from_bits(0x3e88_d136),
    );
    let mut signed = with(Quat::from_axis_angle(Vec3::Z, 0.5));
    signed.translation.x = -0.0;
    let mut infinite = with(Quat::IDENTITY);
    infinite.translation.x = f32::INFINITY;
    vec![
        ("unit rotation", with(Quat::from_axis_angle(Vec3::Z, 0.5))),
        ("the first rotation past the tolerance", with(past)),
        ("rotation of length two", with(quat(0.0, 0.0, 0.0, 2.0))),
        ("zero quaternion", with(quat(0.0, 0.0, 0.0, 0.0))),
        ("NaN in r.x", with(quat(f32::NAN, 0.0, 0.0, 1.0))),
        ("negative zero in translation", signed),
        ("infinity in t.x", infinite),
    ]
}

/// A root's world row, its two slot endpoints and the independent composition.
type Slot = (&'static str, [u32; 10], ([u32; 10], [u32; 10]), [u32; 10]);

fn slots() -> Vec<Slot> {
    let mut out = Vec::new();
    for (name, pose) in cases() {
        let mut rig = Rig::new();
        rig.advance();
        let e = rig.sim.edit(|w| w.spawn((Transform(pose), Node(0))));
        rig.advance();
        rig.advance();
        let read = (rig.world_pose(e).unwrap(), rig.pair(e).unwrap());
        out.push((name, read.0, read.1, bits(composed(pose))));
    }
    out
}

/// Evidence: both generations of a root's slot are its world pose, which is its
/// transform as given; and the cases where that is not what was sent before.
#[test]
fn a_root_slot_holds_its_transform_as_given() {
    let mut moved = Vec::new();
    for (name, world, (before, now), old) in slots() {
        assert_eq!((before, now), (world, world), "{name}");
        if now != old {
            moved.push(name);
        }
    }
    assert_eq!(moved.len(), cases().len() - 1, "{moved:?}");
    assert!(!moved.contains(&"unit rotation"));
}

#[test]
fn each_root_slot_endpoint_admits_the_old_composition() {
    for ((name, raw), (_, world, (a, b), old)) in cases().into_iter().zip(slots()) {
        assert_eq!(world, bits(raw), "{name}");
        assert_eq!((a, b), (world, world), "{name}");
        assert_eq!(bits(raw.admitted()), old, "{name}");
    }
}

fn turned(x: f32, degrees: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, 1.0, 0.5),
        rotation: Quat::from_axis_angle(Vec3::Z, degrees.to_radians()),
        scale: Vec3::new(2.0, 2.0, 2.0),
    }
}

/// One change to `c`, made in an edit after a settled tick; then the tick it is
/// drawn at and the tick after. At each: both generations of the slot, the
/// world pose, and how often the producer was told `c` moved.
type Step = (Option<([u32; 10], [u32; 10])>, Option<[u32; 10]>, usize);

fn transition(change: &str, fault: Option<RenderFault>) -> (Step, Step, Step) {
    let mut rig = Rig::new();
    common::inject(&mut rig.renderer, fault);
    let (p1, p2, c) = rig.sim.edit(|w| {
        let p1 = w.spawn((Transform(turned(10.0, 30.0)), Node(1)));
        let p2 = w.spawn((Transform(turned(-4.0, 75.0)), Node(2)));
        let c = match change {
            "gains a transform after its parent" => w.spawn(Node(3)),
            _ => w.spawn((Transform(turned(1.0, 20.0)), Node(3))),
        };
        let parented = [
            "loses its parent",
            "its parent is destroyed",
            "gains a transform after its parent",
            "loses its transform while parented",
            "its parent moves",
        ];
        if parented.contains(&change) {
            w.set_parent(c, Some(p1)).unwrap();
        }
        (p1, p2, c)
    });
    rig.advance();
    rig.advance();
    let read = |rig: &Rig, told: Vec<(Owner, Pose)>| {
        let told = told.iter().filter(|(o, _)| *o == Owner::Entity(c)).count();
        (rig.pair(c), rig.world_pose(c), told)
    };
    let settled = rig.advance();
    let settled = read(&rig, settled);
    rig.sim.edit(|w| match change {
        "gains a parent" => w.set_parent(c, Some(p1)).unwrap(),
        "loses its parent" => w.set_parent(c, None).unwrap(),
        "its parent is destroyed" => drop(w.despawn(p1)),
        "reparented twice in one tick" => {
            w.set_parent(c, Some(p1)).unwrap();
            w.set_parent(c, Some(p2)).unwrap();
        }
        "gains a transform after its parent" => w.insert(c, Transform(turned(1.0, 20.0))),
        "loses its transform while parented" => drop(w.remove::<Transform>(c)),
        "the root moves" => w.require_mut::<Transform>(c).0 = turned(7.0, 50.0),
        "its parent moves" => w.require_mut::<Transform>(p1).0 = turned(12.0, 35.0),
        _ => unreachable!(),
    });
    let first = rig.advance();
    let first = read(&rig, first);
    let second = rig.advance();
    let second = read(&rig, second);
    (settled, first, second)
}

/// Each change is drawn at the tick it happens: the slot's generation now is
/// the world pose (the identity where it has none), the producer is told once,
/// a removal included, and at the tick after both generations are that pose
/// and it is told nothing.
fn transitions(fault: Option<RenderFault>) -> Result<(), String> {
    let changes = [
        ("gains a parent", true),
        ("loses its parent", true),
        ("its parent is destroyed", false),
        ("reparented twice in one tick", true),
        ("gains a transform after its parent", true),
        ("loses its transform while parented", true),
        ("the root moves", true),
        ("its parent moves", true),
    ];
    let identity = bits(Pose::IDENTITY);
    for (change, drawn) in changes {
        let (settled, first, second) = transition(change, fault);
        println!("{change}: {settled:x?}\n  {first:x?}\n  {second:x?}");
        let (pair, world, told) = first;
        let now = pair.map(|(_, now)| now);
        let held = match pair {
            Some(_) => now == Some(world.unwrap_or(identity)),
            None => !drawn,
        };
        if told != 1 || !held {
            return Err(format!("{change}: the tick it happens: {first:x?}"));
        }
        let (pair, world, told) = second;
        let settled =
            pair.is_none_or(|(before, now)| before == now && now == world.unwrap_or(identity));
        if told != 0 || !settled {
            return Err(format!("{change}: the tick after: {second:x?}"));
        }
    }
    Ok(())
}

#[test]
fn each_transition_is_sent_once_and_both_generations_settle() {
    transitions(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_slot_that_keeps_a_removed_pose_is_refused() {
    let found = transitions(Some(RenderFault::KeepsRemovedPose)).unwrap_err();
    let removals = [
        "its parent is destroyed",
        "loses its transform while parented",
    ];
    assert!(removals.iter().any(|r| found.starts_with(r)), "{found}");
}

/// Grey pixels: an actor's sprite, untinted.
fn grey(pixels: &[[u8; 4]]) -> usize {
    pixels.iter().filter(|p| **p == GREY).count()
}

/// Draws the scripted stage's actor 0 with a rotation, alone, on this machine's
/// GPU at phase one: how many pixels its sprite covers, and how many the look
/// report gives it.
fn drawn_with(test: &str, rotation: Quat, raw_upload: bool) -> Option<(usize, usize)> {
    let mut device = open(test)?;
    let size = [1024, 1024];
    attach(&mut device, 0, size).unwrap();
    let (mut sim, mut v) = (stage(1), view(size[0], size[1]));
    let e = actor(&sim, 0);
    sim.edit(|w| {
        if raw_upload {
            let parent = w.spawn(Transform(Pose::IDENTITY));
            w.set_parent(e, Some(parent)).unwrap();
        }
        w.require_mut::<Transform>(e).0.rotation = rotation;
    });
    let mut renderer = renderer(None);
    renderer.advance(&mut sim, &mut [&mut v], 2, &Settings::default());
    let report = renderer.report(&sim, &v, 1.0);
    let painted = common::device::paint(&report);
    let mut frame = renderer.frame(&sim, &v, 1.0, target(0, 1));
    if raw_upload {
        assert!(substitute_raw_slot(&mut frame, e, sim.world().require::<Transform>(e).0) > 0);
    }
    let read = draw(&mut device, frame, 0).unwrap();
    Some((grey(&read), grey(&painted)))
}

/// Evidence: a root with a unit rotation and one with a rotation of length two
/// are drawn where the report says.
#[test]
fn a_root_turned_at_any_length_is_drawn_where_the_report_says() {
    let test = "a_root_turned_at_any_length_is_drawn_where_the_report_says";
    for rotation in [Quat::IDENTITY, quat(0.0, 0.0, 0.0, 2.0)] {
        let Some((read, painted)) = drawn_with(test, rotation, false) else {
            return;
        };
        println!("{rotation:?}: {read} pixels drawn, {painted} reported");
        assert!(
            read > 0 && read == painted,
            "{rotation:?}: {read} and {painted}"
        );
    }
}

#[test]
#[ignore = "A raw zero rotation draws nothing and shader admission is owed."]
fn finding_a_root_with_a_zero_rotation_is_drawn_where_the_report_says() {
    let test = "finding_a_root_with_a_zero_rotation_is_drawn_where_the_report_says";
    let Some((read, painted)) = drawn_with(test, quat(0.0, 0.0, 0.0, 0.0), false) else {
        return;
    };
    assert_eq!((read, painted), (64, 64));
}

/// Evidence: a restore over a tick that gave a root a parent puts its slot back
/// to its transform as given, and the producer is told.
#[test]
fn a_restore_over_a_reparent_puts_a_root_slot_back() {
    let mut rig = Rig::new();
    let (p, c) = rig.sim.edit(|w| {
        let p = w.spawn((Transform(turned(10.0, 30.0)), Node(1)));
        let c = w.spawn((Transform(with(quat(0.0, 0.0, 0.0, 2.0))), Node(2)));
        (p, c)
    });
    rig.advance();
    rig.advance();
    let (_, before) = rig.pair(c).unwrap();
    rig.sim.hold_confirmation();
    let checkpoint = rig.sim.checkpoint();
    rig.sim.edit(|w| w.set_parent(c, Some(p)).unwrap());
    rig.advance();
    let (_, parented) = rig.pair(c).unwrap();
    assert_ne!(parented, before);
    rig.sim.restore(&checkpoint).unwrap();
    let told = rig.advance();
    let (_, after) = rig.pair(c).unwrap();
    assert_eq!(after, before);
    assert_eq!(Some(after), rig.world_pose(c));
    assert!(told.iter().any(|(owner, _)| *owner == Owner::Entity(c)));
}

// Replace only a matching endpoint at the actor's slot in an encoded buffer write.
fn substitute_raw_slot(frame: &mut exact_gpu_device::Frame, e: Entity, raw: Pose) -> usize {
    let bytes = |p| bits(p).map(u32::to_le_bytes);
    let (want, raw) = (bytes(composed(raw)), bytes(raw));
    let mut changed = 0;
    for cmd in &frame.commands {
        let exact_gpu_device::Command::WriteBuffer { offset, bytes, .. } = cmd else {
            continue;
        };
        let Some(at) = (u64::from(e.index) * 40).checked_sub(*offset) else {
            continue;
        };
        if at + 40 > u64::from(bytes.length) {
            continue;
        }
        let begin = bytes.offset as usize + at as usize;
        let row = &mut frame.bytes[begin..begin + 40];
        if row == want.as_flattened() {
            row.copy_from_slice(raw.as_flattened());
            changed += 1;
        }
    }
    changed
}

#[cfg(debug_assertions)]
#[test]
fn seeded_zero_rotation_upload_loses_the_reported_pixels() {
    if let Some(result) = drawn_with("seeded_zero_rotation_upload", Quat::default(), true) {
        assert_eq!(result, (0, 64));
    }
}

/// Each endpoint turns an asymmetric sprite. A scalar multiple of a quaternion
/// must have the same weight in the middle picture as its parented counterpart.
type Pictures = Vec<Vec<[u8; 4]>>;
fn phase_pictures(parented: bool, raw_upload: bool) -> Option<(Pictures, u64)> {
    let mut device = open("phase_pictures")?;
    let size = [256, 256];
    attach(&mut device, 0, size).unwrap();
    let (mut sim, mut v) = (stage(1), view(size[0], size[1]));
    let actor = actor(&sim, 0);
    sim.edit(|w| {
        let parent = w.spawn(Transform(Pose::IDENTITY));
        if parented {
            w.set_parent(actor, Some(parent)).unwrap();
        }
        let mut transform = w.require_mut::<Transform>(actor);
        transform.0.scale = Vec3::new(8.0, 3.0, 1.0);
        transform.0.translation.x = -0.0;
    });
    let mut renderer = renderer(None);
    renderer.advance(&mut sim, &mut [&mut v], 2, &Settings::default());
    sim.edit(|w| {
        let r = Quat::from_axis_angle(Vec3::Z, 1.4);
        w.require_mut::<Transform>(actor).0.rotation =
            quat(r.x * 2.0, r.y * 2.0, r.z * 2.0, r.w * 2.0);
    });
    renderer.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    let mut pictures = Vec::new();
    for phase in [0.0, 0.5, 1.0] {
        let mut frame = renderer.frame(&sim, &v, phase, target(0, 1));
        if raw_upload {
            let local = sim.world().require::<Transform>(actor).0;
            let changed = substitute_raw_slot(&mut frame, actor, local);
            if phase == 0.0 {
                assert!(changed > 0);
            }
        }
        let picture = draw(&mut device, frame, 0).unwrap();
        assert!(grey(&picture) > 0);
        pictures.push(picture);
    }
    sim.edit(|w| w.set_parent(actor, None).unwrap());
    Some((pictures, sim.hash()))
}

#[test]
#[ignore = "The shader weights a raw rotation by its length between generations and per-generation shader admission is owed."]
fn both_generations_draw_the_identity_parent_picture() {
    let Some((want, hash)) = phase_pictures(true, false) else {
        return;
    };
    let (got, got_hash) = phase_pictures(false, false).unwrap();
    assert_eq!(got_hash, hash);
    for (i, (a, b)) in got.iter().zip(&want).enumerate() {
        assert_eq!(
            a.iter().zip(b).filter(|(a, b)| a != b).count(),
            0,
            "phase {}",
            i as f32 / 2.0
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_mixing_raw_rotations_changes_the_midpoint_picture() {
    let Some((want, _)) = phase_pictures(true, false) else {
        return;
    };
    let (raw, _) = phase_pictures(true, true).unwrap();
    assert_ne!(raw[1], want[1]);
}

#[test]
#[ignore = "Producers and reports read the raw endpoints used for drawing and shader admission is owed."]
fn producers_read_each_endpoints_own_composition() {
    let mut rig = Rig::new();
    let raw = with(quat(0.0, 0.0, 0.0, 2.0));
    let (root, child) = rig.sim.edit(|w| {
        let root = w.spawn((Transform(raw), Node(1)));
        let parent = w.spawn(Transform(with(quat(0.0, 0.0, 0.0, 1.000004))));
        let child = w.spawn((Transform(with(quat(0.0, 0.0, 0.0, 1.000004))), Node(2)));
        w.set_parent(child, Some(parent)).unwrap();
        (root, child)
    });
    rig.advance();
    let added = rig
        .initial
        .borrow()
        .iter()
        .find(|(o, _)| *o == Owner::Entity(root))
        .unwrap()
        .1;
    assert_eq!(bits(added), bits(composed(raw)));
    rig.advance();
    rig.sim.edit(|w| {
        w.require_mut::<Transform>(root).0.translation.x = -0.0;
        w.require_mut::<Transform>(child).0.translation.y = 3.0;
    });
    let moves = rig.advance();
    let child_world = rig.sim.world().require::<WorldPose>(child).0;
    assert_ne!(bits(child_world), bits(child_world.admitted()));
    let mut next = raw;
    next.translation.x = -0.0;
    for (entity, expected) in [(root, composed(next)), (child, child_world)] {
        let (_, moved) = moves
            .iter()
            .find(|(o, _)| *o == Owner::Entity(entity))
            .unwrap();
        assert_eq!(bits(*moved), bits(expected));
        let (previous, now) = rig.pair(entity).unwrap();
        assert_eq!(now, bits(expected));
        if entity == root {
            assert_eq!(previous, bits(composed(raw)));
            assert_ne!(rig.world_pose(entity).unwrap(), bits(expected));
        }
    }
}

#[test]
#[ignore = "A draw keeps the previous raw endpoint across an overwrite and shader admission is owed."]
fn overwriting_an_exception_settles_both_raw_and_drawn_endpoints() {
    let mut rig = Rig::new();
    let raw = with(quat(0.0, 0.0, 0.0, 2.0));
    let entity = rig.sim.edit(|w| w.spawn((Transform(raw), Node(1))));
    rig.advance();
    rig.advance();
    let next = turned(2.0, 25.0);
    rig.sim
        .edit(|w| w.require_mut::<Transform>(entity).0 = next);
    rig.advance();
    assert_eq!(rig.pair(entity).unwrap(), (bits(raw), bits(next)));
    for phase in [0.0, 0.5, 1.0] {
        let expected = composed(raw).lerp(composed(next), phase);
        assert_eq!(rig.reported(entity, phase), bits(expected));
    }
    rig.advance();
    assert_eq!(rig.pair(entity).unwrap(), (bits(next), bits(next)));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_mirrors_reach_producer_queries_notifications_and_reports() {
    let mut rig = Rig::new();
    rig.sim.inject_hier(HierFault::CopyAsGiven);
    let pose = with(Quat::default());
    let e = rig.sim.edit(|w| w.spawn((Transform(pose), Node(1))));
    rig.advance();
    let added = rig.initial.borrow().last().unwrap().1;
    assert_ne!(bits(added), bits(composed(pose)));
    let mut next = pose;
    next.rotation.w = 2.0;
    rig.sim.edit(|w| w.require_mut::<Transform>(e).0 = next);
    let moves = rig.advance();
    assert_ne!(bits(moves.last().unwrap().1), bits(composed(next)));
    let (before, now) = rig.pair(e).unwrap();
    assert_ne!(before, bits(composed(pose)));
    assert_ne!(now, bits(composed(next)));
}
