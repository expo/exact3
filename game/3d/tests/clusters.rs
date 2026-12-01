//! Counted cluster laws and their excess-work seeds (LLP 1183.007 laws 2, 3, 6).
#![cfg(debug_assertions)]
use crate::room;
use exact_game_3d::{ClusterFault, ClusterWork, Solids};
use exact_game_core::Settings;
use exact_game_render_core::*;
use room::*;
use std::{cell::RefCell, rc::Rc};
struct Shared(Rc<RefCell<Solids>>);
impl Producer for Shared {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.0.borrow_mut().register(r);
    }
    fn sync(&mut self, c: &Changes<'_>, o: &mut Records<'_>) {
        self.0.borrow_mut().sync(c, o);
    }
    fn frame(&mut self, a: &FrameAt, o: &mut FrameData<'_>) {
        self.0.borrow_mut().frame(a, o);
    }
    fn fit(&mut self, a: &FrameAt, o: &mut Fitted<'_>) {
        self.0.borrow_mut().fit(a, o);
    }
    fn draw(&self, r: Role, p: &mut Pass<'_>) {
        self.0.borrow().draw(r, p);
    }
    fn report(&self, v: &ViewMath, o: &mut Reported<'_>) {
        self.0.borrow().report(v, o);
    }
}
fn reading(
    instances: u32,
    lamps: u32,
    moving: u32,
    seed: Option<ClusterFault>,
) -> (ClusterWork, bool) {
    let mut s = solids();
    if let Some(seed) = seed {
        s.cluster_seed(seed);
    }
    let s = Rc::new(RefCell::new(s));
    let (mut sim, mut v, mut r) = prepare(
        Args {
            instances,
            lamps,
            moving,
            ..Args::default()
        },
        Shared(s.clone()),
    );
    draw(&sim, &v, &mut r, 1.0, true);
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    s.borrow_mut().clear_cluster_work();
    draw(&sim, &v, &mut r, 0.5, false);
    let work = s.borrow().cluster_work();
    (work, !r.wants_frame(&sim, &v))
}
fn still(seed: Option<ClusterFault>) -> bool {
    [1_000, 8_000].into_iter().all(|n| {
        [16, 128].into_iter().all(|l| {
            let (w, settled) = reading(n, l, 0, seed);
            eprintln!("still {n}/{l}: {w:?}, settled={settled}");
            w.visited == 0 && w.written == 0 && w.bytes == 0 && settled
        })
    })
}
fn sparse(seed: Option<ClusterFault>) -> bool {
    [16, 128].into_iter().all(|l| {
        let (a, _) = reading(1_000, l, l, seed);
        let (b, settled) = reading(8_000, l, l, seed);
        eprintln!("one moved {l}: {a:?}, {b:?}");
        // Both sphere boxes cover all 144 screen cells in depth slices 6..12.
        // Six layers are 864 cells; removal plus insertion visits 1,728.
        a == b && (b.visited, b.reached, b.written, b.bytes) == (1728, 864, 864, 13888) && !settled
    })
}
#[test]
fn still_frames_write_nothing() {
    assert!(still(None));
}
#[test]
fn one_light_moves_only_its_cells() {
    assert!(sparse(None));
}
#[test]
fn seeded_grid_rebuild_is_refused() {
    assert!(!still(Some(ClusterFault::EveryFrame)));
}
#[test]
fn seeded_instance_work_is_refused() {
    assert!(!sparse(Some(ClusterFault::Instances)));
}

#[test]
fn moving_camera_work_is_bounded_by_reaching_lights() {
    for lamps in [16, 128] {
        for instances in [1_000, 8_000] {
            let s = Rc::new(RefCell::new(solids()));
            let (mut sim, mut v, mut r) = prepare(
                Args {
                    lamps,
                    instances,
                    camera: true,
                    ..Args::default()
                },
                Shared(s.clone()),
            );
            draw(&sim, &v, &mut r, 1.0, true);
            r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
            s.borrow_mut().clear_cluster_work();
            draw(&sim, &v, &mut r, 0.5, false);
            let w = s.borrow().cluster_work();
            let bound = 2 * lamps as u64 * 16 * 9 * 24;
            assert!(w.visited <= bound && w.written <= 16 * 9 * 24);
            eprintln!("camera {instances}/{lamps}: {w:?}; visit bound {bound}");
        }
    }
}

