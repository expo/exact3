//! The checks of `1186/bounded-runs`: the readings of the trees, the seeded defects read
//! in a release build, and the verdict's fixtures.
use super::*;

#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn longest_run_between_checkpoints() {
    refuse_a_debug_build();
    let awaited = awaited(AWAITED);
    let mut failures = vec![];
    let (mut disturbed, mut again) = (0, 0);
    for tree in Tree::ALL {
        let runs = runs(tree);
        let passes = runs[0].passes - 1;
        let count = |run: &Run| (0..passes).filter(|r| run.disturbed(*r)).count();
        let of_tree: usize = runs.iter().map(count).sum();
        let unread: usize = runs.iter().map(Run::unread).sum();
        println!(
            "QUIET {} read in {passes} passes and a cold one, {of_tree} of {} readings \
             disturbed, {unread} past the bound that the kernel can have carried",
            tree.name(),
            runs.len() * passes
        );
        disturbed += of_tree;
        again += passes - READINGS;
        for (site, (run, count)) in longest(&runs) {
            let over = runs
                .iter()
                .filter(|r| r.at.site == site && r.exceeds(BOUND as f64))
                .count();
            println!(
                "RUN {} {site} longest {} (cheapest reading {}) of {count} runs, {over} past the bound",
                tree.name(),
                run.most(),
                run.least()
            );
        }
        for run in runs.iter().filter(|r| r.exceeds(BOUND as f64)) {
            let key = format!("{}.{}", tree.name(), run.at);
            let state = awaited.get(&key).map_or("unnamed", |_| "named");
            let over = (0..run.passes).filter(|r| run.past(*r, BOUND as f64));
            let asked = over.map(|r| run.readings[r].asked).min().unwrap();
            println!(
                "PAST {key} {} (cheapest reading {}) {state}, asked {asked}, {} after",
                run.most(),
                run.least(),
                run.after
            );
        }
        failures.extend(verdict(tree, &runs, &awaited));
    }
    println!("DISTURBED {disturbed} readings, {again} passes read again");
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// A solver with its checkpoints removed is refused on the paragraph and on the grid,
/// whether or not the tree has an awaited run.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn seeded_frame_without_checkpoints_is_refused() {
    refuse_a_debug_build();
    let awaited = awaited(AWAITED);
    for (tree, site) in [
        (Tree::Paragraph, Site::Frame("block", "layout")),
        (Tree::DenseGrid, Site::Frame("grid", "layout")),
    ] {
        let seeded = seeded(tree, Seed::Unyielding);
        let failures = verdict(tree, &seeded, &awaited);
        let key = format!("{}.{site} ", tree.name());
        assert!(
            failures.iter().any(|f| f.starts_with(&key)),
            "{key} the seed passes: {failures:?}"
        );
        println!(
            "SEED {key}{} instructions refused",
            longest(&seeded)[&site].0.most()
        );
    }
}

/// A cancelled layout whose frames are costly to drop is refused where a host meets the
/// cost: at the release that drops a frame before a poll, and, with nothing reclaimed, at
/// the job's drop.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn seeded_release_and_drop_are_refused() {
    refuse_a_debug_build();
    let awaited = awaited(AWAITED);
    for (seed, site) in [(Seed::Release, Site::Release), (Seed::Drop, Site::Drop)] {
        let seeded = seeded(Tree::Release, seed);
        let failures = verdict(Tree::Release, &seeded, &awaited);
        let key = format!("release.{site} ");
        assert!(
            failures.iter().any(|f| f.starts_with(&key)),
            "{key} the seed passes: {failures:?}"
        );
        println!(
            "SEED {key}{} instructions refused",
            longest(&seeded)[&site].0.most()
        );
    }
}

