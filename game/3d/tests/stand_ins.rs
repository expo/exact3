//! A model look's stand-in: the solid a game gives is drawn while the model's
//! group has not arrived and the model after, at every frame, decided where
//! readiness is known; one with no stand-in draws the placeholder as it did.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_3d::{Material, ModelAssets, ModelLook, Shape, ShapeId, Solid, Solids};
use exact_game_3d::{MaterialId, SolidsFault, Spot, Sun};
use exact_game_asset::Shelf;
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::{LookReport, Renderer};

use crate::device;
use crate::model_scene;
use model_scene::{baked, frame, model, Baked};

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Plan {
    pub count: u32,
    pub stand: bool,
    /// The intensity of a spot on each owner; none at zero.
    pub spot: f32,
    /// How far along the three models each owner's is.
    pub shift: u32,
}
components! { resources: [Plan] }

/// Owners of three models in a grid, each rising a little a tick, each with a
/// small white cube as its stand-in and a spot when the plan says.
struct Garden;
impl Game for Garden {
    type Args = Plan;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, plan: &Plan) {
        w.insert_resource(*plan);
        for i in 0..plan.count {
            let at = Vec3::new((i % 3) as f32 * 1.3 - 1.8, (i / 3 % 2) as f32 - 0.9, 0.0);
            let depth = Vec3::new(0.0, 0.0, -((i / 6) as f32) * 0.5);
            w.spawn(Transform(Pose {
                translation: at + depth,
                ..Pose::IDENTITY
            }));
        }
    }
    fn tick(w: &mut World, _: &Input, _: &Plan) {
        w.query::<&mut Transform>()
            .for_each(|mut t| t.0.translation.y += 0.01);
    }
    fn present(w: &Read, p: &mut Present, s: &Settings) {
        let plan = *w.resource::<Plan>();
        p.global(|out| {
            out.instance("sun").look(Sun::new(-Vec3::Z, 1000.0));
        });
        p.each::<Transform>(w, |e, _, out| {
            let look = ModelLook::of(model((e.index + plan.shift) % 3));
            out.look(match plan.stand {
                true => look.stand_in(Solid::new(ShapeId(0), MaterialId(0))),
                false => look,
            });
            if plan.spot > 0.0 {
                out.look(Spot::new([1.0; 3], plan.spot, 3.0, 0.3, 0.7));
            }
        });
        let _ = s;
    }
    fn view(r: &Read, v: &mut ViewTick) {
        model_scene::Scene::view(r, v);
    }
}

/// A renderer drawing the three models from `b`'s catalogue, none arrived, its
/// producer given a small cube and a white material for stand-ins, and lamps
/// when asked.
fn renderer(b: &Baked, faults: &[SolidsFault]) -> (Renderer, ModelAssets) {
    lit_renderer(b, faults, false)
}

fn lit_renderer(b: &Baked, faults: &[SolidsFault], lamps: bool) -> (Renderer, ModelAssets) {
    let assets = ModelAssets::new(Shelf::default(), &b.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.shape(Shape::cuboid(Vec3::splat(0.12)));
    solids.material(Material::new([1.0; 3]));
    solids.models(assets.clone());
    if lamps {
        solids.lamps();
    }
    for fault in faults {
        solids.inject(*fault);
    }
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    r.add(Post::builtins().lit());
    (r, assets)
}

fn lit_view() -> View {
    let size = Size {
        width: 96.0,
        height: 64.0,
    };
    View::new(ViewId(0), size, 1.0).lit()
}

/// Gives a group every record it asks for.
fn given(arrival: &mut exact_game_3d::ModelArrival, b: &Baked) {
    loop {
        let Some(digest) = arrival.wanted().next() else {
            break;
        };
        let bytes = b.records.iter().find(|r| r.0 == digest).unwrap().1.clone();
        arrival.record(digest, bytes).unwrap();
    }
}

/// What the report says is drawn for an owner: its stand-in, its model's
/// parts or its placeholder (the parts' records of a model not arrived), and
/// its spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Drawn {
    StandIn,
    Model,
    Lamp,
}

