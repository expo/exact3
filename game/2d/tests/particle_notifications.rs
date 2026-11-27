//! Notification work follows subscribed movers, not retained records.
#![cfg(debug_assertions)]
mod common;
use common::*;
use exact_game_2d::{Atlas, Fault2d, Sprites};
use exact_game_core::{
    math::{Pose, Vec2},
    *,
};
use exact_game_render_core::Renderer;
use exact_gpu_device::Capabilities;
fn cost(y_order: bool, y_motion: bool, seed: bool) -> Check {
    for n in [1000, 64000] {
        let mut s = Sim::new::<Motion>(
            [n, u32::from(y_order), u32::from(y_motion)],
            1,
            Identity::default(),
        )
        .unwrap();
        let mut r = Renderer::new(Capabilities::default(), 1, 1);
        let mut producer = Sprites::new(Atlas::flat(1, 5, &[[255; 4]; 5])).particles(&[]);
        if seed {
            producer.inject(Fault2d::OwnerPoseNotifications);
        }
        r.add(producer);
        r.advance(&mut s, &mut [], 3, &Settings::default());
        let before = r.counters();
        r.advance(&mut s, &mut [], 1, &Settings::default());
        let after = r.counters();
        let visits = after.producer_pose_visits - before.producer_pose_visits;
        let probes = after.producer_pose_probes - before.producer_pose_probes;
        let comparisons = after.record_key_comparisons - before.record_key_comparisons;
        let writes = after.records_written - before.records_written;
        let payloads = after.payloads_written - before.payloads_written;
        let bytes = after.bytes_uploaded - before.bytes_uploaded;
        let movers = u64::from(n / 100);
        eprintln!("N={n} y_order={y_order} y_motion={y_motion}: visits={visits} probes={probes} key_comparisons={comparisons} writes={writes} payloads={payloads} bytes={bytes}");
        ensure!(
            (visits, probes)
                == if y_order && y_motion {
                    (movers, movers)
                } else {
                    (0, 0)
                },
            "subscription work"
        );
        ensure!(comparisons == 0, "record key lookup");
        ensure!(
            writes == if y_motion { movers } else { 0 },
            "changed orders only"
        );
        ensure!(
            payloads == 0 && bytes <= movers * if y_motion { 5200 } else { 40 },
            "bounded upload"
        );
    }
    Ok(())
}
#[test]
fn key_ordered_movers_receive_no_notifications() {
    cost(false, false, false).unwrap();
}
#[test]
fn x_only_moves_do_no_record_lookup_or_order_upload() {
    cost(true, false, false).unwrap();
}
#[test]
fn y_moves_reorder_only_subscribed_records() {
    cost(true, true, false).unwrap();
}
#[test]
fn seeded_owner_subscription_is_refused() {
    refused(cost(false, false, true), "subscription work");
}
#[test]
fn seeded_unchanged_order_lookup_is_refused() {
    refused(cost(true, false, true), "subscription work");
}

#[derive(Clone, Copy, Data)]
struct Actor {
    id: u32,
    y_order: bool,
}
components! { saved: [Actor], }
struct Motion;
impl Game for Motion {
    type Args = [u32; 3];
    fn registration() -> Registration {
        Registration::new().list(list()).list(exact_game_2d::list())
    }
    fn setup(w: &mut World, &[n, y_order, _]: &Self::Args) {
        for id in 0..n {
            w.spawn((
                Actor {
                    id,
                    y_order: y_order != 0,
                },
                Transform(Pose::IDENTITY),
            ));
        }
    }
    fn tick(w: &mut World, _: &Input, &[_, _, y_motion]: &Self::Args) {
        w.query::<(&Actor, &mut Transform)>()
            .for_each(|(a, mut p)| {
                if a.id.is_multiple_of(100) {
                    if y_motion != 0 {
                        p.0.translation.y += 1.0;
                    } else {
                        p.0.translation.x += 1.0;
                    }
                }
            });
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Actor>(w, |_, a, out| {
            let sprite = exact_game_2d::Sprite::cell(0, Vec2::splat(1.0));
            out.look(if a.y_order {
                sprite.order(exact_game_2d::Order::Y)
            } else {
                sprite
            });
        });
    }
    fn view(_: &Read, _: &mut ViewTick) {}
}