#[test]
fn local_motion_refits_no_sun_and_camera_motion_refits_only_its_passes() {
    for instances in [1_000, 8_000] {
        for lamps in [16, 128] {
            for (camera, moving) in [(false, 0), (false, lamps), (true, 0)] {
                let mut producer = solids();
                producer.shadows(exact_game_3d::Shadows::new());
                let s = Rc::new(RefCell::new(producer));
                let (sim, v, mut r) = prepare(
                    Args {
                        instances,
                        lamps,
                        moving,
                        camera,
                        sun: true,
                        ..Args::default()
                    },
                    Shared(s.clone()),
                );
                draw(&sim, &v, &mut r, 0.0, true);
                let before = (s.borrow().fitted(), r.counters());
                s.borrow_mut().clear_cluster_work();
                draw(&sim, &v, &mut r, 0.5, false);
                let fitted = s.borrow().fitted() - before.0;
                let after = r.counters();
                let work = s.borrow().cluster_work();
                assert_eq!(fitted, u64::from(camera));
                assert_eq!(after.records_written, before.1.records_written);
                assert_eq!(after.payloads_written, before.1.payloads_written);
                assert_eq!(after.bytes_uploaded, before.1.bytes_uploaded);
                if !camera && moving == 0 {
                    assert_eq!(work, ClusterWork::default());
                }
                eprintln!("phase {instances}/{lamps}, camera={camera}, moving={moving}: fitted={fitted}, {work:?}");
            }
        }
    }
}

fn rank_law(work: ClusterWork, lamps: u32) -> bool {
    work.allocations == 0
        && work.candidates <= lamps as u64 * work.reached
        && work.writes <= 1 + work.reached / 16
}
#[test]
fn ranking_and_upload_work_is_bounded() {
    for lamps in [16, 128] {
        let (work, _) = reading(1000, lamps, lamps, None);
        assert!(rank_law(work, lamps), "{work:?}");
        eprintln!("rank/upload {lamps}: {work:?}");
    }
}
#[test]
fn seeded_extra_candidates_and_allocated_ranks_are_refused() {
    for lamps in [16, 128] {
        let (work, _) = reading(1000, lamps, lamps, None);
        let mut scan = work;
        for _ in 0..work.reached {
            for candidate in 0..lamps {
                std::hint::black_box(candidate);
                scan.candidates += 1;
            }
        }
        assert!(!rank_law(scan, lamps));
        let mut allocated = work;
        for _ in 0..work.reached {
            std::hint::black_box(Vec::<(u8, f32)>::with_capacity(16));
            allocated.allocations += 1;
        }
        assert!(!rank_law(allocated, lamps));
    }
}

fn frame_admissions(seed: Option<ClusterFault>) -> Vec<[u64; 2]> {
    [8, 64]
        .map(|lamps| {
            [0, lamps].map(|moving| {
                let mut producer = solids();
                if let Some(seed) = seed {
                    producer.cluster_seed(seed);
                }
                let (mut sim, mut view, mut r) = prepare(
                    Args {
                        lamps,
                        moving,
                        ..Args::default()
                    },
                    producer,
                );
                draw(&sim, &view, &mut r, 1.0, true);
                r.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
                let before = r.counters().drawn_pose_admissions;
                draw(&sim, &view, &mut r, 0.5, false);
                let count = r.counters().drawn_pose_admissions - before;
                let before = r.counters().drawn_pose_admissions;
                draw(&sim, &view, &mut r, 0.75, false);
                let repeated = r.counters().drawn_pose_admissions - before;
                eprintln!(
                    "lights={lamps} mover={} admissions={count} next phase={repeated}",
                    moving != 0
                );
                count + repeated
            })
        })
        .to_vec()
}

#[test]
fn lights_admit_only_a_changed_endpoint() {
    assert_eq!(frame_admissions(None), [[0, 1]; 2]);
}

#[test]
fn seeded_readmitting_every_light_exceeds_the_bound() {
    for [still, moving] in frame_admissions(Some(ClusterFault::AdmitEveryFrame)) {
        assert!(still > 0 && moving > 1);
    }
}
