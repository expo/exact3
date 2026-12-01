//! The readers instrument's runs: a short history in the gate, every history and each seed
//! hourly. A history holds when every cell of coverage it meets is listed in `cells.txt`
//! and judged at least its floor's times; a seed is refused by the law it breaks, on an
//! image the refusal names.
use super::*;

const CELLS: &str = include_str!("cells.txt");

/// A second cut judges at most this many images of each cell.
const QUOTA: usize = 16;
/// The initial allowance of through-legs for each first-cut cell.
const THROUGH: usize = 4;

fn history(name: &str) -> History {
    let found = histories().into_iter().find(|h| h.name == name);
    found.unwrap_or_else(|| panic!("no history {name}"))
}

/// Runs `name` under `bounds`, prints its counts and cell table, and fails on any violation
/// not pinned in `findings.txt`.
fn holds(name: &str, bounds: Bounds) -> Counts {
    let (found, counts, line) = reading(&history(name), bounds);
    println!("{line}\n{}", counts.cells.table());
    let failures = compare("readers", &found, &|_| true);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    counts
}

/// The first strict commit of the recovery history, every image of its cut judged by the
/// three readers and the dead-unit mutation, with no second cut.
#[test]
fn a_first_commit_meets_every_law_of_the_three_readers() {
    let bounds = Bounds {
        calls: 1,
        quota: 0,
        through: 0,
        seed: Seed::None,
        drop: None,
    };
    let counts = holds("recovery", bounds);
    assert!(counts.unique >= 17, "{} unique images", counts.unique);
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

/// The bounds of a whole history: every call, every first cut, second cuts by cell.
fn every(seed: Seed) -> Bounds {
    Bounds {
        calls: usize::MAX,
        quota: QUOTA,
        through: THROUGH,
        seed,
        drop: None,
    }
}

/// Every history to its end: each image of each first cut, and second cuts by cell; each
/// cell the history meets is listed, and judged at least its floor's times.
fn whole(name: &str) -> Counts {
    let counts = holds(name, every(Seed::None));
    let short = cells_tests::short(name, &counts.cells, &cells_tests::list(CELLS));
    assert!(short.is_empty(), "{}", short.join("\n"));
    counts
}

#[cfg(all(target_os = "linux", feature = "observe"))]
#[test]
#[ignore = "hourly: store-native-fill-hourly"]
fn fill_cells_keep_the_acknowledged_prefix() {
    let counts = whole("written room");
    let judged = |prefix: &str| {
        counts
            .cells
            .0
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .map(|(_, cell)| cell.judged)
            .sum::<usize>()
    };
    let (first, second) = (judged("first | fill | "), judged("second | fill | "));
    assert!(
        first >= 4 && second > 0,
        "{first} first and {second} second fill images"
    );
    println!("{first} first-cut and {second} second-cut images in fill cells");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_recovery() {
    whole("recovery");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_close_then_a_torn_head() {
    whole("close then a torn head");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_layout() {
    whole("layout");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_short_values_apart() {
    whole("short values apart");
}

#[test]
#[ignore = "hourly: second cuts at the first flush"]
fn the_first_flush_keeps_the_advertised_commit_through_a_second_cut() {
    let bounds = Bounds {
        calls: 2,
        ..every(Seed::None)
    };
    let counts = holds("layout", bounds);
    assert!(counts.second_unique > 0);
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_relocation() {
    whole("relocation");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_sliced_merges() {
    whole("sliced merges");
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn hourly_readers_held_appends() {
    whole("held appends");
}

/// The cell floors refuse a history missing a cell and a cell missing from the list: the
/// recovery history with its last listed cell's images left unjudged fails naming it, and
/// the same run against the list without its first line fails naming that cell.
#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_cells_missing_from_the_run_or_the_list_are_refused() {
    let name = "recovery";
    let list = cells_tests::list(CELLS);
    let mine: Vec<&cells_tests::Listed> = list.iter().filter(|l| l.history == name).collect();
    let (first, last) = (mine[0].cell.clone(), mine[mine.len() - 1].cell.clone());
    let drop = Some(&*String::leak(last.clone()));
    let counts = holds(
        name,
        Bounds {
            drop,
            ..every(Seed::None)
        },
    );
    let short = cells_tests::short(name, &counts.cells, &list);
    let named = format!("{name}: cell \"{last}\" judged 0 times");
    assert!(short.iter().any(|s| s.starts_with(&named)), "{short:#?}");
    println!("a dropped cell refused: {}", short.join("; "));
    let unlisted: Vec<_> = list.into_iter().filter(|l| l.cell != first).collect();
    let short = cells_tests::short(name, &counts.cells, &unlisted);
    let named = format!("{name}: cell \"{first}\" is not listed");
    assert!(short.iter().any(|s| s.starts_with(&named)), "{short:#?}");
    println!("an unlisted cell refused: {}", short.join("; "));
}

/// `seed` over `name`'s first `calls` calls breaks `law` in a group beginning `group`, on
/// an image its reproduction names.
fn refused(name: &str, calls: usize, quota: usize, seed: Seed, law: &str, group: &str) {
    let bounds = Bounds {
        calls,
        quota,
        ..every(seed)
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
fn seeded_writer_that_omits_replayed_commits_is_refused() {
    refused(
        "recovery",
        1,
        0,
        Seed::SlotCommitOnly,
        "writer-commit-disagrees",
        "strict",
    );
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
    refused("recovery", 1, QUOTA, Seed::RetireEarly, law, "second cut");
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
fn seeded_certification_to_the_heads_end_is_refused() {
    super::window_tests::a_certification_names_its_frozen_log_to_its_chains_end();
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_first_job_root_before_its_sync_is_refused() {
    // The first job after a restart writes its root before its run file's sync: a second
    // cut inside that job keeps the root and loses the run file's header.
    let law = "reader-refused";
    refused(
        "relocation",
        1,
        QUOTA,
        Seed::RootBeforeSync,
        law,
        "second cut, first job",
    );
}

#[test]
#[ignore = "hourly: store-native-readers-hourly"]
fn seeded_sweep_that_leaves_a_returned_run_file_is_refused() {
    // A cut between a retired run file's unlink and the directory sync that carries it
    // returns its name; the seeded sweep leaves it.
    let law = "returned-file-left";
    refused("layout", 12, 0, Seed::SweepKeepsRuns, law, "maintain");
}