/// A run of a first layout's `block.layout` frame from its readings, each instructions
/// and system time, as `fold` names it.
fn sampled(node: u32, step: usize, readings: &[(u64, u64)]) -> Run {
    let node = NodeKey {
        index: node,
        generation: 0,
    };
    let quiet = Sample {
        instructions: 1,
        ..Sample::default()
    };
    let reading = |&(instructions, system): &(u64, u64)| {
        let mut runs = vec![(quiet, Site::Frame("block", "layout"), Some(node)); step];
        runs[step - 1].0 = Sample {
            instructions,
            system,
            ..Sample::default()
        };
        (runs, usize::MAX)
    };
    *fold(&readings.iter().map(reading).collect::<Vec<_>>())
        .last()
        .unwrap()
}

/// The same run with no system time: every reading undisturbed.
fn fixture(node: u32, step: usize, readings: [u64; READINGS]) -> Run {
    sampled(node, step, &readings.map(|instructions| (instructions, 0)))
}

/// The seeded defect is judging the cheapest reading: a run past the bound on one
/// reading in four is refused.
#[test]
fn a_run_is_judged_on_every_reading() {
    let unlisted = BTreeMap::new();
    let once = fixture(7, 1, [1_200_000, 900_000, 900_000, 900_000]);
    assert_eq!((once.least(), once.most()), (900_000, 1_200_000));
    let failures = verdict(Tree::DenseGrid, &[once], &unlisted);
    assert!(failures[0].contains("no entry names this run"));
    let always = fixture(7, 1, [1_010_000; READINGS]);
    assert_eq!(verdict(Tree::DenseGrid, &[always], &unlisted).len(), 1);
    // The bound is the bound: 1,000,000 on every reading is inside it, and one more
    // instruction on one reading is past it.
    let inside = fixture(7, 1, [BOUND; READINGS]);
    assert!(verdict(Tree::DenseGrid, &[inside], &unlisted).is_empty());
    let over = fixture(7, 1, [BOUND + 1, 900_000, 900_000, 900_000]);
    assert_eq!(verdict(Tree::DenseGrid, &[over], &unlisted).len(), 1);
}

/// One cause, and one entry of it named `key`.
fn one_entry(key: &str, run: u64) -> BTreeMap<String, Awaited> {
    witnessed_entry(key, run, "block", 0)
}

/// The same, with the cause's witness and the bytes a `block` witness asks for.
fn witnessed_entry(key: &str, run: u64, witness: &str, asked: u64) -> BTreeMap<String, Awaited> {
    awaited(&format!(
        "[causes]\ngrowth = {{ reason = \"r\", until = \"u\", witness = \"{witness}\" }}\n[runs]\n\"{key}\" = {{ run = {run}, asked = {asked}, cause = \"growth\" }}\n"
    ))
}

/// An entry excuses the run it names and no other. The seeded defect is a second run
/// past the bound at the same site: at another box, at another step of the same box, and
/// on another tree.
#[test]
fn an_awaited_entry_excuses_only_its_run() {
    let key = "list.block.layout pass 1 box 7169 step 2";
    let awaited = one_entry(key, 1_904_024);
    assert_eq!(awaited[key].run, 1_904_024);
    let named = fixture(7169, 2, [1_904_024; READINGS]);
    assert!(verdict(Tree::List, &[named], &awaited).is_empty());
    for other in [
        fixture(7170, 2, [1_800_000; READINGS]),
        fixture(7169, 3, [1_800_000; READINGS]),
    ] {
        let failures = verdict(Tree::List, &[named, other], &awaited);
        assert!(
            failures.len() == 1 && failures[0].contains("no entry names this run"),
            "{failures:?}"
        );
    }
    assert!(verdict(Tree::Grid, &[named], &awaited)[0].contains("no entry names this run"));
    // The named run grows on one reading or on all, meets the bound, or is gone.
    for (readings, why) in [
        ([1_904_024, 1_904_024, 2_300_000, 1_904_024], "grew"),
        ([2_000_000; READINGS], "grew"),
        ([900_000; READINGS], "delete"),
    ] {
        let failures = verdict(Tree::List, &[fixture(7169, 2, readings)], &awaited);
        assert!(
            failures.len() == 1 && failures[0].contains(why),
            "{failures:?}"
        );
    }
    assert!(verdict(Tree::List, &[], &awaited)[0].contains("names no run"));
}

