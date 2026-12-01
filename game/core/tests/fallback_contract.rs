//! An independent check of the world pose a root reads through the store's
//! fallback to its `Transform` (LLP 1183.005 P2), against what the pose step
//! gave it before: a root's `WorldPose` by every door, the same entity with an
//! identity parent and without, each change of parent or transform at the tick
//! it happens and the tick after, a transform written and read in one tick, a
//! read of world poses beside a write of transforms, and saved state.

use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// A saved marker every entity has, so a query finds them all.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Node(pub u32);

/// The bits of the world pose `present` read of an entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawn(pub [u32; 10], [u32; 10]);

/// What the next tick does, once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Plan {
    pub op: u32,
    pub a: Option<Entity>,
    pub b: Option<Entity>,
    pub c: Option<Entity>,
    pub to: Pose,
}

/// What a tick read of world poses after writing a transform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Seen {
    pub root: Pose,
    pub child: Pose,
    pub root_now: Pose,
    pub child_now: Pose,
}

components! {
    saved: [Node],
    looks: [Drawn],
    resources: [Plan, Seen],
}

const ADOPT: u32 = 1;
const ORPHAN: u32 = 2;
const DESTROY: u32 = 3;
const TWICE: u32 = 4;
const GIVE: u32 = 5;
const TAKE: u32 = 6;
const MOVE_AND_READ: u32 = 7;
const BACK_AND_FORTH: u32 = 8;

/// A game whose tick runs one planned operation, and whose present draws each
/// entity's world pose as its bits. Pages of `ROWS` rows.
struct Probe<const ROWS: usize>;

impl<const ROWS: usize> Game for Probe<ROWS> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list()).page_rows(ROWS)
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Plan::default());
        w.insert_resource(Seen::default());
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let plan = *w.resource::<Plan>();
        let (a, b, c) = (plan.a, plan.b, plan.c);
        match plan.op {
            ADOPT => w.set_parent(a.unwrap(), b).unwrap(),
            ORPHAN => w.set_parent(a.unwrap(), None).unwrap(),
            DESTROY => drop(w.despawn(a.unwrap())),
            TWICE => {
                w.set_parent(a.unwrap(), b).unwrap();
                w.set_parent(a.unwrap(), c).unwrap();
            }
            BACK_AND_FORTH => {
                w.set_parent(a.unwrap(), b).unwrap();
                w.set_parent(a.unwrap(), None).unwrap();
            }
            GIVE => w.insert(a.unwrap(), Transform(plan.to)),
            TAKE => drop(w.remove::<Transform>(a.unwrap())),
            MOVE_AND_READ => {
                let (root, child) = (a.unwrap(), b.unwrap());
                w.require_mut::<Transform>(root).0 = plan.to;
                let seen = Seen {
                    root: w.require::<WorldPose>(root).0,
                    child: w.require::<WorldPose>(child).0,
                    root_now: w.pose_now(root).unwrap(),
                    child_now: w.pose_now(child).unwrap(),
                };
                *w.resource_mut::<Seen>() = seen;
            }
            _ => {}
        }
        if plan.op != 0 {
            *w.resource_mut::<Plan>() = Plan::default();
        }
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Node>(w, |e, _, out| {
            if let Some(pose) = w.get::<WorldPose>(e) {
                out.look(Drawn(bits(pose.0), bits(w.admit_world_pose(e, &pose))));
            }
        });
    }
}

type Wide = Probe<512>;
type Narrow = Probe<64>;

fn sim<G: Game<Args = ()>>() -> Sim {
    Sim::new::<G>((), 1, Identity::default()).unwrap()
}

fn plan(sim: &mut Sim, op: u32, a: Entity, b: Option<Entity>, c: Option<Entity>, to: Pose) {
    let a = Some(a);
    sim.edit(|w| *w.resource_mut::<Plan>() = Plan { op, a, b, c, to });
}

fn bits(p: Pose) -> [u32; 10] {
    let (t, r, s) = (p.translation, p.rotation, p.scale);
    [t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z].map(f32::to_bits)
}

/// What the pose step gave a root before its world pose fell back to its
/// transform, and what `World::pose_now` still gives it: the world's frame
/// composed with the transform, its rotation first admitted at length one
/// (`Quat::unit`). The old step's own test held its copy to this, bit for bit.
fn composed(local: Pose) -> Pose {
    let local = Pose {
        rotation: local.rotation.unit(),
        ..local
    };
    Pose::IDENTITY.compose(local)
}