fn kinds(report: &LookReport, owner: u32) -> Vec<Drawn> {
    let mut kinds: Vec<_> = report
        .seen
        .iter()
        .filter(|s| {
            s.owner
                == Owner::Entity(Entity {
                    index: owner,
                    generation: 0,
                })
        })
        .map(|s| match s.record.sort >> 56 {
            127 => Drawn::Lamp,
            class if class & 128 != 0 => Drawn::StandIn,
            _ => Drawn::Model,
        })
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

/// The pixels of a picture that are the stand-in's white, a model's colour,
/// and the placeholder's magenta.
fn colours(picture: &[u8]) -> [usize; 3] {
    let mut counts = [0; 3];
    for p in picture.chunks_exact(4) {
        let (low, high) = (p[..3].iter().min().unwrap(), p[..3].iter().max().unwrap());
        let [r, g, b] = [p[0], p[1], p[2]].map(u16::from);
        if r > 30 && r.abs_diff(b) * 8 < r && g * 8 < r * 7 {
            counts[2] += 1;
        } else if *low > 40 && u16::from(high - low) * 4 < u16::from(*high) {
            counts[0] += 1;
        } else if *high > 40 {
            counts[1] += 1;
        }
    }
    counts
}

/// What each frame shows, by its pixels: the stand-in's white until the group
/// has arrived (or with none the placeholder's magenta), and then the models.
fn shown(stand: bool, frames: &[exact_gpu_device::Frame], ready: &[bool]) -> Result<(), String> {
    let mut gpu = device::device().expect("the stand-in check needs an adapter");
    let pictures = device::draw(&mut gpu, frames);
    for (n, (picture, arrived)) in pictures.iter().zip(ready).enumerate() {
        let [white, coloured, magenta] = colours(picture);
        let shown = (white > 20, coloured > 20, magenta > 20);
        let want = match (stand, *arrived) {
            (_, true) => (false, true, false),
            (true, false) => (true, false, false),
            (false, false) => (false, false, true),
        };
        if shown != want {
            return Err(format!(
                "frame {n}, arrived {arrived}: white {white}, coloured {coloured}, magenta {magenta}"
            ));
        }
    }
    Ok(())
}

/// Six owners drawn a frame a tick while their group arrives over several
/// frames, from the third, a step a frame: what the report says of each owner
/// and what the frame shows must be its stand-in (or, with none, the
/// placeholder) until the group has arrived and the model from that frame.
fn across_arrival(stand: bool, faults: &[SolidsFault]) -> Result<(), String> {
    let b = baked(3);
    let (mut r, assets) = renderer(&b, faults);
    let plan = Plan {
        count: 6,
        stand,
        ..Plan::default()
    };
    let mut sim = Sim::new::<Garden>(plan, 1, Identity::default()).unwrap();
    let mut view = lit_view();
    let mut arrival = None;
    let (mut frames, mut ready) = (Vec::new(), Vec::new());
    for n in 0..12 {
        if n == 2 {
            let mut group = assets.group("start", 65_536).unwrap();
            given(&mut group, &b);
            arrival = Some(group);
        }
        if let Some(group) = &mut arrival {
            if group.step(&mut r).unwrap() {
                arrival = None;
            }
        }
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let arrived = assets.ready(model(0));
        let report = r.report(&sim, &view, 1.0);
        for owner in 0..6 {
            let want = match (stand && !arrived, arrived) {
                (true, _) => Drawn::StandIn,
                _ => Drawn::Model,
            };
            let kinds = kinds(&report, owner);
            if kinds != [want] {
                return Err(format!(
                    "frame {n}: the report draws {kinds:?} for owner {owner}, arrived {arrived}"
                ));
            }
        }
        frames.push(frame(&sim, &view, &mut r, n == 0));
        ready.push(arrived);
    }
    if !ready[2] && ready[11] {
        return shown(stand, &frames, &ready);
    }
    Err(format!("the group arrived at no frame between: {ready:?}"))
}

#[test]
fn a_stand_in_is_drawn_until_its_model_arrives_and_the_model_from_that_frame() {
    across_arrival(true, &[]).unwrap();
}

#[test]
fn with_no_stand_in_the_placeholder_is_drawn_until_arrival() {
    across_arrival(false, &[]).unwrap();
}

fn refused(stand: bool, fault: SolidsFault, reads: &str) {
    let refused = across_arrival(stand, &[fault]);
    if cfg!(debug_assertions) {
        let refused = refused.unwrap_err();
        assert!(refused.contains(reads), "{refused}");
    }
}

#[test]
fn seeded_stand_in_kept_after_arrival_is_refused() {
    refused(true, SolidsFault::StandInKept, "[StandIn, Model]");
}

#[test]
fn seeded_placeholder_under_a_stand_in_is_refused() {
    refused(
        true,
        SolidsFault::PlaceholderUnderStandIn,
        "arrived false: white",
    );
}

#[test]
fn seeded_parts_of_a_stood_owner_undrawn_is_refused() {
    refused(
        true,
        SolidsFault::StoodUndrawn,
        "arrived true: white 0, coloured 0",
    );
}

#[test]
fn seeded_stand_in_unreported_is_refused() {
    refused(true, SolidsFault::StandInUnreported, "draws [] for owner");
}

/// Six owners of a waiting model, each with a stand-in or none and a spot,
/// a frame a tick through a change to the spot, one to the look, the spot's
/// removal and return, and the model's arrival: the report draws each owner's
/// spot while it has one beside its stand-in (or placeholder) or its model,
/// and the frame shows them.
fn spotted(stand: bool, faults: &[SolidsFault]) -> Result<(), String> {
    let b = baked(3);
    let (mut r, assets) = lit_renderer(&b, faults, true);
    let plan = Plan {
        count: 6,
        stand,
        ..Plan::default()
    };
    let mut sim = Sim::new::<Garden>(plan, 1, Identity::default()).unwrap();
    let mut view = lit_view();
    let (mut frames, mut ready) = (Vec::new(), Vec::new());
    let plans = [
        (1.0, 0),
        (2.0, 0),
        (2.0, 1),
        (0.0, 1),
        (1.0, 1),
        (1.0, 1),
        (2.0, 1),
    ];
    for (n, (spot, shift)) in plans.into_iter().enumerate() {
        if n == 5 {
            arrive(&assets, &mut r, &b);
        }
        sim.edit(|w| {
            let mut plan = w.resource_mut::<Plan>();
            (plan.spot, plan.shift) = (spot, shift);
        });
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let arrived = assets.ready(model(0));
        let report = r.report(&sim, &view, 1.0);
        let mut want = vec![[Drawn::Model, Drawn::StandIn][usize::from(stand && !arrived)]];
        want.extend((spot > 0.0).then_some(Drawn::Lamp));
        want.sort();
        for owner in 0..6 {
            let kinds = kinds(&report, owner);
            if kinds != want {
                return Err(format!(
                    "frame {n}, spot {spot}, arrived {arrived}: the report draws {kinds:?} for owner {owner}"
                ));
            }
        }
        frames.push(frame(&sim, &view, &mut r, n == 0));
        ready.push(arrived);
    }
    shown(stand, &frames, &ready)
}

#[test]
fn a_spot_is_drawn_beside_a_stand_in_through_its_changes_and_the_arrival() {
    spotted(true, &[]).unwrap();
}

#[test]
fn a_spot_is_drawn_beside_a_model_with_no_stand_in() {
    spotted(false, &[]).unwrap();
}

#[test]
fn the_parts_an_owner_has_are_distinct_and_past_a_models() {
    let parts = exact_game_3d::RESERVED_PARTS;
    for (i, part) in parts.iter().enumerate() {
        assert!(!parts[..i].contains(part), "part {part} twice in {parts:?}");
        assert!(*part == 0 || *part > exact_game_3d::MODEL_PARTS, "{part}");
    }
}

#[test]
fn seeded_stand_in_on_the_spot_is_refused() {
    for stand in [true, false] {
        let refused = spotted(stand, &[SolidsFault::StandInOnSpot]);
        if cfg!(debug_assertions) {
            let refused = refused.unwrap_err();
            assert!(refused.starts_with("frame 0"), "{refused}");
        }
    }
}

/// Arrives every group at once.
fn arrive(assets: &ModelAssets, r: &mut Renderer, b: &Baked) {
    let mut group = assets.group("start", 1 << 20).unwrap();
    given(&mut group, b);
    while !group.step(r).unwrap() {}
}

/// What the report draws: each owner's records' kind, rectangle and tint.
fn drawn(report: &LookReport) -> Vec<(String, Drawn, [u32; 4], [u8; 4])> {
    let mut drawn: Vec<_> = report
        .seen
        .iter()
        .map(|s| {
            let kind = [Drawn::Model, Drawn::StandIn][(s.record.sort >> 63) as usize];
            let rect = s.placed.rect.map(f32::to_bits);
            (format!("{:?}", s.owner), kind, rect, s.placed.tint)
        })
        .collect();
    drawn.sort();
    drawn
}

/// A run whose group arrives at its fourth tick, then restored to its second,
/// rolled forward again and loaded at its fifth, against a run whose group
/// arrived before its first frame: each draws what that run draws at the same
/// tick, and both runs hash and save alike.
fn across_restarts(faults: &[SolidsFault]) -> Result<(), String> {
    let b = baked(3);
    let plan = Plan {
        count: 6,
        stand: true,
        ..Plan::default()
    };
    let (mut early, assets) = renderer(&b, &[]);
    arrive(&assets, &mut early, &b);
    let mut sim = Sim::new::<Garden>(plan, 1, Identity::default()).unwrap();
    let mut view = lit_view();
    let mut want = vec![(0, vec![])];
    for _ in 1..=8 {
        early.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        let report = early.report(&sim, &view, 1.0);
        want.push((sim.hash(), drawn(&report)));
    }
    let (mut r, assets) = renderer(&b, faults);
    let mut sim = Sim::new::<Garden>(plan, 1, Identity::default()).unwrap();
    sim.hold_confirmation();
    let mut view = lit_view();
    let (mut second, mut fifth) = (None, None);
    let check = |sim: &Sim, r: &Renderer, view: &View, what: &str| {
        let tick = sim.tick().0 as usize;
        let read = (sim.hash(), drawn(&r.report(sim, view, 1.0)));
        match read == want[tick] {
            true => Ok(()),
            false => Err(format!("{what} at tick {tick} draws {:?}", read.1)),
        }
    };
    for tick in 1..=8 {
        if tick == 4 {
            arrive(&assets, &mut r, &b);
        }
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        if tick >= 4 {
            check(&sim, &r, &view, "the continuous run")?;
        }
        if tick == 2 {
            second = Some(sim.checkpoint());
        }
        if tick == 5 {
            fifth = Some(sim.save());
        }
    }
    sim.restore(second.as_ref().unwrap()).unwrap();
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    check(&sim, &r, &view, "a restore")?;
    for _ in 3..=8 {
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        check(&sim, &r, &view, "a rollback")?;
    }
    let mut loaded = Sim::load::<Garden>(fifth.as_ref().unwrap()).unwrap();
    r.advance(&mut loaded, &mut [&mut view], 0, &Settings::default());
    check(&loaded, &r, &view, "a load")
}

#[test]
fn a_restore_a_load_and_a_rollback_across_arrival_draw_what_a_continuous_run_draws() {
    across_restarts(&[]).unwrap();
}

#[test]
fn seeded_stand_in_kept_across_a_restart_is_refused() {
    let refused = across_restarts(&[SolidsFault::StandInKept]);
    if cfg!(debug_assertions) {
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("the continuous run at tick 4"),
            "{refused}"
        );
    }
}

