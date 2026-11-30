use super::frontiers::{Frontiers::*, History, Stop::*, Visits, CLOSE_STOPS, OPEN_STOPS};
use super::*;

fn strict(history: &mut History, visits: &mut Visits, through: u8) {
    let mut h = history.continue_open(visits, End);
    for key in 3..=through {
        history.offer(&mut h, key, Durability::Strict, visits, All);
    }
}

fn close_stops(visits: &mut Visits) {
    for stop in CLOSE_STOPS {
        for opens in 1..=3 {
            let mut h = History::start();
            h.begin_close(2, stop, visits, End);
            for _ in 0..opens - 1 {
                drop(h.continue_open(visits, End));
            }
            strict(&mut h, visits, 5);
        }
    }
}

fn dropped_writes(visits: &mut Visits) {
    for stop in [BeforeSync, Dropped] {
        for opens in 1..=3 {
            let mut h = History::start();
            h.begin_close(2, stop, visits, End);
            if stop == BeforeSync {
                assert!(h.open(Dropped, visits, End).is_none());
            }
            for _ in 0..opens - 1 {
                drop(h.continue_open(visits, End));
            }
            strict(&mut h, visits, 5);
        }
    }
}

fn two_cuts(visits: &mut Visits) {
    let mut h = History::start();
    h.begin_close(2, Returned, visits, End);
    for image in h.reboot_images(visits, "returned close, first cut") {
        let mut next = h.reboot(&image);
        let mut writer = next.continue_open(visits, Heads);
        next.offer(&mut writer, 3, Durability::Strict, visits, Heads);
    }
}

fn three_stops(visits: &mut Visits) {
    for first in CLOSE_STOPS {
        for second in CLOSE_STOPS.into_iter().filter(|&stop| stop != first) {
            let mut history = History::start();
            history.begin_close(2, first, visits, Heads);
            drop(history.open(BeforeWitness, visits, Heads));
            let mut h = history.continue_open(visits, End);
            for key in 3..=5 {
                history.offer(&mut h, key, Durability::Strict, visits, End);
            }
            history.close(h, second, visits, Heads);
        }
    }
    let mut h = History::start();
    h.begin_close(2, BeforeHead, visits, Heads);
    let mut writer = h.continue_open(visits, Heads);
    // Actual recovery establishes a clean head for the same rows. A second
    // close has no pending work until a subsequent offer.
    h.offer(&mut writer, 3, Durability::Relaxed, visits, End);
    h.close(writer, BeforeSync, visits, Heads);
    let mut writer = h.continue_open(visits, Heads);
    h.offer(&mut writer, 4, Durability::Strict, visits, Heads);
    h.close(writer, BeforeWitness, visits, Heads);
}

fn open_stops(visits: &mut Visits) {
    for close in [BeforeSync, BeforeWitness] {
        for stop in [BeforeSync, BeforeWitness, Returned] {
            let mut h = History::start();
            h.begin_close(2, close, visits, Heads);
            assert_eq!(h.open(stop, visits, Heads).is_some(), stop == Returned);
            drop(h.continue_open(visits, Heads));
        }
    }
}

fn two_unwitnessed(visits: &mut Visits) {
    let mut first = History::start();
    first.begin_close(2, Returned, visits, End);
    let first_cut = first.without_witness(visits, "returned close 1, witness lost");
    for stop in [Dropped, Returned] {
        let mut h = first.reboot(&first_cut);
        h.begin_close(3, stop, visits, Heads);
        if stop == Returned {
            let image = h.without_witness(visits, "returned close 2, witness lost");
            h = h.reboot(&image);
        }
        let mut writer = h.continue_open(visits, Heads);
        assert_eq!(all_rows(&writer).unwrap(), rows(3));
        h.offer(&mut writer, 4, Durability::Strict, visits, Heads);
    }
}

fn schedules(
    stops: &mut Vec<frontiers::Stop>,
    full: bool,
    visit: &mut impl FnMut(&[frontiers::Stop]),
) {
    if !stops.is_empty() {
        visit(stops);
    }
    if stops.len() == 4 {
        return;
    }
    for stop in OPEN_STOPS {
        // As in the reduced model, one follow-up with head work suffices.
        // Remaining stops preempt its first write.
        if !full && !stops.is_empty() && stop != BeforeHead {
            if (stop == BeforeSync && stops[0] == BeforeSync)
                || stops[1..].iter().any(|&prior| prior != BeforeHead)
            {
                continue;
            }
        }
        stops.push(stop);
        schedules(stops, full, visit);
        stops.pop();
    }
}

const INTERRUPTED_CLOSES: [frontiers::Stop; 4] = [BeforeSync, BeforeWitness, Dropped, Returned];