/// A transform of each kind whose world pose the old step could change, and of
/// kinds it could not, each with its name.
fn cases() -> Vec<(String, Pose)> {
    let base = Pose {
        translation: Vec3::new(1.5, -2.25, 3.0),
        rotation: Quat::from_axis_angle(Vec3::new(0.48, 0.6, 0.64), 0.7),
        scale: Vec3::new(1.0, 1.0, 1.0),
    };
    let with = |q: Quat| Pose {
        rotation: q,
        ..base
    };
    let at = Quat {
        x: f32::from_bits(0x3ec4_7177),
        y: f32::from_bits(0x3f61_8408),
        z: f32::from_bits(0x3d96_1c19),
        w: f32::from_bits(0x3e88_d136),
    };
    let off = |q: Quat| (q.dot(q) - 1.0).abs();
    // The nearest rotations to `at` on either side of the tolerance, by one
    // unit in the last place of `w` at a time.
    let nudged = |up: bool, over: bool| {
        (1..64)
            .map(|k| {
                let w = at.w.to_bits();
                let w = f32::from_bits(if up { w + k } else { w - k });
                Quat { w, ..at }
            })
            .find(|q| (off(*q) > 1e-5) == over && off(*q) != 1e-5)
            .unwrap()
    };
    let (under, over) = match off(nudged(true, true)) > 1e-5 {
        true => (nudged(false, false), nudged(true, true)),
        false => (nudged(true, false), nudged(false, true)),
    };
    let mut out = vec![
        ("unit rotation".to_owned(), base),
        ("identity".to_owned(), Pose::IDENTITY),
        ("rotation under the tolerance".to_owned(), with(under)),
        ("the first rotation past the tolerance".to_owned(), with(at)),
        ("rotation over the tolerance".to_owned(), with(over)),
        (
            "rotation of length two".to_owned(),
            with(Quat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 2.0,
            }),
        ),
        (
            "zero quaternion".to_owned(),
            with(Quat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 0.0,
            }),
        ),
    ];
    let mut t = base;
    t.translation.x = -0.0;
    out.push(("negative zero in translation".to_owned(), t));
    let mut r = base;
    r.rotation = Quat {
        x: -0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };
    out.push(("negative zero in rotation".to_owned(), r));
    let mut s = base;
    s.scale.x = -0.0;
    out.push(("negative zero in scale".to_owned(), s));
    let names = [
        "t.x", "t.y", "t.z", "r.x", "r.y", "r.z", "r.w", "s.x", "s.y", "s.z",
    ];
    for (value, what) in [(f32::NAN, "NaN"), (f32::INFINITY, "infinity")] {
        for (field, name) in names.iter().enumerate() {
            let mut fields = bits(base).map(f32::from_bits);
            fields[field] = value;
            let p = Pose {
                translation: Vec3::new(fields[0], fields[1], fields[2]),
                rotation: Quat {
                    x: fields[3],
                    y: fields[4],
                    z: fields[5],
                    w: fields[6],
                },
                scale: Vec3::new(fields[7], fields[8], fields[9]),
            };
            out.push((format!("{what} in {name}"), p));
        }
    }
    for (name, rotation) in [
        (
            "negative identity",
            Quat {
                w: -1.0,
                ..Quat::default()
            },
        ),
        (
            "negative length two",
            Quat {
                w: -2.0,
                ..Quat::default()
            },
        ),
        (
            "subnormal rotation",
            Quat {
                x: f32::from_bits(1),
                ..Quat::default()
            },
        ),
        (
            "overflowing rotation",
            Quat {
                y: f32::MAX,
                ..Quat::default()
            },
        ),
    ] {
        out.push((name.into(), with(rotation)));
    }
    for (name, scale) in [
        ("flat scale", 0.0),
        ("reflected scale", -2.0),
        ("negative infinite scale", f32::NEG_INFINITY),
    ] {
        out.push((
            name.into(),
            Pose {
                scale: Vec3::splat(scale),
                ..base
            },
        ));
    }
    assert_eq!(out.len(), 37);
    out
}

/// No `f32` squared length is exactly the old tolerance away from one: near one
/// a squared length moves in steps of 2^-24, and 1e-5 lies between the 167th and
/// the 168th. The first rotation past it is the 168th, the first the old step
/// normalized; the case under it keeps its length.
#[test]
fn the_cases_sit_where_their_names_say_about_the_old_tolerance() {
    let all = cases();
    let rotation = |name: &str| all.iter().find(|(n, _)| n == name).unwrap().1.rotation;
    let off = |q: Quat| (q.dot(q) - 1.0).abs();
    let step = f32::from_bits(0x3380_0000);
    let first_past = rotation("the first rotation past the tolerance");
    assert_eq!(off(first_past), 168.0 * step);
    assert!(167.0 * step < 1e-5 && 1e-5 < 168.0 * step);
    assert!(off(rotation("rotation under the tolerance")) <= 167.0 * step);
    assert!(off(rotation("rotation over the tolerance")) > 1e-5);
    let kept = |q: Quat| q.unit() == q;
    assert!(kept(rotation("rotation under the tolerance")));
    assert!(!kept(first_past) && !kept(rotation("rotation over the tolerance")));
}

/// Every door a game, presentation, a tool or a saved copy reads a world pose
/// through, each with the bits it returned for `e`.
fn doors<G: Game<Args = ()>>(sim: &mut Sim, e: Entity) -> Doors {
    read_doors::<G>(sim, e, false)
}