/// What a steady frame of `count` owners does before its group has arrived
/// and after: the batches the models gave its passes, the draws the frame
/// issues, the owners the producer visited and the records it wrote.
fn steady(count: u32, faults: &[SolidsFault]) -> [[u64; 4]; 2] {
    let b = baked(3);
    let (mut r, assets) = renderer(&b, faults);
    let plan = Plan {
        count,
        stand: true,
        ..Plan::default()
    };
    let mut sim = Sim::new::<Garden>(plan, 1, Identity::default()).unwrap();
    let mut view = lit_view();
    let mut frame = |r: &mut Renderer, sim: &mut Sim, ticks| {
        let (work, records) = (assets.work(), r.counters().records_written);
        r.advance(sim, &mut [&mut view], ticks, &Settings::default());
        let frame = model_scene::frame(sim, &view, r, false);
        let draws = frame.commands.iter().filter(|c| {
            use exact_gpu_device::Command::{Draw, DrawIndexed};
            matches!(c, Draw(..) | DrawIndexed(..))
        });
        let done = assets.work();
        [
            done[0] - work[0],
            draws.count() as u64,
            done[1] - work[1],
            r.counters().records_written - records,
        ]
    };
    frame(&mut r, &mut sim, 1);
    let waiting = frame(&mut r, &mut sim, 0);
    arrive(&assets, &mut r, &b);
    frame(&mut r, &mut sim, 0);
    [waiting, frame(&mut r, &mut sim, 0)]
}

