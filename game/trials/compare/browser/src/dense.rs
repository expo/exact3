//! Counts the same scene's derivation, ordering and mirror copies before timing it.
use super::*;
use exact_game_2d::Order;
use exact_game_core::{HierFault, Sim};
use exact_game_render_core::RenderFault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seed {
    None,
    Rows,
    AllPoseFields,
    Scan,
    Copy,
}

struct Ordered;
impl Game for Ordered {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Spin>(w, |_, _, out| {
            out.look(Sprite::cell(0, Vec2::ONE).order(Order::Y));
        });
    }
}

#[derive(Debug)]
struct Reading {
    floors: u64,
    propagated: u64,
    probed: u64,
    derived: u64,
    zero_rotations: u64,
    keys: u64,
    entries: u64,
    copies: u64,
    notifications: u64,
    logical: u64,
}

fn read(n: u32, sprites: bool, ordered: bool, motion: u32, seed: Seed) -> Reading {
    let args = Args {
        n,
        turning: Turning::All,
        sprites,
    };
    let mut sim = if ordered {
        Sim::new::<Ordered>(args, 7, Drawn::identity())
    } else {
        Sim::new::<Drawn>(args, 7, Drawn::identity())
    }
    .unwrap();
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    Drawn::producers(&mut renderer);
    renderer.advance(&mut sim, &mut [], 3, &Settings::default());
    if seed == Seed::Rows {
        sim.inject_hier(HierFault::SearchRoots);
    }
    if seed == Seed::AllPoseFields {
        renderer.inject(RenderFault::PoseOrderEveryMove);
    }
    if seed == Seed::Scan {
        sim.inject_hier(HierFault::ScanBeforeExit);
    }
    if seed == Seed::Copy {
        sim.inject_hier(HierFault::CopyParentless);
    }
    sim.reset_counters();
    let before = renderer.counters();
    if motion == 0 {
        sim.step(1);
    } else {
        sim.edit(|w| {
            w.query::<(&Spin, &mut Transform)>()
                .for_each_run(|_, (_, poses)| {
                    for pose in poses {
                        if motion == 1 {
                            pose.0.translation.x += 0.125;
                        } else {
                            pose.0.translation.y += 0.125;
                        }
                    }
                });
        });
    }
    let floors = sim.counters().floors_set();
    let propagated = sim.counters().rows_propagated();
    let probed = sim.counters().mark_pages_probed();
    let derived = sim.counters().derived_bytes_written();
    let mut zero_rotations = 0;
    sim.world()
        .query::<(&Spin, &Transform)>()
        .for_each(|(_, t)| {
            let r = t.0.rotation;
            zero_rotations += u64::from(r.x == 0.0 || r.y == 0.0 || r.z == 0.0 || r.w == 0.0);
        });
    sim.present(&Settings::default());
    renderer.sync(&sim, &[]);
    let after = renderer.counters();
    Reading {
        floors,
        propagated,
        probed,
        derived,
        zero_rotations,
        keys: after.order_keys_evaluated - before.order_keys_evaluated,
        entries: after.order_entries_written - before.order_entries_written,
        copies: after.pose_mirror_writes - before.pose_mirror_writes,
        notifications: after.producer_pose_visits - before.producer_pose_visits,
        logical: after.logical_pose_writes - before.logical_pose_writes,
    }
}

