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
    rescan: bool,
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
        if self.rescan && changes.changed_poses().next().is_some() {
            for (owner, _) in self.initial.borrow().iter() {
                std::hint::black_box(changes.pose(owner));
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
        Self::with_rescan(false)
    }

    fn with_rescan(rescan: bool) -> Rig {
        let (pairs, moves) = (Pairs::default(), Moves::default());
        let (initial, reported) = (Moves::default(), Moves::default());
        let mut renderer = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
        renderer.add(Slots {
            rescan,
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

    /// Both uploaded endpoints, before the picture admits them.
    fn pair(&self, e: Entity) -> Option<([u32; 10], [u32; 10])> {
        let (rows, _) = self.renderer.pending_buffers(0, None);
        rows.into_iter()
            .find(|(owner, _, _)| *owner == Owner::Entity(e))
            .map(|(_, _, (before, now))| (bits(before), bits(now)))
    }

    fn drawn_pair(&self, e: Entity) -> Option<([u32; 10], [u32; 10])> {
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

/// A settled actor against its projection, pixel for pixel, at each given pose.
fn check_coverage(
    test: &str,
    mut sim: Sim,
    poses: impl IntoIterator<Item = Pose>,
    coverage: usize,
) {
    let Some(mut device) = open(test) else { return };
    let size = [1024, 1024];
    attach(&mut device, 0, size).unwrap();
    let mut v = view(size[0], size[1]);
    let e = actor(&sim, 0);
    let origin = sim.world().require::<Transform>(e).0.translation;
    let mut renderer = renderer(None);
    for mut pose in poses {
        pose.translation += origin;
        sim.edit(|w| w.require_mut::<Transform>(e).0 = pose);
        renderer.advance(&mut sim, &mut [&mut v], 2, &Settings::default());
        let painted = common::device::paint(&renderer.report(&sim, &v, 1.0));
        let frame = renderer.frame(&sim, &v, 1.0, target(0, 1));
        let read = draw(&mut device, frame, 0).unwrap();
        assert_eq!(grey(&read), coverage, "{pose:?}");
        assert!(read == painted, "draw and report differ for {pose:?}");
    }
}

#[test]
fn a_root_turned_at_any_length_is_drawn_where_the_report_says() {
    check_coverage(
        "rotation length",
        stage(1),
        [
            Quat::IDENTITY,
            quat(0.0, 0.0, 0.0, 2.0),
            quat(f32::NAN, 0.0, 0.0, 1.0),
            quat(f32::INFINITY, 0.0, 0.0, 1.0),
            quat(f32::MAX, 0.0, 0.0, 1.0),
        ]
        .map(|rotation| Pose {
            rotation,
            ..Pose::IDENTITY
        }),
        64,
    );
}

#[test]
fn finding_a_root_with_a_zero_rotation_is_drawn_where_the_report_says() {
    check_coverage(
        "zero rotation",
        stage(1),
        [Pose {
            rotation: Quat::default(),
            ..Pose::IDENTITY
        }],
        64,
    );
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

#[test]
fn nonfinite_translation_or_scale_leaves_the_target_clear() {
    let poses = [f32::NAN, f32::INFINITY].into_iter().flat_map(|v| {
        [
            Pose {
                translation: Vec3::new(v, 0.0, 0.0),
                ..Pose::IDENTITY
            },
            Pose {
                scale: Vec3::new(1.0, v, 1.0),
                ..Pose::IDENTITY
            },
        ]
    });
    check_coverage("nonfinite placement", stage(1), poses.clone(), 0);
    let sorted = Sim::new::<common::motion::Motion>(1, 1, Identity::default()).unwrap();
    check_coverage("nonfinite placement with Y order", sorted, poses, 0);
}

#[test]
fn the_shader_keeps_the_squared_length_band_of_the_math() {
    for shader in renderer(None).shaders() {
        let (_, after) = shader
            .text
            .split_once("abs(squared - 1.0) <= bitcast<f32>(")
            .unwrap();
        let (digits, _) = after.split_once("u)").unwrap();
        assert_eq!(digits.parse::<u32>().unwrap(), Quat::UNIT_BAND.to_bits());
        let (_, after) = shader.text.split_once("const exact_min_square = ").unwrap();
        let (digits, _) = after.split_once("u;").unwrap();
        assert_eq!(
            digits.parse::<u32>().unwrap(),
            Quat::MIN_UNIT_SQUARED.to_bits()
        );
    }
}

// Drop one endpoint's admission in the actual module submitted to the device.
#[cfg(debug_assertions)]
fn skip_admission(frame: &mut exact_gpu_device::Frame, endpoint: &str) {
    let marker = format!("{endpoint} = exact_unit(");
    let mut changed = 0;
    for command in &frame.commands {
        let exact_gpu_device::Command::CreateShaderModule(_, range, _) = command else {
            continue;
        };
        let start = range.offset as usize;
        let shader = &mut frame.bytes[start..start + range.length as usize];
        let text = std::str::from_utf8(shader).unwrap();
        if let Some(at) = text.find(&marker) {
            let at = at + marker.find("exact_unit").unwrap();
            shader[at..at + "exact_unit".len()].fill(b' ');
            changed += 1;
        }
    }
    assert!(changed > 0);
}

/// Each endpoint turns an asymmetric sprite. A scalar multiple of a quaternion
/// must have the same weight in the middle picture as its parented counterpart.
type Pictures = Vec<Vec<[u8; 4]>>;
fn phase_pictures(parented: bool, _skip_now: bool) -> Option<(Pictures, u64)> {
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
    let r = Quat::from_axis_angle(Vec3::Z, 1.4);
    let mut pictures = Vec::new();
    for rotation in [
        quat(r.x * 2.0, r.y * 2.0, r.z * 2.0, r.w * 2.0),
        Quat::IDENTITY,
    ] {
        sim.edit(|w| w.require_mut::<Transform>(actor).0.rotation = rotation);
        renderer.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        for phase in [0.0, 0.5, 1.0] {
            let frame = renderer.frame(&sim, &v, phase, target(0, 1));
            #[cfg(debug_assertions)]
            let mut frame = frame;
            #[cfg(debug_assertions)]
            if _skip_now && pictures.is_empty() {
                skip_admission(&mut frame, "r1");
            }
            let picture = draw(&mut device, frame, 0).unwrap();
            assert!(grey(&picture) > 0);
            pictures.push(picture);
        }
    }
    sim.edit(|w| w.set_parent(actor, None).unwrap());
    Some((pictures, sim.hash()))
}

#[test]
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
            (i % 3) as f32 / 2.0
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_mixing_raw_rotations_changes_the_midpoint_picture() {
    let Some((want, _)) = phase_pictures(true, false) else {
        return;
    };
    let (raw, _) = phase_pictures(false, true).unwrap();
    let changed = raw[1].iter().zip(&want[1]).filter(|(a, b)| a != b).count();
    eprintln!("Raw current rotation changed {changed} midpoint pixels");
    assert!(changed > 0);
}

#[test]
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
        let (previous, now) = rig.drawn_pair(entity).unwrap();
        assert_eq!(now, bits(expected.admitted()));
        if entity == root {
            assert_eq!(previous, bits(composed(raw)));
            assert_ne!(rig.world_pose(entity).unwrap(), bits(expected));
        }
    }
}

#[test]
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
fn seeded_raw_reads_disagree_with_initial_and_moved_producer_poses() {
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
}

#[cfg(debug_assertions)]
fn admissions(n: u32, rescan: bool) -> (u64, u64) {
    let mut rig = Rig::with_rescan(rescan);
    let first = rig.sim.edit(|w| {
        let mut spawn = |i| w.spawn((Node(i), Transform(with(Quat::default()))));
        let first = spawn(0);
        for i in 1..n {
            spawn(i);
        }
        first
    });
    rig.advance();
    rig.advance();
    let before = rig.sim.edit(|w| {
        w.require_mut::<Transform>(first).0.translation.x += 1.0;
        w.pose_admissions()
    });
    rig.advance();
    let moved = rig.sim.edit(|w| w.pose_admissions());
    rig.advance();
    let still = rig.sim.edit(|w| w.pose_admissions());
    (moved - before, still - moved)
}

#[cfg(debug_assertions)]
#[test]
fn only_the_changed_owner_pays_for_a_producer_admission() {
    for n in [8, 64] {
        let bound = (1, 0);
        assert_eq!(admissions(n, false), bound);
        let scanned = admissions(n, true);
        assert_eq!(scanned, (1 + u64::from(n), 0));
        assert_ne!(scanned, bound);
    }
}

fn tiny_pictures(_flush: bool) -> usize {
    let mut device = open("tiny rotations").expect("a device for rotation admission");
    let size = [128, 128];
    attach(&mut device, 0, size).unwrap();
    let (mut sim, mut v, mut r) = (stage(1), view(size[0], size[1]), renderer(None));
    let actor = actor(&sim, 0);
    let mut picture = |rotation| {
        sim.edit(|w| {
            let mut t = w.require_mut::<Transform>(actor);
            t.0.rotation = Quat::IDENTITY;
            t.0.scale = Vec3::new(5.0, 3.0, 1.0);
        });
        r.advance(&mut sim, &mut [&mut v], 2, &Settings::default());
        sim.edit(|w| w.require_mut::<Transform>(actor).0.rotation = rotation);
        r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
        let frame = r.frame(&sim, &v, 0.5, target(0, 1));
        #[cfg(debug_assertions)]
        let mut frame = frame;
        #[cfg(debug_assertions)]
        if _flush {
            for c in &frame.commands {
                if let exact_gpu_device::Command::CreateShaderModule(_, range, _) = c {
                    let start = range.offset as usize;
                    let code = &mut frame.bytes[start..start + range.length as usize];
                    let keep = "return whole + u32(";
                    let at = std::str::from_utf8(code).unwrap().find(keep).unwrap();
                    let end = at + code[at..].iter().position(|b| *b == b';').unwrap();
                    code[at..end].fill(b' ');
                    code[at..at + 9].copy_from_slice(b"return 0u");
                }
            }
        }
        draw(&mut device, frame, 0).unwrap()
    };
    let identity = picture(Quat::IDENTITY);
    let turn = picture(quat(1.0, 0.0, 0.0, 0.0));
    assert_ne!(grey(&identity), grey(&turn));
    let edge = f32::MIN_POSITIVE.sqrt().to_bits();
    for (bits, expected) in [
        (57 << 23, &identity),
        (edge - 1, &identity),
        (edge, &turn),
        (edge + 1, &turn),
    ] {
        let actual = picture(quat(f32::from_bits(bits), 0.0, 0.0, 0.0));
        let different = actual.iter().zip(expected).filter(|(a, b)| a != b).count();
        assert_eq!(different, 0, "rotation component {bits:#010x}");
    }
    let component = f32::from_bits(edge - (1 << 23));
    let below = f32::from_bits(component.to_bits() - 3);
    assert!(picture(quat(below, below, below, below)) == identity);
    let actual = picture(quat(component, component, component, component));
    let expected = picture(quat(0.5, 0.5, 0.5, 0.5));
    assert!(
        expected != identity,
        "the four-component turn changes the picture"
    );
    actual
        .iter()
        .zip(expected)
        .filter(|(a, b)| **a != *b)
        .count()
}

#[test]
fn tiny_rotations_draw_the_admitted_midpoint_on_the_gpu() {
    assert_eq!(tiny_pictures(false), 0);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_flushing_partial_squares_changes_the_midpoint() {
    let different = tiny_pictures(true);
    eprintln!("flushing partial squares changed {different} pixels");
    assert!(different > 0);
}