fn interrupted_opens(visits: &mut Visits, close: frontiers::Stop, full: bool) {
    let first_cut = (close == Returned).then(|| {
        let mut first = History::start();
        first.begin_close(2, Returned, visits, End);
        let cut = first.without_witness(visits, "returned close, witness lost");
        (first, cut)
    });
    schedules(&mut Vec::new(), full, &mut |stops| {
        let mut h = if let Some((first, cut)) = &first_cut {
            first.reboot(cut)
        } else {
            let mut h = History::start();
            h.begin_close(2, close, visits, End);
            h
        };
        for &stop in stops {
            drop(h.open(stop, visits, End));
        }
        let mut writer = h.continue_open(visits, Heads);
        h.offer(&mut writer, 3, Durability::Strict, visits, Heads);
        h.close(writer, Returned, visits, Heads);
    });
}

fn repeated_cuts(visits: &mut Visits) {
    let mut h = History::start();
    h.begin_close(2, Returned, visits, End);
    let cut = h.without_witness(visits, "close 1, first cut");
    for stop in OPEN_STOPS {
        let mut h = h.reboot(&cut);
        drop(h.open(stop, visits, Heads));
        for image in h.reboot_images(visits, "stopped open, second cut") {
            let mut next = h.reboot(&image);
            next.begin_close(3, Returned, visits, End);
            let last = next.without_witness(visits, "close 2, third cut");
            let mut h = next.reboot(&last);
            drop(h.continue_open(visits, Heads));
        }
    }
}

fn every_sync_drop(visits: &mut Visits) {
    for (close, open, repeat) in [
        (Dropped, Returned, false),
        (Dropped, Dropped, false),
        (BeforeSync, Dropped, false),
        (BeforeSync, Dropped, true),
        (BeforeWitness, Dropped, true),
    ] {
        for opens in 1..=3 {
            let mut h = History::start();
            h.begin_close(2, close, visits, Heads);
            if open == Dropped {
                assert!(h.open(Dropped, visits, Heads).is_none());
            }
            if repeat {
                assert!(h.open(Dropped, visits, Heads).is_none());
            }
            for _ in 0..opens - 1 {
                drop(h.continue_open(visits, End));
            }
            strict(&mut h, visits, 5);
        }
    }
}

fn durable_evidence(visits: &mut Visits) {
    for stop in [BeforeSync, BeforeWitness, Dropped, Returned] {
        for open in OPEN_STOPS {
            let mut h = History::start();
            h.begin_close(2, stop, visits, Heads);
            h.evidence(visits, "after close attempt");
            drop(h.open(open, visits, Heads));
            h.evidence(visits, "after open attempt");
            drop(h.continue_open(visits, Heads));
            h.evidence(visits, "after open returns");
        }
    }
    let mut h = History::start();
    h.begin_close(2, Returned, visits, End);
    for image in h.reboot_images(visits, "returned close, cut") {
        let mut h = h.reboot(&image);
        h.evidence(visits, "durability evidence after a cut");
        drop(h.continue_open(visits, Heads));
        h.evidence(visits, "durability evidence after the next open");
    }
}

#[test]
#[ignore = "enumerates the real writer's close, restatement and second-cut families"]
fn r4_real_writer_families() {
    type Family = (&'static str, fn(&mut Visits));
    let families: [Family; 10] = [
        ("1 close stops", close_stops),
        ("2 dropped writes", dropped_writes),
        ("3 two cuts", two_cuts),
        ("4 three stops", three_stops),
        ("5 open stops", open_stops),
        ("6 two unwitnessed histories", two_unwitnessed),
        ("7 interrupted opens (reduced)", |visits| {
            for close in INTERRUPTED_CLOSES {
                interrupted_opens(visits, close, false);
            }
        }),
        ("8 repeated cuts", repeated_cuts),
        ("9 each file-0 sync can drop writes", every_sync_drop),
        ("10 durable evidence", durable_evidence),
    ];
    for (name, run) in families {
        let started = Instant::now();
        let mut visits = Visits::default();
        run(&mut visits);
        visits.finish(name, started);
    }
}

#[test]
#[ignore = "enumerates all sequences of up to four real restatement attempts"]
fn r4_real_writer_all_open_interruptions() {
    let started = Instant::now();
    std::thread::scope(|scope| {
        let families = INTERRUPTED_CLOSES.map(|close| {
            scope.spawn(move || {
                let mut visits = Visits::default();
                interrupted_opens(&mut visits, close, true);
                visits.finish(&format!("7 interrupted opens (full, {close:?})"), started);
            })
        });
        for family in families {
            family.join().unwrap();
        }
    });
}