/// A run whose poll the hash seed chooses is one run a reading among its boxes. The
/// seeded defects are a second run past the bound in one reading and a run at a box
/// outside them.
#[test]
fn a_wandering_entry_excuses_one_run_a_reading() {
    let awaited = one_entry("list.wanders pass 1 boxes 4000..4100", 3_500_000);
    let at = |node, reading: usize, instructions| {
        let mut readings = [10_000; READINGS];
        readings[reading] = instructions;
        fixture(node, 1, readings)
    };
    let each = [0, 1, 2, 3].map(|r| at([4000, 4050, 4051, 4100][r], r, 3_500_000));
    assert!(verdict(Tree::List, &each, &awaited).is_empty());
    for extra in [at(4060, 1, 3_500_000), at(4101, 2, 3_500_000)] {
        let failures = verdict(Tree::List, &[&each[..], &[extra]].concat(), &awaited);
        assert!(
            failures.len() == 1 && failures[0].contains("no entry names this run"),
            "{failures:?}"
        );
    }
    let grew = verdict(Tree::List, &[at(4000, 0, 4_200_000)], &awaited);
    assert!(grew.len() == 1 && grew[0].contains("grew"), "{grew:?}");
    assert!(verdict(Tree::List, &[], &awaited)[0].contains("delete"));
}

fn root_step(runs: &[Run]) -> (&'static str, Run) {
    let key = "word.block.layout pass 1 box 0 step 1";
    let named = |run: &&Run| format!("word.{}", run.at) == key;
    (
        key,
        *runs.iter().find(named).expect("the root's first step"),
    )
}

/// The seeded defect is a run whose own cost varies between passes: the root's first
/// step costs 6,000,000 instructions more on every second pass. They are the run's own
/// and leave the marker as it was, so a dear reading is judged and the run is refused.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_run_whose_own_cost_varies_is_refused() {
    refuse_a_debug_build();
    let second = |pass: usize| [Seed::None, Seed::Costly][pass % 2];
    let runs = passes(Tree::Word, second);
    let (key, run) = root_step(&runs);
    let dear = (1..run.passes).step_by(2).filter(|p| !run.disturbed(*p));
    assert!(dear.count() > 0, "no dear reading is undisturbed: {run:?}");
    let failures = verdict(Tree::Word, &runs, &awaited(AWAITED));
    let refused = |f: &String| f.starts_with(key) && f.contains("no entry names this run");
    assert!(failures.iter().any(refused), "{failures:?}");
    println!(
        "SEED {key} {} instructions on a second pass, {} on a first, refused",
        run.most(),
        run.least()
    );
}

/// The seeded defect is kernel work alone: on three of the first four passes the root's
/// first step touches 512 fresh pages. Those readings are past the bound, and the kernel
/// can have retired all of it in their system time, so they refuse nothing; the tree is
/// read again until the bracket has two undisturbed readings, which give its figure.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_reading_the_kernel_carried_is_read_again_and_refuses_nothing() {
    refuse_a_debug_build();
    let first = |pass: usize| [Seed::Faulting, Seed::None][usize::from(pass >= 3)];
    let runs = passes(Tree::Word, first);
    let (key, run) = root_step(&runs);
    assert!(
        run.passes > READINGS,
        "the tree was not read again: {run:?}"
    );
    for seeded in &run.readings[..3] {
        assert!(seeded.instructions > BOUND);
    }
    assert!((0..3).all(|pass| run.disturbed(pass)), "{run:?}");
    assert!(run.quiet() && run.most() <= BOUND, "{run:?}");
    let failures = verdict(Tree::Word, &runs, &awaited(AWAITED));
    assert!(!failures.iter().any(|f| f.contains(key)), "{failures:?}");
    println!(
        "SEED {key} {} instructions with {} units of system time refuse nothing, read in {} \
         passes and judged at {}",
        run.readings[0].instructions,
        run.readings[0].system - run.own,
        run.passes,
        run.most()
    );
}

