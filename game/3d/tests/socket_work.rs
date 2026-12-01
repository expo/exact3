#![cfg(debug_assertions)]
use crate::socket_scene;
use exact_game_core::math::Pose;
use exact_game_core::*;
use socket_scene::{animation_scene, entity, Args};

fn unrelated(sockets: u32, population: u32, solids: bool) -> [u64; 3] {
    let (mut sim, mut view, mut r, state) = socket_scene::setup(Args {
        count: sockets,
        playing: sockets,
        unrelated: population,
        solids,
        ..Args::default()
    });
    if solids {
        sim.edit(|w| {
            for n in sockets * 2..sockets * 2 + population {
                w.require_mut::<Transform>(entity(n)).0.translation.x = 1.0;
            }
        });
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    }
    animation_scene::frame(&sim, &view, &mut r, 0.0, true);
    state.clear_work();
    animation_scene::frame(&sim, &view, &mut r, 0.5, false);
    let w = state.work();
    let counts = [w.socket_candidates, w.socket_composed, w.socket_written];
    println!("sockets={sockets} population={population} solids={solids}: {counts:?}");
    assert_eq!(counts, [u64::from(sockets); 3]);
    counts
}
#[test]
fn a_small_unrelated_population_adds_no_socket_work() {
    for solids in [false, true] {
        unrelated(4, 8, solids);
    }
}
#[test]
#[ignore = "socket population work laws run hourly"]
fn unrelated_playing_models_and_moving_solids_add_no_socket_work() {
    for sockets in [4, 32] {
        for solids in [false, true] {
            assert_eq!(
                unrelated(sockets, 100, solids),
                unrelated(sockets, 800, solids)
            );
        }
    }
}
fn churn(count: u32) {
    let (mut sim, mut view, mut r, state) = socket_scene::setup(Args {
        count: 4,
        playing: 0,
        solids: true,
        ..Args::default()
    });
    animation_scene::frame(&sim, &view, &mut r, 1.0, true);
    let before = state.socket_retained();
    assert_eq!(before, [4, 0]);
    let mut made = Vec::new();
    sim.edit(|w| {
        for _ in 0..count {
            made.push(w.spawn(Transform(Pose::IDENTITY)));
        }
    });
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    sim.edit(|w| {
        for &e in &made {
            w.require_mut::<Transform>(e).0.translation.x += 1.0;
        }
    });
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    sim.edit(|w| {
        for e in made {
            w.despawn(e);
        }
    });
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    animation_scene::frame(&sim, &view, &mut r, 0.5, false);
    println!(
        "{count} spawned/moved/despawned solids: {before:?} -> {:?}",
        state.socket_retained()
    );
    assert_eq!(state.socket_retained(), before);
    sim.edit(|w| w.despawn(entity(0)));
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    animation_scene::frame(&sim, &view, &mut r, 1.0, false);
    assert_eq!(state.socket_retained()[0], 4);
    sim.edit(|w| w.despawn(entity(4)));
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    animation_scene::frame(&sim, &view, &mut r, 1.0, false);
    assert_eq!(state.socket_retained()[0], 3);
    sim.edit(|w| w.resource_mut::<Args>().attached = false);
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    animation_scene::frame(&sim, &view, &mut r, 1.0, false);
    assert_eq!(state.socket_retained(), [0, 0]);
}
#[test]
fn only_named_hosts_are_retained() {
    churn(8);
}
#[test]
#[ignore = "socket retention work laws run hourly"]
fn a_thousand_retired_solids_leave_no_host_or_moving_entries() {
    churn(1000);
}

struct ViewSockets;
impl Game for ViewSockets {
    type Args = ();
    fn registration() -> Registration {
        socket_scene::Scene::registration()
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn(Transform::default());
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(socket_scene::camera());
        let id = (v.size_points().width - 96.0) as u32;
        if id != 0 {
            v.look(
                entity(0),
                exact_game_3d::ModelLook::of(exact_game_asset::Model(1)),
            );
            v.instance("socket")
                .look(exact_game_3d::ModelLook::of(exact_game_asset::Model(1)))
                .look(
                    exact_game_3d::AtJoint::new(entity(0), socket_scene::wrist())
                        .in_view(ViewId(id)),
                );
        }
    }
}
#[test]
fn forgotten_views_leave_no_pending_socket_keys() {
    let (mut r, state, refusal) = animation_scene::renderer_options::<false, true>(
        animation_scene::Args::default(),
        vec![(1, animation_scene::record())],
        true,
        2,
        128,
    );
    assert!(refusal.is_none());
    let state = state.unwrap();
    let mut sim = Sim::new::<ViewSockets>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 96.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
    animation_scene::frame(&sim, &view, &mut r, 1.0, true);
    state.clear_work();
    animation_scene::frame(&sim, &view, &mut r, 1.0, false);
    let baseline = [state.work().socket_pending, state.work().socket_candidates];
    assert_eq!(baseline, [0, 0]);
    for draw in [true, false] {
        for id in 1..=100 {
            let mut transient = View::new(
                ViewId(id),
                Size {
                    width: 96.0 + id as f32,
                    height: 64.0,
                },
                1.0,
            )
            .lit();
            r.advance(&mut sim, &mut [&mut transient], 0, &Settings::default());
            if draw {
                animation_scene::frame(&sim, &transient, &mut r, 1.0, false);
            }
            r.forget(transient.id());
        }
        state.clear_work();
        animation_scene::frame(&sim, &view, &mut r, 1.0, false);
        let after = [state.work().socket_pending, state.work().socket_candidates];
        assert_eq!(after, baseline, "draw before forget: {draw}");
    }
}

#[test]
fn one_host_discovers_each_child_once_while_playing_and_moving() {
    for count in [4, 32] {
        for moving in [false, true] {
            let (mut sim, mut view, mut r, state) = socket_scene::setup(Args {
                count,
                playing: 1,
                shared_host: true,
                ..Args::default()
            });
            if moving {
                sim.edit(|w| w.require_mut::<Transform>(entity(0)).0.translation.x = 1.0);
                r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
            }
            animation_scene::frame(&sim, &view, &mut r, 0.0, true);
            state.clear_work();
            animation_scene::frame(&sim, &view, &mut r, 0.5, false);
            let work = state.work();
            let counts = [
                work.socket_candidates,
                work.socket_composed,
                work.socket_written,
            ];
            assert_eq!(
                counts,
                [u64::from(count); 3],
                "children={count}, moving={moving}"
            );
        }
    }
}