fn read_doors<G: Game<Args = ()>>(sim: &mut Sim, e: Entity, admit: bool) -> Doors {
    let of = |w: &Read, p: &WorldPose| bits(if admit { w.admit_world_pose(e, p) } else { p.0 });
    let mut out = Vec::new();
    {
        let w = sim.world();
        let of = |p: &WorldPose| of(&w, p);
        out.push(("Read::get", w.get::<WorldPose>(e).map(|p| of(&p))));
        let mut found = None;
        w.query::<&WorldPose>().for_each_entity(|x, p| {
            if x == e {
                found = Some(of(p));
            }
        });
        out.push(("query", found));
        let mut found = None;
        w.query::<(&Node, Option<&WorldPose>)>()
            .for_each_entity(|x, (_, p)| {
                if x == e {
                    found = p.map(of);
                }
            });
        out.push(("optional term", found));
        let pages = w.pages::<WorldPose>();
        out.push(("pages", pages.get(e.index).map(of)));
        let (rows, mut found) = (pages.rows(), None);
        if let Some(page) = pages.page(e.index as usize / rows) {
            let k = e.index as usize % rows;
            page.for_each_run(0..rows, |start, slice| {
                if (start..start + slice.len()).contains(&k) {
                    found = Some(of(&slice[k - start]));
                }
            });
        }
        out.push(("page run", found));
        let present = w.has::<WorldPose>(e);
        let mut with = false;
        w.query::<&Node>()
            .with::<WorldPose>()
            .for_each_entity(|x, _| with |= x == e);
        assert_eq!(present, with, "`has` and a `with` filter disagree");
        assert_eq!(present, out[0].1.is_some(), "`has` and `get` disagree");
    }
    let from_world = |w: &World, p: &WorldPose| {
        bits(if admit {
            w.admit_world_pose(e.index, p)
        } else {
            p.0
        })
    };
    let tick = sim.edit(|w| w.get::<WorldPose>(e).map(|p| from_world(w, &p)));
    out.push(("World::get", tick));
    let dense = sim.edit(|w| {
        let mut found = None;
        w.query::<(&WorldPose, &mut Node)>()
            .for_each_run(|first, (poses, _)| {
                if (first..first + poses.len() as u32).contains(&e.index) {
                    found = Some(from_world(w, &poses[(e.index - first) as usize]));
                }
            });
        found
    });
    out.push(("dense run", dense));
    sim.present(&Settings::default());
    out.push((
        "present",
        sim.looks()
            .get::<Drawn>(e)
            .map(|d| if admit { d.1 } else { d.0 }),
    ));
    let opened = sim.checkpoint().open();
    out.push((
        "checkpoint",
        opened
            .world()
            .get::<WorldPose>(e)
            .map(|p| of(&opened.world(), &p)),
    ));
    let loaded = Sim::load::<G>(&sim.save()).unwrap();
    out.push((
        "save and load",
        loaded
            .world()
            .get::<WorldPose>(e)
            .map(|p| of(&loaded.world(), &p)),
    ));
    sim.rebuild_derived();
    out.push((
        "rebuilt",
        sim.world()
            .get::<WorldPose>(e)
            .map(|p| of(&sim.world(), &p)),
    ));
    out
}