/// Every reading is judged by the least it can hold of the run's own instructions. The
/// kernel can have retired a reading's whole excess only at `KERNEL_A_UNIT` a unit of
/// system time above the bracket's own; what it cannot have retired is the run's, and
/// refused. A bracket without two undisturbed readings fails as unquiet, which is not a
/// failure of the bound.
#[test]
fn a_reading_is_judged_by_the_least_the_run_can_have_cost() {
    let unlisted = BTreeMap::new();
    let (cheap, dear, own) = (900_000, 3_000_000, 60);
    // Enough system time for the kernel to have retired all 2,100,000: nothing is known.
    let enough = (dear - cheap) / KERNEL_A_UNIT + 1;
    let carried = [
        (cheap, own),
        (dear, own + enough),
        (cheap, own + 30),
        (cheap, own),
    ];
    let run = sampled(7, 1, &carried);
    assert!(run.disturbed(1) && !run.disturbed(2) && run.unread() == 1);
    assert!(verdict(Tree::DenseGrid, &[run], &unlisted).is_empty());
    // 401 units carry 364,509 instructions at most, and the rest is past the bound.
    for system in [own, own + DISTURBED, own + DISTURBED + 1, own + enough / 2] {
        let short = [(cheap, own), (dear, system), (cheap, own), (cheap, own)];
        let failures = verdict(Tree::DenseGrid, &[sampled(7, 1, &short)], &unlisted);
        assert!(
            failures[0].contains("no entry names this run"),
            "{system}: {failures:?}"
        );
    }
    // Kernel work every pass shows is the bracket's own, and is in the reading judged.
    let every = carried.map(|(instructions, system)| (instructions, system + 20_000));
    assert!(!sampled(7, 1, &every).disturbed(0));
    // A longer reading may hold a unit for each 25,000 of its instructions.
    let long = [
        (50_000_000, own),
        (50_000_000, own + 2_000),
        (50_000_000, own + 2_001),
    ];
    let run = sampled(7, 1, &long);
    assert!(!run.disturbed(1) && run.disturbed(2));
    // One undisturbed reading of all.
    let mut never = [(dear, own + 5_000); PASSES];
    never[0] = (cheap, own);
    for (pass, reading) in never.iter_mut().enumerate().skip(1) {
        reading.1 += 1_000 * pass as u64;
    }
    let failures = verdict(Tree::DenseGrid, &[sampled(7, 1, &never)], &unlisted);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("UNQUIET ") && failures[0].contains("not quiet"));
    assert!(!failures[0].contains("exceed"), "{failures:?}");
}

/// The seeded defect is a step that costs 6,000,000 instructions of its own and also
/// faults on 32 fresh pages, on three passes of the first four. The kernel cannot have
/// retired its instructions in that system time, so the step is refused whatever the
/// other passes read. With 512 pages it could have, which is the rule's limit.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_step_that_burns_and_faults_is_refused() {
    refuse_a_debug_build();
    let first = |pass: usize| [Seed::Both, Seed::None][usize::from(pass >= 3)];
    let runs = passes(Tree::Word, first);
    let (key, _) = root_step(&runs);
    let failures = verdict(Tree::Word, &runs, &awaited(AWAITED));
    let refused = |f: &String| f.starts_with(key) && f.contains("no entry names this run");
    assert!(failures.iter().any(refused), "{failures:?}");
}

