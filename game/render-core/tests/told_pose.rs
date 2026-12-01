//! Only record owners that ask receive pose notifications.
#![cfg(debug_assertions)]
mod common;
use common::*;
use exact_game_core::*;
use exact_game_render_core::*;
use std::{cell::RefCell, rc::Rc};

type SeenPoses = Rc<RefCell<Vec<(Owner, math::Pose, bool)>>>;

struct Probe {
    all: bool,
    seen: SeenPoses,
}
impl Producer for Probe {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("record pose seam");
        r.look::<Ring>();
        if self.all {
            r.poses();
        }
        r.pipeline(Pipeline::new(Role::DepthOnly, "unused", &[]));
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, look) in c.of::<Ring>() {
            if look.is_none() {
                out.remove(owner, 0);
                continue;
            }
            let draw = Draw::new(0);
            out.set(
                owner,
                0,
                if matches!(owner, Owner::Entity(e) if e.index == 0) {
                    draw.told_pose()
                } else {
                    draw
                },
            );
        }
        for (owner, look) in c.of::<Ring>() {
            if look.is_some() && matches!(owner, Owner::Entity(e) if e.index == 0) {
                assert_eq!(c.pose(owner).translation.y, 0.0);
            }
        }
        for (owner, pose) in c.changed_poses() {
            assert_eq!(*pose, c.pose(owner));
            let broken = matches!(owner, Owner::Entity(e) if c.breaks().contains(e));
            self.seen.borrow_mut().push((owner.clone(), *pose, broken));
        }
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}
fn law(seed: bool) -> Check {
    for n in [1_000, 8_000] {
        let mut s = stage(n);
        s.edit(|w| {
            w.query::<&mut Actor>().for_each(|mut a| {
                a.lit = 1;
                a.until = 100;
                a.step.x = 1.0;
            })
        });
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut r = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
        r.add(Probe {
            all: seed,
            seen: seen.clone(),
        });
        advance(&mut r, &mut s, &mut [], 0);
        let before = r.counters();
        advance(&mut r, &mut s, &mut [], 1);
        let after = r.counters();
        ensure!(seen.borrow().len() == 1, "only the opted owner is told");
        ensure!(
            seen.borrow()[0].1.translation.x == 1.0,
            "the current pose is told"
        );
        ensure!(
            after.producer_pose_visits - before.producer_pose_visits == 1
                && after.producer_pose_probes - before.producer_pose_probes == 1,
            "one notification and probe"
        );
        eprintln!("N={n}: one told owner, one probe, no record writes");
        direct(&mut s, 0, |a| a.lit = 0);
        advance(&mut r, &mut s, &mut [], 0);
        seen.borrow_mut().clear();
        advance(&mut r, &mut s, &mut [], 1);
        ensure!(seen.borrow().is_empty(), "a removed subscription is silent");
    }
    Ok(())
}
#[test]
fn only_the_record_that_asks_is_told() {
    law(false).unwrap();
}
#[test]
fn seeded_producer_wide_notification_is_refused() {
    refused(law(true), "only the opted owner");
}

#[test]
fn repeated_first_pose_reaches_each_subscriber() {
    for repeated in [false, true] {
        let mut sim = stage(16);
        sim.edit(|w| {
            w.query::<&mut Actor>().for_each_entity(|e, mut actor| {
                actor.lit = u32::from(e.index < 2);
                actor.until = 1;
                actor.step.x = 1.0;
            });
        });
        let seen = SeenPoses::default();
        let mut renderer = Renderer::new(Default::default(), 1, 1);
        renderer.add(Probe {
            all: true,
            seen: seen.clone(),
        });
        advance(&mut renderer, &mut sim, &mut [], 0);
        seen.borrow_mut().clear();
        if repeated {
            renderer.inject(RenderFault::PoseRunRepeatsFirst);
        }
        advance(&mut renderer, &mut sim, &mut [], 1);
        let xs: Vec<_> = seen
            .borrow()
            .iter()
            .map(|(_, p, _)| p.translation.x)
            .collect();
        if repeated {
            assert_eq!(xs, [1.0]);
        } else {
            assert_eq!(xs, [1.0, 2.0]);
        }
    }
}

fn teleport_law(seed: bool) -> Check {
    let mut s = stage(2);
    s.edit(|w| w.query::<&mut Actor>().for_each(|mut a| a.lit = 1));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut r = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
    r.add(Probe {
        all: false,
        seen: seen.clone(),
    });
    advance(&mut r, &mut s, &mut [], 0);
    seen.borrow_mut().clear();
    let mut owners = Vec::new();
    s.world()
        .query::<&Actor>()
        .for_each_entity(|e, _| owners.push(e));
    s.edit(|w| {
        for e in &owners {
            if !seed || e.index != 0 {
                w.teleport(*e);
            }
        }
    });
    advance(&mut r, &mut s, &mut [], 0);
    ensure!(
        seen.borrow()
            .iter()
            .map(|p| p.0.clone())
            .collect::<Vec<_>>()
            == [Owner::Entity(owners[0])],
        "an unchanged teleport was lost"
    );
    ensure!(
        seen.borrow()[0].2,
        "the teleport is absent from Changes::breaks"
    );
    Ok(())
}
#[test]
fn unchanged_teleport_reaches_only_the_subscribed_owner() {
    teleport_law(false).unwrap();
}
#[test]
fn seeded_missing_break_is_refused() {
    refused(teleport_law(true), "unchanged teleport");
}