/// A root with each case's transform, after a tick, read by every door.
type Doors = Vec<(&'static str, Option<[u32; 10]>)>;

fn root_reads<G: Game<Args = ()>>() -> Vec<(String, Pose, Doors)> {
    seeded_reads::<G>(None)
}

/// As [`root_reads`], with a store fault injected, in a development build.
fn seeded_reads<G: Game<Args = ()>>(_seed: Option<Fault>) -> Vec<(String, Pose, Doors)> {
    let mut out = Vec::new();
    for (name, pose) in cases() {
        let mut sim = sim::<G>();
        #[cfg(debug_assertions)]
        if let Some(fault) = _seed {
            sim.inject(fault);
        }
        let e = sim.edit(|w| w.spawn((Transform(pose), Node(0))));
        sim.step(1);
        let read = doors::<G>(&mut sim, e);
        out.push((name, pose, read));
    }
    out
}

fn doors_agree(seed: Option<Fault>) -> Result<(), String> {
    let reads = seeded_reads::<Wide>(seed).into_iter();
    for (name, _, read) in reads.chain(seeded_reads::<Narrow>(seed)) {
        let first = read[0].1;
        for (door, got) in &read {
            if *got != first {
                return Err(format!("{name}: {door} read {got:x?}, `get` {first:x?}"));
            }
        }
    }
    Ok(())
}

#[test]
fn every_door_returns_one_answer_for_a_root() {
    doors_agree(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_page_run_that_skips_its_first_row_is_refused() {
    let found = doors_agree(Some(Fault::PageRunsSkipFirst)).unwrap_err();
    assert!(found.contains("page run"), "{found}");
}

/// Evidence: a rotation turned each tick by a unit step and never normalized
/// leaves the old tolerance; from then a root and the same entity under an
/// identity parent read rotations of different lengths.
#[test]
fn an_unnormalized_turn_leaves_the_old_tolerance() {
    let step = Quat::from_axis_angle(Vec3::new(0.48, 0.6, 0.64), 0.01);
    let mut r = Quat::IDENTITY;
    let left = (1..=1_000_000u32).find(|_| {
        r = step * r;
        r.unit() != r
    });
    println!("an unnormalized turn left the tolerance after {left:?} ticks");
    assert!(left.is_some());
}

#[test]
fn a_root_reads_its_transform_as_given() {
    for (name, pose, read) in root_reads::<Wide>() {
        assert_eq!(read[0].1, Some(bits(pose)), "{name}");
    }
}

fn pose_from_bits(fields: [u32; 10]) -> Pose {
    let [x, y, z, qx, qy, qz, qw, sx, sy, sz] = fields.map(f32::from_bits);
    Pose {
        translation: Vec3::new(x, y, z),
        rotation: Quat {
            x: qx,
            y: qy,
            z: qz,
            w: qw,
        },
        scale: Vec3::new(sx, sy, sz),
    }
}

fn reference_rows() -> Vec<[u32; 10]> {
    let rows = include_str!("fixtures/root-world-pose.hex");
    rows.lines()
        .skip(1)
        .map(|line| {
            let words: Vec<_> = line
                .split_whitespace()
                .map(|word| u32::from_str_radix(word, 16).unwrap())
                .collect();
            one_nan(words.try_into().unwrap())
        })
        .collect()
}

/// The words with every NaN written as one: an operation with no result (an
/// infinite translation composed) gives a NaN whose sign is the processor's,
/// set on x86-64, where the reference rows were taken, and clear on arm64.
/// Every other word, a signed zero and an infinity included, stays as it is.
fn one_nan(words: [u32; 10]) -> [u32; 10] {
    words.map(|w| {
        if f32::from_bits(w).is_nan() {
            f32::NAN.to_bits()
        } else {
            w
        }
    })
}

fn check_root_doors<G: Game<Args = ()>>(_seed: Option<HierFault>) -> Result<(), String> {
    let rows = reference_rows();
    let cases = cases();
    assert_eq!(cases.len(), rows.len());
    for ((name, local), expected) in cases.into_iter().zip(rows) {
        let mut sim = sim::<G>();
        let e = sim.edit(|w| w.spawn((Transform(local), Node(0))));
        sim.step(1);
        #[cfg(debug_assertions)]
        if let Some(seed) = _seed {
            sim.inject_hier(seed);
        }
        if local.admission_keeps_bits() {
            assert_eq!(one_nan(bits(local)), expected, "{name} bypassed admission");
        }
        for (door, value) in read_doors::<G>(&mut sim, e, true) {
            let got = one_nan(value.ok_or_else(|| format!("{name} absent at {door}"))?);
            if let Some(i) = (0..10).find(|&i| got[i] != expected[i]) {
                return Err(format!(
                    "{name} at {door} word {i}: {:08x} expected {:08x}",
                    got[i], expected[i]
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn every_root_door_admits_the_stored_reference_bits() {
    check_root_doors::<Wide>(None).unwrap();
    check_root_doors::<Narrow>(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_root_rows_are_refused() {
    assert!(check_root_doors::<Wide>(Some(HierFault::CopyAsGiven))
        .unwrap_err()
        .starts_with("the first rotation past the tolerance at Read::get word 3:"));
}

#[test]
fn pose_now_equals_the_admitted_root() {
    let mut differ = Vec::new();
    for (name, pose) in cases() {
        let mut sim = sim::<Wide>();
        let e = sim.edit(|w| w.spawn((Transform(pose), Node(0))));
        sim.step(1);
        let now = sim.edit(|w| w.pose_now(e).map(bits));
        let stepped = sim
            .world()
            .get::<WorldPose>(e)
            .map(|p| bits(p.0.admitted()));
        if now != stepped {
            differ.push(name);
        }
    }
    assert!(differ.is_empty(), "pose_now differs: {differ:?}");
}

/// A case's name and its bits with an identity parent and as a root.
type WithAndWithout = (String, [u32; 10], [u32; 10]);

fn with_and_without_a_parent() -> Vec<WithAndWithout> {
    let mut out = Vec::new();
    for (name, pose) in cases() {
        let mut sim = sim::<Wide>();
        let (child, root) = sim.edit(|w| {
            let parent = w.spawn((Transform(Pose::IDENTITY), Node(0)));
            let child = w.spawn((Transform(pose), Node(1)));
            let root = w.spawn((Transform(pose), Node(2)));
            w.set_parent(child, Some(parent)).unwrap();
            (child, root)
        });
        sim.step(1);
        let read = |e| bits(sim.world().require::<WorldPose>(e).0);
        out.push((name, read(child), read(root)));
    }
    out
}

#[test]
fn under_an_identity_parent_an_entity_reads_the_composition_as_before() {
    for ((name, parented, _), before) in with_and_without_a_parent()
        .into_iter()
        .zip(reference_rows())
    {
        assert_eq!(one_nan(parented), before, "{name}");
    }
}

#[test]
fn an_identity_parent_preserves_the_admitted_root() {
    for (name, child, raw) in with_and_without_a_parent() {
        assert_eq!(child, bits(pose_from_bits(raw).admitted()), "{name}");
    }
}

/// What the readers of change were told of one entity since a revision, and
/// whether presentation agrees with a full presentation.
#[derive(Debug, PartialEq)]
struct Told {
    pose: Option<[u32; 10]>,
    changed: usize,
    marked: usize,
    drawn: Option<[u32; 10]>,
    rerun: u64,
}

fn told(sim: &mut Sim, e: Entity, since: Revision) -> Told {
    let (pose, changed, marked) = {
        let w = sim.world();
        let pose = w.get::<WorldPose>(e).map(|p| bits(p.0));
        let changed = w.changed::<WorldPose>(since).filter(|x| *x == e).count();
        let marked = w
            .marked::<WorldPose>(since)
            .filter(|(i, _)| *i == e.index)
            .count();
        (pose, changed, marked)
    };
    let report = sim
        .present_all(&Settings::default())
        .unwrap_or_else(|stale| panic!("a stale look: {stale}"));
    let drawn = sim.looks().get::<Drawn>(e).map(|d| d.0);
    Told {
        pose,
        changed,
        marked,
        drawn,
        rerun: report.scopes_rerun,
    }
}

/// The world pose the step would give `e` now: its transform for a root, the
/// chain's composition for a child.
fn expected(sim: &mut Sim, e: Entity) -> Option<[u32; 10]> {
    sim.edit(|w| {
        let raw = w.get::<Transform>(e).map(|t| bits(t.0));
        match w.parent(e) {
            None => raw,
            Some(_) => w.pose_now(e).map(bits),
        }
    })
}

fn spread(sim: &mut Sim, filler: u32) {
    sim.edit(|w| {
        for i in 0..filler {
            w.spawn((Transform(Pose::IDENTITY), Node(100 + i)));
        }
    });
}

fn turned(x: f32, degrees: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, 1.0, -0.0),
        rotation: Quat::from_axis_angle(Vec3::Z, degrees.to_radians()),
        scale: Vec3::new(2.0, 2.0, 2.0),
    }
}

/// One transition, read at the tick it happens and at the tick after.
fn transition<G: Game<Args = ()>>(
    op: u32,
    filler: u32,
    _seed: Option<HierFault>,
) -> Result<(Told, Told), String> {
    let mut sim = sim::<G>();
    #[cfg(debug_assertions)]
    if let Some(fault) = _seed {
        sim.inject_hier(fault);
    }
    let p1 = sim.edit(|w| w.spawn((Transform(turned(10.0, 30.0)), Node(1))));
    spread(&mut sim, filler);
    let p2 = sim.edit(|w| w.spawn((Transform(turned(-4.0, 75.0)), Node(2))));
    spread(&mut sim, filler);
    let local = Pose {
        rotation: Quat {
            x: 0.0,
            y: 0.0,
            z: 0.6,
            w: 0.81,
        },
        ..turned(1.0, 0.0)
    };
    let c = sim.edit(|w| match op {
        GIVE => w.spawn(Node(3)),
        _ => w.spawn((Transform(local), Node(3))),
    });
    if matches!(op, ORPHAN | DESTROY | GIVE | TAKE) {
        sim.edit(|w| w.set_parent(c, Some(p1)).unwrap());
    }
    sim.step(1);
    sim.present(&Settings::default());
    match op {
        DESTROY => plan(&mut sim, op, p1, None, None, Pose::IDENTITY),
        _ => plan(&mut sim, op, c, Some(p1), Some(p2), local),
    }
    let since = sim.world().revision();
    sim.step(1);
    let first = told(&mut sim, c, since);
    let want = expected(&mut sim, c);
    if first.pose != want {
        return Err(format!(
            "the tick it happens: {first:?}, the step gives {want:x?}"
        ));
    }
    if first.drawn != first.pose {
        return Err(format!("the tick it happens: drawn {first:?}"));
    }
    let since = sim.world().revision();
    sim.step(1);
    let second = told(&mut sim, c, since);
    if second.pose != first.pose || second.drawn != first.drawn {
        return Err(format!("the tick after moved: {first:?} then {second:?}"));
    }
    Ok((first, second))
}

/// The transitions, each with how often it is reported at the tick it happens
/// by `changed` and by `marked`.
const TRANSITIONS: [(&str, u32, usize, usize); 7] = [
    ("gains a parent", ADOPT, 1, 1),
    ("loses its parent", ORPHAN, 1, 1),
    ("its parent is destroyed", DESTROY, 0, 1),
    ("reparented twice in one tick", TWICE, 1, 1),
    ("a parent given and taken in one tick", BACK_AND_FORTH, 0, 0),
    ("gains a transform after its parent", GIVE, 1, 1),
    ("loses its transform while parented", TAKE, 0, 1),
];

/// Each transition reports the entity once at the tick it happens, and not at
/// the tick after; presentation agrees with a full presentation at both.
fn transitions<G: Game<Args = ()>>(filler: u32, seed: Option<HierFault>) -> Result<(), String> {
    for (name, op, changed, marked) in TRANSITIONS {
        let (first, second) =
            transition::<G>(op, filler, seed).map_err(|e| format!("{name}: {e}"))?;
        println!("{name}: {first:?} / {second:?}");
        if (first.changed, first.marked) != (changed, marked) {
            return Err(format!(
                "{name}: reported at the tick it happens: {first:?}"
            ));
        }
        if (second.changed, second.marked) != (0, 0) {
            return Err(format!("{name}: reported at the tick after: {second:?}"));
        }
    }
    Ok(())
}

#[test]
fn each_transition_is_reported_once_and_drawn_as_it_is() {
    transitions::<Wide>(0, None).unwrap();
}

#[test]
fn each_transition_across_pages_is_reported_once_and_drawn_as_it_is() {
    transitions::<Narrow>(70, None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reparent_left_unmarked_is_refused() {
    let found = transitions::<Wide>(0, Some(HierFault::ReparentUnmarked)).unwrap_err();
    assert!(
        found.starts_with("gains a parent: the tick it happens"),
        "{found}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_world_pose_that_outlives_its_transform_is_refused() {
    let found = transitions::<Narrow>(70, Some(HierFault::PoseOutlivesTransform)).unwrap_err();
    assert!(
        found.starts_with("loses its transform while parented"),
        "{found}"
    );
}

/// A root with a child; the tick writes the root's transform, then reads both
/// world poses and `pose_now`.
fn moved_in_the_tick() -> (Sim, Entity, Entity, Pose, [Pose; 2], Seen, Revision) {
    let mut sim = sim::<Wide>();
    let (root, child) = sim.edit(|w| {
        let root = w.spawn((Transform(turned(1.0, 10.0)), Node(0)));
        let child = w.spawn((Transform(turned(2.0, 20.0)), Node(1)));
        w.set_parent(child, Some(root)).unwrap();
        (root, child)
    });
    sim.step(1);
    sim.present(&Settings::default());
    let before = [root, child].map(|e| sim.world().require::<WorldPose>(e).0);
    let to = turned(5.0, 40.0);
    plan(&mut sim, MOVE_AND_READ, root, Some(child), None, to);
    let since = sim.world().revision();
    sim.step(1);
    let seen = *sim.world().resource::<Seen>();
    (sim, root, child, to, before, seen, since)
}

/// Evidence: in the tick, a root's world pose is live the moment its transform
/// is written, its child's stays the last step's, and `pose_now` gives both as
/// the step will. After the tick every reader sees both once.
#[test]
fn a_transform_written_in_the_tick_is_seen_through_the_world_pose_at_once() {
    let (mut sim, root, child, to, [_, child_before], seen, since) = moved_in_the_tick();
    assert_eq!(bits(seen.root), bits(to), "the root's world pose is live");
    assert_eq!(bits(seen.child), bits(child_before), "its child's is not");
    assert_eq!(bits(seen.root_now), bits(composed(to)));
    let child_after = sim.world().require::<WorldPose>(child).0;
    assert_eq!(bits(seen.child_now), bits(child_after));
    assert_eq!(bits(sim.world().require::<WorldPose>(root).0), bits(to));
    let w = sim.world();
    let changed: Vec<Entity> = w.changed::<WorldPose>(since).collect();
    assert_eq!(changed, vec![root, child], "each reported once");
    let report = sim.present_all(&Settings::default()).unwrap();
    assert_eq!(report.scopes_rerun, 2);
    assert_eq!(sim.looks().get::<Drawn>(root).map(|d| d.0), Some(bits(to)));
}

#[test]
#[ignore = "finding: mid-tick, a root's world pose is live while its child's is the last step's"]
fn finding_a_tick_reads_one_generation_of_world_poses() {
    let (_, _, _, _, [root_before, child_before], seen, _) = moved_in_the_tick();
    let last = bits(seen.root) == bits(root_before) && bits(seen.child) == bits(child_before);
    let next = bits(seen.root) == bits(seen.root_now) && bits(seen.child) == bits(seen.child_now);
    assert!(
        last || next,
        "the tick read the root {:?} (last step {root_before:?}, now {:?}) and the child {:?} \
         (last step {child_before:?}, now {:?})",
        seen.root,
        seen.root_now,
        seen.child,
        seen.child_now
    );
}

/// A development watch on a root's world pose records the write to its
/// transform, at the line that wrote it.
#[cfg(debug_assertions)]
#[test]
fn a_watch_on_a_root_world_pose_records_the_transform_write() {
    let mut sim = sim::<Wide>();
    let root = sim.edit(|w| w.spawn((Transform(turned(1.0, 10.0)), Node(0))));
    sim.step(1);
    let id = sim.watch::<WorldPose>(root);
    sim.edit(|w| w.require_mut::<Transform>(root).0 = turned(3.0, 10.0));
    sim.step(1);
    let changes = sim.watched(&id);
    println!("{changes:?}");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert!(changes[0].at.file().ends_with("fallback_contract.rs"));
}

/// Runs a closure in an edit of a fresh world of three roots, the middle one a
/// parent of a fourth, and returns its panic's message. A panic out of an edit
/// poisons the simulation, so each runs on its own.
fn refusal(write: impl FnOnce(&mut World, [Entity; 4])) -> Option<String> {
    let mut sim = sim::<Wide>();
    let all = sim.edit(|w| {
        let a = w.spawn((Transform(turned(1.0, 0.0)), Node(0)));
        let b = w.spawn((Transform(turned(2.0, 0.0)), Node(1)));
        let c = w.spawn((Transform(turned(3.0, 0.0)), Node(2)));
        let d = w.spawn((Transform(turned(4.0, 0.0)), Node(3)));
        w.set_parent(d, Some(b)).unwrap();
        [a, b, c, d]
    });
    sim.step(1);
    let caught = catch_unwind(AssertUnwindSafe(|| sim.edit(|w| write(w, all))));
    caught.err().map(|panic| {
        panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

/// Evidence: each way a game reads world poses while it writes transforms, and
/// what this tree does with it. Each of these ran with two columns before.
#[test]
fn reading_world_poses_while_writing_transforms_is_refused() {
    let one = refusal(|w, _| {
        w.query::<(&WorldPose, &mut Transform)>()
            .for_each(|(pose, mut t)| t.0.translation = pose.0.translation + Vec3::X);
    });
    let other = refusal(|w, [a, b, ..]| {
        w.query::<&mut Transform>().for_each_entity(|e, mut t| {
            if e == a {
                t.0.translation = w.require::<WorldPose>(b).0.translation;
            }
        });
    });
    let filtered = refusal(|w, _| {
        w.query::<&mut Transform>()
            .with::<WorldPose>()
            .for_each(|mut t| t.0.translation.x += 1.0);
    });
    let held = refusal(|w, [a, ..]| {
        let pose = w.require::<WorldPose>(a);
        w.require_mut::<Transform>(a).0.translation = pose.0.translation;
    });
    let reading = refusal(|w, [a, b, ..]| {
        w.query::<(&Node, &WorldPose)>().for_each_entity(|e, _| {
            if e == a {
                w.require_mut::<Transform>(b).0.translation.x += 1.0;
            }
        });
    });
    // A child's world pose is its own row, but the hold is on its transform too.
    let child = refusal(|w, [_, _, c, d]| {
        w.query::<&mut Transform>().for_each_entity(|e, mut t| {
            if e == c {
                t.0.translation = w.require::<WorldPose>(d).0.translation;
            }
        });
    });
    for (what, found) in [
        ("one query", &one),
        ("a read in a writing loop", &other),
        ("a with filter", &filtered),
        ("a held read", &held),
        ("a write in a reading loop", &reading),
        ("a child's world pose in a writing loop", &child),
    ] {
        println!("{what}: {found:?}");
        assert!(
            found.as_deref().is_some_and(|m| m.contains("`Transform`")),
            "{what}: {found:?}"
        );
    }
    // What still runs: a world pose read before the loop that writes.
    let before = refusal(|w, [a, b, ..]| {
        let at = w.require::<WorldPose>(b).0.translation;
        w.query::<&mut Transform>().for_each_entity(|e, mut t| {
            if e == a {
                t.0.translation = at;
            }
        });
    });
    assert_eq!(before, None);
}

/// The refusal a game meets names the world pose it read, and a fix that
/// applies to one query: neither "end the first" nor a `without` filter can
/// separate a query from itself.
#[test]
#[ignore = "finding: the refusal of a query reading `WorldPose` and writing `Transform` names neither `WorldPose` nor a fix that applies"]
fn finding_the_refusal_names_the_world_pose_and_a_fix_that_applies() {
    let found = refusal(|w, _| {
        w.query::<(&WorldPose, &mut Transform)>()
            .for_each(|(pose, mut t)| t.0.translation = pose.0.translation);
    })
    .unwrap();
    assert!(found.contains("WorldPose"), "{found}");
    assert!(!found.contains("end the first"), "{found}");
}

/// A world of roots and children with every kind of rotation, saved, restored
/// and rolled back, read entity by entity by every door.
fn mixed(sim: &mut Sim) -> Vec<Entity> {
    sim.edit(|w| {
        let mut all = Vec::new();
        for (i, (_, pose)) in cases().into_iter().enumerate().take(11) {
            let e = w.spawn((Transform(pose), Node(i as u32)));
            if i % 3 == 2 {
                w.set_parent(e, Some(all[i - 1])).unwrap();
            }
            all.push(e);
        }
        all
    })
}

fn every_door(sim: &mut Sim, all: &[Entity]) -> Vec<Doors> {
    all.iter().map(|e| doors::<Wide>(sim, *e)).collect()
}

#[test]
fn a_saved_restored_and_rolled_back_world_reads_as_the_world_that_never_saved() {
    let mut sim = sim::<Wide>();
    let all = mixed(&mut sim);
    sim.step(2);
    let mut kept = Sim::load::<Wide>(&sim.save()).unwrap();
    assert_eq!(every_door(&mut kept, &all), every_door(&mut sim, &all));
    assert_eq!(kept.hash(), sim.hash());
    // A restore over a tick that reparented a root and orphaned a child.
    sim.hold_confirmation();
    let checkpoint = sim.checkpoint();
    let before = every_door(&mut sim, &all);
    sim.edit(|w| {
        w.set_parent(all[0], Some(all[1])).unwrap();
        w.set_parent(all[2], None).unwrap();
        w.require_mut::<Transform>(all[3]).0 = Pose::IDENTITY;
    });
    sim.step(1);
    sim.restore(&checkpoint).unwrap();
    assert_eq!(every_door(&mut sim, &all), before);
    // A rollback of a tick that reparented: restore, then the same tick again.
    let mut twin = Sim::load::<Wide>(&sim.save()).unwrap();
    plan(&mut sim, ADOPT, all[4], Some(all[0]), None, Pose::IDENTITY);
    sim.step(1);
    sim.restore(&checkpoint).unwrap();
    plan(&mut sim, ADOPT, all[4], Some(all[0]), None, Pose::IDENTITY);
    sim.step(1);
    plan(&mut twin, ADOPT, all[4], Some(all[0]), None, Pose::IDENTITY);
    twin.step(1);
    assert_eq!(every_door(&mut sim, &all), every_door(&mut twin, &all));
    assert_eq!(sim.hash(), twin.hash());
}

/// A save written on the tree before the fallback, of this file's game with a
/// root of each kind of rotation and a child, loads here and reads its world
/// poses as this tree derives them.
#[test]
fn a_save_from_before_the_fallback_loads_and_reads_as_this_tree_derives() {
    let text = include_str!("fixtures/fallback-contract-before.save.hex");
    let digits: String = text.split_whitespace().collect();
    let bytes: Vec<u8> = (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect();
    let mut loaded = Sim::load::<Wide>(&bytes).unwrap();
    let mut fresh = sim::<Wide>();
    let all = mixed(&mut fresh);
    fresh.step(2);
    assert_eq!(loaded.hash(), fresh.hash(), "the same world, hashed");
    assert_eq!(every_door(&mut loaded, &all), every_door(&mut fresh, &all));
}

/// What one timed world holds: which entity its tick moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Mover(pub Option<Entity>);

mod timed {
    use super::*;
    components! { resources: [Mover] }

    /// A world that moves at most one entity a tick.
    pub struct Timed;
    impl Game for Timed {
        type Args = ();
        fn registration() -> Registration {
            Registration::new().list(super::list()).list(list())
        }
        fn setup(w: &mut World, _: &()) {
            w.insert_resource(Mover(None));
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            if let Some(e) = w.resource::<Mover>().0 {
                w.require_mut::<Transform>(e).0.translation.x += 1.0;
            }
        }
    }
}

/// `n` entities: every one a root, every one but the first a child of it, or
/// roots and children alternating row by row, or trees of ten.
fn timed_world(n: u32, shape: &str) -> (Sim, Vec<Entity>) {
    let mut sim = Sim::new::<timed::Timed>((), 1, Identity::default()).unwrap();
    let all = sim.edit(|w| {
        let mut all: Vec<Entity> = Vec::new();
        for i in 0..n {
            let e = w.spawn((Transform(turned(i as f32, i as f32)), Node(i)));
            let parent = match shape {
                "roots" => None,
                "parented" => (i > 0).then_some(0),
                "alternating" => (i % 2 == 1).then(|| i - 1),
                _ => (i % 10 != 0).then_some(i - i % 10),
            };
            if let Some(p) = parent {
                w.set_parent(e, Some(all[p as usize])).unwrap();
            }
            all.push(e);
        }
        all
    });
    sim.step(2);
    (sim, all)
}

/// The median of `runs` timings of `f`, in nanoseconds.
fn median(runs: usize, mut f: impl FnMut()) -> u128 {
    let mut times: Vec<u128> = (0..runs)
        .map(|_| {
            let start = std::time::Instant::now();
            f();
            start.elapsed().as_nanos()
        })
        .collect();
    times.sort_unstable();
    times[runs / 2]
}

/// Times the cells the fallback changes, at 64,000 entities, and prints one
/// line a cell, in nanoseconds: an idle tick and a tick that moves one entity
/// (each the median of samples of a hundred ticks), over roots and over trees
/// of ten; and a query of every world pose over roots only, children
/// only, and the two alternating row by row. It asserts nothing.
#[test]
#[ignore = "times the fallback's cells; run by hand in a release build"]
fn time_the_fallback_cells() {
    let n = 64_000;
    for shape in ["roots", "trees"] {
        let (mut sim, all) = timed_world(n, shape);
        let idle = median(101, || sim.step(100)) / 100;
        let mover = all[n as usize / 2 + 1];
        sim.edit(|w| w.resource_mut::<Mover>().0 = Some(mover));
        sim.step(2);
        let one = median(101, || sim.step(100)) / 100;
        println!("cell idle-{shape} {idle}");
        println!("cell one-{shape} {one}");
    }
    for shape in ["roots", "parented", "alternating"] {
        let (sim, _) = timed_world(n, shape);
        let mut sum = 0.0f32;
        let query = median(51, || {
            sim.world()
                .query::<&WorldPose>()
                .for_each(|p| sum += p.0.translation.x);
        });
        println!("cell query-{shape} {query} {sum}");
    }
}

#[test]
fn a_stored_child_is_composed_exactly_once() {
    let q = Quat {
        w: 1.000004,
        ..Quat::default()
    };
    let pose = Pose {
        rotation: q,
        ..Pose::IDENTITY
    };
    let mut sim = sim::<Wide>();
    let child = sim.edit(|w| {
        let parent = w.spawn(Transform(pose));
        let child = w.spawn(Transform(pose));
        w.set_parent(child, Some(parent)).unwrap();
        child
    });
    let read = sim.world();
    let row = read.require::<WorldPose>(child);
    let stored = bits(row.0);
    assert_ne!(stored, bits(row.0.admitted()));
    assert_eq!(stored, bits(read.admit_world_pose(child, &row)));
}