// Bounds declared before measurement: each full page is marked once, for its
// transforms, and the pose step propagates no row, probes no marked page and
// derives no byte, since this scene links no entity and an entity with no parent
// keeps no world pose of its own and reads its transform's (LLP 1183.005 P2);
// each pose run is copied once; unchanged y evaluates no key; changed y
// evaluates one key per sprite and rewrites at most four chunks per key.
fn law(seed: Seed) -> Result<(), String> {
    let mut failures = Vec::new();
    for n in [8_000, 64_000] {
        for (sprites, ordered) in [(false, false), (true, false), (true, true)] {
            for motion in 0..3 {
                let r = read(n, sprites, ordered, motion, seed);
                eprintln!(
                    "{seed:?} N={n} sprites={sprites} ordered={ordered} motion={motion}: {r:?}"
                );
                let _ = (r.zero_rotations, r.notifications, r.logical);
                if r.floors != u64::from(n / 512) || r.propagated != 0 {
                    failures.push(format!(
                        "whole pages: {n} {sprites} {} floors, {} propagated",
                        r.floors, r.propagated
                    ));
                }
                if r.probed != 0 {
                    failures.push(format!("marked pages probed: {n} {}", r.probed));
                }
                if r.derived != 0 {
                    failures.push(format!("derived bytes: {n} {}", r.derived));
                }
                if r.keys
                    != if ordered && motion == 2 {
                        u64::from(n)
                    } else {
                        0
                    }
                {
                    failures.push(format!("order keys: {n} {motion} {}", r.keys));
                }
                let bound = if motion == 2 { u64::from(n) * 2048 } else { 0 };
                if r.entries > bound || r.copies > u64::from(n.div_ceil(512)) + 1 {
                    failures.push(format!("copy/order work: {r:?}"));
                }
                if seed != Seed::None && !failures.is_empty() {
                    return Err(failures.join("\n"));
                }
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn sprites_copy_pages_and_rekey_only_changed_y() {
    law(Seed::None).unwrap();
}

#[test]
fn seeded_row_derivation_is_refused() {
    let why = law(Seed::Rows).unwrap_err();
    assert!(why.contains("whole pages"), "{why}");
}

#[test]
fn seeded_ordering_for_unchanged_y_is_refused() {
    let why = law(Seed::AllPoseFields).unwrap_err();
    assert!(why.contains("order keys"), "{why}");
}

#[test]
fn seeded_scan_and_copy_at_the_parentless_exit_are_refused() {
    let scan = law(Seed::Scan).unwrap_err();
    assert!(
        scan.contains("marked pages probed") && !scan.contains("derived bytes"),
        "{scan}"
    );
    let copy = law(Seed::Copy).unwrap_err();
    assert!(copy.contains("derived bytes"), "{copy}");
}

fn camera_tick(n: u32, sprites: bool, scan: bool) -> Result<(), String> {
    use exact_game_core::{Size, View, ViewId};
    let args = Args {
        n,
        turning: Turning::Still,
        sprites,
    };
    let mut sim = Sim::new::<Drawn>(args, 7, Drawn::identity()).unwrap();
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    Drawn::producers(&mut renderer);
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 1280.0,
            height: 720.0,
        },
        1.0,
    );
    let settings = Settings::default();
    renderer.advance(&mut sim, &mut [&mut view], 3, &settings);
    if scan {
        renderer.inject(RenderFault::UploadWhole);
    }
    sim.reset_counters();
    let before = renderer.counters();
    renderer.advance(&mut sim, &mut [&mut view], 1, &settings);
    let after = renderer.counters();
    let work = sim.counters();
    let rows = after.pose_rows_visited - before.pose_rows_visited;
    let body_work = work.rows_propagated()
        + work.scopes_rerun()
        + work.look_rows_written()
        + work.bytes_hashed()
        + work.rows_encoded()
        + after.order_keys_evaluated
        - before.order_keys_evaluated
        + after.records_written
        - before.records_written;
    eprintln!(
        "n={n} camera rows={rows} query rows={} words={} mark pages={} body work={body_work}",
        work.rows_inspected(),
        work.words_inspected(),
        work.mark_pages_probed()
    );
    camera_work(rows, work.rows_inspected(), work.rows_written(), body_work)
}

fn camera_work(rows: u64, inspected: u64, written: u64, body_work: u64) -> Result<(), String> {
    if rows > 1 {
        return Err(format!(
            "pose row bound exceeded: visited {rows}, maximum 1"
        ));
    }
    if inspected > 2 {
        return Err(format!(
            "query row bound exceeded: inspected {inspected}, maximum 2"
        ));
    }
    if written != 1 || body_work != 0 {
        return Err(format!(
            "camera tick wrote {written} rows, body work {body_work}"
        ));
    }
    Ok(())
}

#[test]
fn camera_ticks_visit_only_the_moving_pose() {
    camera_work(1, 1, 1, 0).unwrap();
    assert!(camera_work(1, 3, 1, 0)
        .unwrap_err()
        .starts_with("query row bound exceeded:"));
    for n in [128, 1024] {
        for sprites in [false, true] {
            camera_tick(n, sprites, false).unwrap();
            let refused = camera_tick(n, sprites, true).unwrap_err();
            assert!(refused.starts_with("pose row bound exceeded:"), "{refused}");
        }
    }
}
