//! The readers instrument's runs: a short history in the gate, every history and each seed
//! hourly. A seed is refused by the law it breaks, on an image the refusal names.
use super::*;

fn history(name: &str) -> History {
    let found = histories().into_iter().find(|h| h.name == name);
    found.unwrap_or_else(|| panic!("no history {name}"))
}

/// Runs `name` under `bounds` and answers its counts; fails on any violation not pinned
/// in `findings.txt`, where second cuts are made on any kind of operation of a writing
/// open that none was made before, and on fewer unique images than `floor` gives, of first
/// cuts and of second cuts.
fn holds(name: &str, bounds: Bounds, floor: [usize; 2]) -> Counts {
    let (found, counts, line) = reading(&history(name), bounds);
    println!("{line}");
    let failures = compare("readers", &found, &|_| true);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let uncut = counts.uncut();
    assert!(
        uncut.is_empty() || bounds.second == 0,
        "{name}: no second cut before {uncut:?}"
    );
    let unique = [counts.unique, counts.second_unique];
    assert!(
        unique[0] >= floor[0] && unique[1] >= floor[1],
        "{name}: {unique:?} unique images of first and second cuts, under the floor {floor:?}"
    );
    counts
}

/// The first strict commit of the recovery history, every image of its cut judged by the
/// three readers and the dead-unit mutation, with no second cut.
#[test]
fn a_first_commit_meets_every_law_of_the_three_readers() {
    let bounds = Bounds {
        calls: 1,
        second: 0,
        seed: Seed::None,
    };
    holds("recovery", bounds, [17, 0]);
}

/// The findings file pins nothing: every instrument's law holds on the tree.
#[test]
fn the_findings_file_pins_nothing() {
    for instrument in ["readers", "images", "errors", "masks"] {
        let pins: Vec<_> = (pinned(instrument).iter())
            .map(|p| format!("{} | {} | {}", p.law, p.group, p.reproduction))
            .collect();
        assert!(pins.is_empty(), "{instrument} pins {pins:#?}");
    }
}

/// Every history to its end: first cuts of every image, and second cuts by the sample
/// `Bounds::second` states, one in 256 by digest. A history's floors are its unique images
/// on this tree less a margin for the sample, which random identities move from run to run.
fn whole(name: &str, floor: [usize; 2]) {
    let bounds = Bounds {
        calls: usize::MAX,
        second: 256,
        seed: Seed::None,
    };
    holds(name, bounds, floor);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_recovery() {
    whole("recovery", [540, 1_650]);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_close_then_a_torn_head() {
    whole("close then a torn head", [90, 1_700]);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_layout() {
    whole("layout", [16_500, 17_500]);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_relocation() {
    // A restarted leg's first slice now stages spares, so its second cuts no longer fall
    // inside the first job's own operations (a run file's write and sync, the root and
    // its head): 60,494 unique second-cut images where a leg that began with the job
    // made 78,720. First cuts still cut every operation of every job.
    whole("relocation", [30_000, 60_000]);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_sliced_merges() {
    whole("sliced merges", [26_000, 21_000]);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_held_appends() {
    whole("held appends", [86_000, 10_500]);
}

/// `seed` over `name`'s first `calls` calls breaks `law` in a group beginning `group`, on
/// an image its reproduction names.
fn refused(name: &str, calls: usize, second: u64, seed: Seed, law: &str, group: &str) {
    let bounds = Bounds {
        calls,
        second,
        seed,
    };
    let (found, _, line) = reading(&history(name), bounds);
    let hit = (found.iter()).find(|v| v.law == law && v.group.starts_with(group));
    let hit = hit.unwrap_or_else(|| panic!("{seed:?} is not refused by {law}: {line}"));
    assert!(
        hit.reproduction.contains(" image "),
        "the refusal names no image: {}",
        hit.reproduction
    );
    println!(
        "{seed:?} refused: {} | {} | {} | {}\n{line}",
        hit.law, hit.group, hit.reproduction, hit.detail
    );
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_reader_past_its_head_is_refused() {
    let law = "synced-past-barrier";
    refused("recovery", 1, 0, Seed::ReaderPastHead, law, "strict");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_sweep_of_a_named_file_is_refused() {
    let law = "named-file-missing";
    refused("recovery", 1, 0, Seed::SweepNamed, law, "strict");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_damage_to_a_live_unit_is_refused() {
    let law = "dead-unit-changed";
    refused("recovery", 1, 0, Seed::LiveUnit, law, "strict");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_recovery_that_retires_early_is_refused() {
    let law = "writer-refused";
    refused("recovery", 1, 256, Seed::RetireEarly, law, "second cut");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_unlink_before_its_head_is_refused() {
    // The head the cut keeps names a run file the seeded unlink removed.
    let law = "synced-refused";
    refused("layout", 6, 0, Seed::UnlinkBeforeHead, law, "maintain");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_sweep_that_leaves_a_returned_run_file_is_refused() {
    // A cut between a retired run file's unlink and the directory sync that carries it
    // returns its name; the seeded sweep leaves it.
    let law = "returned-file-left";
    refused("layout", 12, 0, Seed::SweepKeepsRuns, law, "maintain");
}