/// The seeded defect is a path only a process's first layout takes: 6,000,000
/// instructions in the root's first step, once. A pass read after another never sees it.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_path_only_a_first_layout_takes_is_refused() {
    refuse_a_debug_build();
    let runs = passes(Tree::Word, |_| Seed::First);
    let (key, _) = root_step(&runs);
    let failures = verdict(Tree::Word, &runs, &awaited(AWAITED));
    let refused = |f: &String| f.starts_with(key) && f.contains("no entry names this run");
    assert!(failures.iter().any(refused), "{failures:?}");
}

/// The seeded defect is 6,000,000 instructions in `LayoutJob::start`, a call a host
/// cannot interrupt.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_costly_start_is_refused() {
    refuse_a_debug_build();
    let runs = passes(Tree::Word, |_| Seed::Starting);
    let failures = verdict(Tree::Word, &runs, &awaited(AWAITED));
    let refused = |f: &String| f.starts_with("word.start pass 1 step 1:");
    assert!(failures.iter().any(refused), "{failures:?}");
}

/// The bound is the bound: one undisturbed reading of 1,100,000 in four is refused.
#[test]
fn an_undisturbed_reading_past_the_bound_is_refused() {
    let unlisted = BTreeMap::new();
    let run = fixture(7, 1, [1_100_000, 900_000, 900_000, 900_000]);
    let failures = verdict(Tree::DenseGrid, &[run], &unlisted);
    assert!(
        failures.len() == 1 && failures[0].contains("no entry names this run"),
        "{failures:?}"
    );
}

/// The seeded defect is a step of 1,200,000 instructions at box 4000 that grows no
/// table, on every reading, where the wandering entry awaits a table's growth. The step
/// is refused and so is the entry, which no reading witnesses.
#[test]
fn a_wandering_entry_does_not_excuse_another_run() {
    let key = "list.wanders pass 1 boxes 4000..4100";
    let awaited = witnessed_entry(key, 3_500_000, "block", 1 << 20);
    let step = fixture(4000, 1, [1_200_000; READINGS]);
    let failures = verdict(Tree::List, &[step], &awaited);
    let has = |text: &str| failures.iter().any(|f| f.contains(text));
    assert!(
        has("no entry names this run") && has("delete the awaited entry"),
        "{failures:?}"
    );
    // The poll that grew a table that large is the entry's.
    let mut grew = fixture(4000, 1, [3_500_000; READINGS]);
    let asked = |reading: &mut Sample| reading.asked = 1 << 20;
    grew.readings.iter_mut().for_each(asked);
    assert!(verdict(Tree::List, &[grew], &awaited).is_empty());
}

/// An entry excuses the run its cause makes. The seeded defect, one a kind of witness,
/// is a run that bears an entry's name and is past the bound without showing its cause:
/// no block asked for, another place in its frame, and another call.
#[test]
fn an_entry_excuses_only_a_run_that_shows_its_cause() {
    let key = "list.block.layout pass 1 box 7169 step 2";
    let run = fixture(7169, 2, [1_900_000; READINGS]);
    for (witness, asked) in [
        ("block", 1 << 20),
        ("end", 0),
        ("reply", 0),
        ("drop", 0),
        ("balance", 0),
    ] {
        let awaited = witnessed_entry(key, 1_900_000, witness, asked);
        let failures = verdict(Tree::List, &[run], &awaited);
        assert!(
            failures.len() == 1 && failures[0].contains("no entry names this run"),
            "{witness}: {failures:?}"
        );
    }
    // Each witness, shown, excuses the run.
    let mut shown = run;
    let asked = |reading: &mut Sample| reading.asked = 1 << 20;
    shown.readings.iter_mut().for_each(asked);
    shown.after = 1;
    for (witness, asked) in [("block", 1 << 20), ("end", 0)] {
        let awaited = witnessed_entry(key, 1_900_000, witness, asked);
        assert!(
            verdict(Tree::List, &[shown], &awaited).is_empty(),
            "{witness}"
        );
    }
}