/// A steady frame gives a batch only where an owner draws: before arrival
/// the one stand-in batch of each of the three models, and after it one of
/// each part of each in the class its owners stood in. The frame issues at
/// least a draw a batch beside those of a frame of no owner (one before
/// arrival, a stand-in's records in one chunk), and it visits no owner and
/// writes no record, at 6 and 48 owners.
fn steady_law(faults: &[SolidsFault]) -> Result<(), String> {
    let b = baked(3);
    let c = exact_game_asset::Catalogue::read(&b.catalogue).unwrap();
    let parts: u64 = (0..c.len())
        .filter_map(|i| c.entry(i))
        .filter_map(|e| match (e.kind, e.cells) {
            (exact_game_asset::Kind::Model, exact_game_asset::Cells::Grid([parts, _])) => {
                Some(u64::from(parts))
            }
            _ => None,
        })
        .sum();
    let none = steady(0, faults);
    for count in [6, 48] {
        let read = steady(count, faults);
        for (n, want) in [3, parts].into_iter().enumerate() {
            let [given, draws, visits, written] = read[n];
            let drew = draws - none[n][1];
            if cfg!(debug_assertions) && (given != want || visits != 0)
                || drew < want
                || n == 0 && drew != want
                || written != 0
            {
                return Err(format!(
                    "{count} owners, {}: {given} batches of {want}, {draws} draws, {visits} owners visited, {written} records",
                    ["before arrival", "after"][n]
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn a_steady_frame_gives_a_batch_only_where_an_owner_draws() {
    steady_law(&[]).unwrap();
}

#[test]
fn seeded_stand_ins_drawn_after_arrival_are_refused() {
    let refused = steady_law(&[SolidsFault::StandInKept]);
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().contains("after: "));
    }
}

#[test]
fn seeded_empty_batches_are_refused() {
    let refused = steady_law(&[SolidsFault::EmptyBatches]);
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().contains("batches of"));
    }
}

/// The FNV-1a digest of the encoded frames after the first of six owners with
/// no stand-in across their group's arrival, and of the scene's frame after one
/// owner's base and emission are overridden: what a model look with neither a
/// stand-in nor a metal override writes.
fn written(faults: &[SolidsFault]) -> u64 {
    let b = baked(3);
    let (mut r, assets) = renderer(&b, faults);
    let plan = Plan {
        count: 6,
        ..Plan::default()
    };
    let mut sim = Sim::new::<Garden>(plan, 1, Identity::default()).unwrap();
    let mut view = lit_view();
    let mut frames = Vec::new();
    for n in 0..8 {
        if n == 3 {
            arrive(&assets, &mut r, &b);
        }
        r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
        frames.push(frame(&sim, &view, &mut r, n == 0));
    }
    frames.push(model_scene::frames().remove(1));
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in frames[1..].iter().flat_map(exact_gpu_device::encode) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    }
    hash
}

/// The encoded frames for a model look with neither a stand-in nor a metal override.
const WRITTEN: u64 = 0xfd8e_fc4d_6058_7ab0;

#[test]
fn a_look_with_no_stand_in_and_no_metal_writes_what_it_wrote() {
    assert_eq!(written(&[]), WRITTEN);
}

#[test]
fn seeded_placeholder_not_drawn_without_a_stand_in_is_refused() {
    if cfg!(debug_assertions) {
        assert_ne!(written(&[SolidsFault::StoodWithoutStandIn]), WRITTEN);
    }
}
