//! Swept scenes drawn from a seed and judged by stated laws (LLP 1188 D4).
//!
//! `scene.rs` draws the product and prints a scene as the lines that
//! rebuild it; `laws.rs` runs it through the tier's interface and judges
//! each published step; `shrink.rs` reduces what fails and groups it by
//! cause; `solid.rs` is the binary64 geometry the laws measure with.
//!
//! A scene is drawn within the swept domain D4 admits; the wide run also
//! draws, apart, scenes whose subject is outside it, where the only laws
//! are a refusal naming the body and the bound, and no panic.
//!
//! The ordinary test is `drawn::sample`. The wide run is
//! `drawn::wide`, ignored, which fails where a steady law breaks:
//! `DRAWN_SEEDS=a..b` names its seeds,
//! `DRAWN_OUTSIDE=a..b` those drawn outside the domain,
//! `DRAWN_THREADS` its threads and `DRAWN_SECONDS` the time after which it
//! takes no further seed. `DRAWN_SEED=n` or `DRAWN_SCENE=<file>` with
//! `drawn::one` prints one scene, its published steps and its findings.
//!
//! `kept.rs` holds a seeded failure for each law, and the scenes found by
//! reading the sweep: `drawn::kept::read`, ignored, prints which of those
//! this head still breaks.
//!
//! `awaited.rs` names the cause each failing scene is awaited under. The
//! sample, and a wide run of the range `game/physics/awaited.toml` records,
//! pass when the seeds of the scenes breaking a law are exactly those
//! recorded for each cause; the wide run fails as well where a scene is
//! stopped for time or the range is not finished.
//!
//! A wide run counts every scene that breaks a law and reduces the first
//! 240 of each law in seed order (`DRAWN_EACH` sets another number), so a
//! cause's count is of those. A hold
//! that a budget of 256 advances lifts is listed as a question. Beside a
//! depth the list gives the opinion of the tree's binary64 judge on the
//! same published steps when `python3 game/physics/core/tests/sweep/replay.py
//! --prepare` has built it, or `DRAWN_JUDGE` names it.
mod awaited;
mod kept;
mod laws;
mod scene;
mod shrink;
mod solid;

use crate::tier::SPATIAL;
use laws::drawn as draw;
use scene::Scene;

/// A drawn scene is admitted, its outside twin is not, both print as lines
/// that read back as the same scene, and a small sample of seeds runs,
/// reloads and reruns to the same bytes, breaking the laws exactly as the
/// awaited record has it.
#[test]
fn sample() {
    let record = awaited::record();
    let mut found = Vec::new();
    for seed in record.sample.clone() {
        let scene = draw(SPATIAL, seed);
        assert_eq!(Scene::parse(&scene.to_string()), scene, "seed {seed}");
        assert!(
            scene::admitted(&scene),
            "seed {seed} drawn outside\n{scene}"
        );
        let beyond = scene::outside(scene.clone(), seed);
        assert_eq!(Scene::parse(&beyond.to_string()), beyond, "seed {seed}");
        assert!(
            !scene::admitted(&beyond),
            "seed {seed} drawn within\n{beyond}"
        );
        for f in shrink::check(&scene) {
            let steady = [laws::Law::Reload, laws::Law::Rerun, laws::Law::Sound];
            assert!(!steady.contains(&f.law), "seed {seed}: {f:?}\n{scene}");
            found.push((seed, scene.clone(), f));
        }
    }
    let counts = awaited::tally(found.iter().map(|(seed, s, f)| (*seed, s, f)));
    let differ = awaited::compare(&record.counts(SPATIAL, true), &counts);
    assert!(differ.is_empty(), "awaited sample:\n{}", differ.join("\n"));
}

/// Seed: a seed added to or taken from a cause, a seed of a cause replaced
/// by another (a repaired scene and a new failure, its count unchanged), or
/// a cause the record does not name, is refused; the record as it stands
/// reads back, each count the number of its seeds.
#[test]
fn awaited_counts_compare_exactly() {
    let record = awaited::record();
    assert!(!record.within.is_empty() && !record.sample.is_empty());
    assert_eq!(record.unmatched(), Vec::<String>::new());
    let recorded = record.counts(SPATIAL, false);
    assert!(awaited::compare(&recorded, &recorded).is_empty());
    let (cause, seeds) = recorded.iter().next().expect("a recorded cause");
    let other = (0..).find(|x| !seeds.contains(x)).unwrap();
    let mut more = seeds.clone();
    more.push(other);
    more.sort();
    let mut swapped = seeds[1..].to_vec();
    swapped.push(other);
    swapped.sort();
    for changed in [more, seeds[1..].to_vec(), swapped] {
        let mut found = recorded.clone();
        found.insert(cause.clone(), changed.clone());
        assert_eq!(
            awaited::compare(&recorded, &found).len(),
            1,
            "{cause} {changed:?}"
        );
    }
    let mut found = recorded.clone();
    found.insert("unrecorded".into(), vec![1]);
    assert!(awaited::compare(&recorded, &found)[0].contains("a new failure"));
}

