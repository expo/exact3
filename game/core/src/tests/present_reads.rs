//! Clock thresholds preserve both words across the presentation boundary.
use super::*;

fn wide_clock(seed: bool, outside: bool) -> bool {
    let mut sim = harness();
    let edge = (1u64 << 32) + 1;
    let threshold = Tick(if seed { edge as u32 as u64 } else { edge });
    let mut correct = true;
    for tick in [edge - 2, edge - 1, edge, edge + 1] {
        sim.sim.world.tick = tick;
        drive(&mut sim, |w, p, _| {
            let captured = outside.then(|| w.before(threshold));
            p.global(|out| {
                out.instance("wide clock").look(Seen(u32::from(
                    captured.unwrap_or_else(|| w.before(threshold)),
                )));
            });
        });
        let actual = sim.looks.instances::<Seen>().next().unwrap().1;
        correct &= *actual == Seen(u32::from(tick < edge));
    }
    correct
}
#[test]
fn a_threshold_crosses_the_clock_word_boundary() {
    for outside in [false, true] {
        assert!(wide_clock(false, outside));
        assert!(
            !wide_clock(true, outside),
            "the truncated threshold was accepted"
        );
    }
}

fn reader(n: usize) -> (Harness, Vec<Entity>) {
    let mut sim = harness();
    let ids = sim
        .sim
        .edit(|w| (0..n + 2).map(|_| w.spawn(Member)).collect());
    (sim, ids)
}

fn declare(sim: &mut Harness, ids: &[Entity], tick: Option<u64>) {
    sim.scopes.reset();
    sim.scopes.settings = None;
    drive(sim, |w, p, _| {
        p.global(|_| {
            for id in ids {
                w.require::<Member>(*id);
            }
            if let Some(tick) = tick {
                w.before(Tick(tick));
            }
        });
    });
}

type User = (Dep, u32);

fn same_index(actual: impl Iterator<Item = User>, whole: &Harness) -> bool {
    actual.eq(whole.scopes.groups[0].users.keys().copied())
}

#[test]
fn incremental_read_edits_match_whole_set_replacement_after_each_present() {
    for n in [32, 256] {
        let (mut sim, ids) = reader(n);
        let (mut whole, twin) = reader(n);
        assert_eq!(ids, twin);
        whole.scopes.repeat_reads = true;
        let mut check = |reads: &[Entity], tick, edits: Option<u64>| {
            declare(&mut sim, reads, tick);
            declare(&mut whole, reads, tick);
            let users = &sim.scopes.groups[0].users;
            assert!(
                same_index(users.keys().copied(), &whole),
                "{n} reads, {} edits, thresholds {:?}, expected thresholds {tick:?}",
                sim.scopes.work().replayed,
                users
                    .keys()
                    .filter_map(|(d, _)| if let Dep::Before(t) = d {
                        Some(t)
                    } else {
                        None
                    })
                    .collect::<Vec<_>>()
            );
            if let Some(count) = edits {
                assert_eq!(sim.scopes.work().replayed, count);
            }
        };
        let mut rows = ids[..n].to_vec();
        check(&rows, Some(5), None);
        check(&rows, Some(7), Some(2));
        check(&rows, Some(7), Some(0));
        rows[n / 2 - 1] = ids[n];
        rows[n / 2 + 1] = ids[n + 1];
        check(&rows, Some(7), Some(4));
        rows.push(rows[n / 2]);
        check(&rows, Some(7), Some(0));
        check(&[], None, None);
        check(&rows, Some(7), None);
    }
}

#[test]
fn seeded_wrong_or_missing_threshold_edits_disagree_with_whole_set_replacement() {
    for n in [32, 256] {
        let (mut whole, ids) = reader(n);
        whole.scopes.repeat_reads = true;
        declare(&mut whole, &ids[..n], Some(5));
        let held = whole.scopes.groups[0].users.clone();
        declare(&mut whole, &ids[..n], Some(7));
        let replayed = whole.scopes.work().replayed;
        println!("{n} reads, whole-set settlement replayed or copied {replayed}");
        assert!(replayed > 2);
        let key = |tick| (Dep::Before((0, tick)), u32::MAX);
        for (depart, arrive) in [(true, Some(5)), (false, Some(7)), (true, None)] {
            let mut seeded = held.clone();
            let epoch = whole.scopes.epoch;
            if depart {
                seeded.remove(epoch, &key(5));
            }
            if let Some(tick) = arrive {
                seeded.insert(epoch, key(tick), ());
            }
            seeded.commit(epoch);
            let equal = same_index(seeded.keys().copied(), &whole);
            seeded.settle();
            let edits = seeded.take_replayed();
            assert_eq!(edits, u64::from(depart) + u64::from(arrive.is_some()));
            assert!(
                !equal,
                "{n} reads, depart={depart}, arrive={arrive:?}, edits={edits}"
            );
        }
    }
}