struct First(Rc<RefCell<math::Pose>>);
impl Producer for First {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("first subscribed pose");
        r.look::<Ring>();
        r.pipeline(Pipeline::new(Role::DepthOnly, "unused", &[]));
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, _) in c.of::<Ring>() {
            out.set(owner, 0, Draw::new(0).told_pose());
            *self.0.borrow_mut() = c.pose(owner);
        }
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}
fn first_pose(seed: bool) -> Check {
    let mut s = stage(1);
    direct(&mut s, 0, |a| a.lit = 1);
    let e = actor(&s, 0);
    s.edit(|w| w.require_mut::<Transform>(e).0.translation.x = 5.0);
    let pose = Rc::new(RefCell::new(math::Pose::IDENTITY));
    let mut r = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
    r.add(First(pose.clone()));
    if seed {
        r.inject(RenderFault::CachedOwnerPose);
    }
    advance(&mut r, &mut s, &mut [], 0);
    ensure!(
        pose.borrow().translation.x == 5.0,
        "first record read a stale pose"
    );
    Ok(())
}
#[test]
fn first_subscribed_record_reads_its_pose() {
    first_pose(false).unwrap();
}
#[test]
fn seeded_uninitialized_pose_cache_is_refused() {
    refused(first_pose(true), "first record read");
}

struct Legacy {
    all: bool,
    calls: Rc<std::cell::Cell<u32>>,
    ordered: bool,
}
impl Producer for Legacy {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("ordinary pose subscriber");
        r.look::<Ring>();
        if self.all {
            r.poses();
        }
        if self.ordered {
            r.pose_order(|key, _| key);
        }
        r.pipeline(Pipeline::new(Role::DepthOnly, "unused", &[]));
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        self.calls.set(self.calls.get() + 1);
        for (owner, _) in c.of::<Ring>() {
            out.set(owner, 0, Draw::new(0).ordered_by_pose(self.ordered));
        }
    }
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}
fn equal_break_law(seed: bool, all: bool) -> Check {
    for n in [128, 1_024] {
        for ordered in [false, true] {
            if !all && !ordered {
                continue;
            }
            let mut s = stage(n);
            s.edit(|w| w.query::<&mut Actor>().for_each(|mut a| a.lit = 1));
            let calls = Rc::new(std::cell::Cell::new(0));
            let mut r = Renderer::new(exact_gpu_device::Capabilities::default(), 1, 1);
            r.add(Legacy {
                all,
                calls: calls.clone(),
                ordered,
            });
            if seed {
                r.inject(RenderFault::BreakNotifiesEveryPose);
            }
            advance(&mut r, &mut s, &mut [], 0);
            let before = r.counters();
            let syncs = calls.get();
            let mut owners = Vec::new();
            s.world()
                .query::<&Actor>()
                .for_each_entity(|e, _| owners.push(e));
            s.edit(|w| {
                for e in &owners {
                    w.teleport(*e);
                }
            });
            advance(&mut r, &mut s, &mut [], 0);
            let after = r.counters();
            eprintln!(
                "equal break N={n} ordered={ordered}: syncs={} visits={} probes={} order={}",
                calls.get() - syncs,
                after.producer_pose_visits - before.producer_pose_visits,
                after.producer_pose_probes - before.producer_pose_probes,
                after.order_keys_evaluated - before.order_keys_evaluated
            );
            ensure!(
                calls.get() == syncs,
                "an equal break synced ordinary records"
            );
            ensure!(
                after.order_keys_evaluated == before.order_keys_evaluated
                    && after.order_entries_written == before.order_entries_written,
                "an equal break ordered ordinary records"
            );
            ensure!(
                after.producer_pose_visits == before.producer_pose_visits
                    && after.producer_pose_probes == before.producer_pose_probes,
                "an equal break visited ordinary records"
            );
        }
    }
    Ok(())
}
#[test]
fn equal_break_does_no_ordinary_sync_or_order_work() {
    equal_break_law(false, true).unwrap();
    equal_break_law(false, false).unwrap();
}
#[test]
fn seeded_equal_break_notifies_every_subscriber_is_refused() {
    refused(equal_break_law(true, true), "an equal break synced");
}

#[test]
fn seeded_equal_break_orders_unmoved_subscribers_is_refused() {
    refused(equal_break_law(true, false), "an equal break ordered");
}