/// Seed: a scene stopped for time is a new failure of the recorded row, and
/// a range the run did not finish fails it; a scene that finished slowly
/// is not counted.
#[test]
fn a_stopped_scene_or_an_unfinished_range_fails_the_row() {
    let scene = draw(SPATIAL, 0);
    let slow = |note: &str| laws::Finding {
        law: laws::Law::Slow,
        tick: 0,
        pair: (0, 0),
        value: 120.,
        bound: 0.,
        note: note.into(),
    };
    let none = awaited::Counts::new();
    let (stopped, finished) = (slow(awaited::STOPPED), slow(""));
    let found = awaited::tally([(7, &scene, &stopped), (8, &scene, &finished)]);
    let differ = awaited::verdict(&none, &found, &(0..9), &(0..9));
    assert_eq!(differ.len(), 1, "{differ:?}");
    assert!(differ[0].starts_with("stopped: 1 scenes"), "{differ:?}");
    let differ = awaited::verdict(&none, &none, &(0..9), &(0..5));
    assert_eq!(differ.len(), 1, "{differ:?}");
}

fn range(text: &str) -> std::ops::Range<u64> {
    let (a, b) = text.split_once("..").expect("DRAWN_SEEDS=a..b");
    a.parse().unwrap()..b.parse().unwrap()
}

/// The wide run: every seed of the range, reduced and grouped by cause.
#[test]
#[ignore]
fn wide() {
    let var = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
    let seeds = range(&var("DRAWN_SEEDS", "0..20000"));
    let threads = var("DRAWN_THREADS", "16").parse().unwrap();
    let seconds = var("DRAWN_SECONDS", "86400").parse().unwrap();
    let (within, counts, ran) = shrink::wide(SPATIAL, seeds.clone(), threads, seconds, false);
    print!("{within}");
    let beyond = range(&var("DRAWN_OUTSIDE", "0..100000"));
    let (outside, beyond_counts, ran_beyond) =
        shrink::wide(SPATIAL, beyond.clone(), threads, seconds, true);
    print!("{outside}");
    // The recorded range is compared with its record, cause by cause.
    let record = awaited::record();
    if (&seeds, &beyond) == (&record.within, &record.outside) {
        let recorded = record.counts(SPATIAL, false);
        let mut differ = awaited::verdict(&recorded, &counts, &seeds, &ran);
        let none = awaited::Counts::new();
        differ.extend(awaited::verdict(
            &none,
            &beyond_counts,
            &beyond,
            &ran_beyond,
        ));
        println!("\nawaited: {} causes differ from the record", differ.len());
        if !differ.is_empty() {
            print!(
                "what this tier found:\n{}",
                awaited::lines(SPATIAL, &counts)
            );
        }
        assert!(differ.is_empty(), "awaited:\n{}", differ.join("\n"));
    } else {
        println!("\nawaited: not the recorded range; counts are not compared");
    }
    // A step that panics, saves or reruns to other bytes, or refuses for a
    // reason D2 and D4 do not name fails the run; the other laws are listed.
    for law in [
        laws::Law::Sound,
        laws::Law::Reload,
        laws::Law::Rerun,
        laws::Law::Domain,
    ] {
        let heading = format!("\n-- {law:?} (");
        assert!(
            !within.contains(&heading) && !outside.contains(&heading),
            "{law:?} broken"
        );
    }
}

/// The process a wide run asks for each scene's findings.
#[test]
#[ignore]
fn serve() {
    if std::env::var_os("DRAWN_SEEDS").is_none() {
        shrink::serve();
    }
}

/// One scene, by seed or from a file of its lines, with what each step published.
#[test]
#[ignore]
fn one() {
    let scene = match (std::env::var("DRAWN_SEED"), std::env::var("DRAWN_SCENE")) {
        (Ok(seed), _) => draw(SPATIAL, seed.parse().unwrap()),
        (_, Ok(path)) => Scene::parse(&std::fs::read_to_string(path).unwrap()),
        _ => panic!("DRAWN_SEED or DRAWN_SCENE"),
    };
    print!("{scene}");
    let began = std::time::Instant::now();
    let ran = laws::run(&scene);
    println!(
        "three runs of {} ticks took {:?}",
        scene.ticks,
        began.elapsed()
    );
    match ran {
        Ok(trace) => {
            for (tick, shot) in trace.shots.iter().enumerate() {
                println!(
                    "tick {tick}: refusal {:?} clamps {}",
                    shot.refusal, shot.clamps
                );
                for (i, pose) in shot.poses.iter().enumerate() {
                    let (t, q) = (pose.translation, pose.rotation);
                    println!(
                        "  {i}: at {:?} turned {:?} v {:?} spin {:?}",
                        [t.x, t.y, t.z],
                        [q.x, q.y, q.z, q.w],
                        shot.rates[i].0,
                        shot.rates[i].1
                    );
                }
            }
            let began = std::time::Instant::now();
            for found in laws::judge(&scene, &trace) {
                println!("{found:?}: {}", found.law.states().0);
            }
            println!("judging took {:?}", began.elapsed());
        }
        Err(text) => println!("refused before its first step: {text}"),
    }
    if std::env::var("DRAWN_REDUCE").is_ok() {
        for found in shrink::check(&scene) {
            let (small, f) = shrink::reduce(&scene, found.law, &mut |s| shrink::check(s)).unwrap();
            print!(
                "reduced for {:?} ({:?}):\n{small}{f:?}\n",
                found.law,
                shrink::cause(&small, &f)
            );
        }
    }
}
