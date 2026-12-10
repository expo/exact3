//! The copied kernel's common Chrome comparator (`mismatches` in
//! `kernel/tests/it/browser_cases.rs`) runs 4,223 times in that crate's
//! suite. Each run compares the whole rectangle of every node it names,
//! within 0.01 px, or 1/64 px for calculated grid tracks. Each run is one
//! row of the ledger. This holds `1186/parity-not-lower` (LLP 1186 E11) on
//! those rows: every run the kernel matches, the solvers match.
//!
//! "The kernel matches this run" is read from the kernel's own suite, not
//! recomputed. Its comparator tests refuse every mismatch except a name on
//! `NOT_IN_THE_KERNEL` in `kernel/tests/it/browser_position.rs`, and refuse
//! a name on that list that matches (`check` there). That suite runs hourly
//! with the kernel's copied record (`copied/kernel.toml`). So while that suite passes, the kernel matches every
//! run whose ledger row does not come from `browser_containing_block.tsv`
//! under a listed name. This reads that list from the kernel's source and
//! requires it to name 14 runs, one in each root mode: a 13th or a 15th
//! refusal, or a name with no run, fails here. The ledger's rows are held
//! current by `recorded_geometry_full` (`1186/recorded-geometry`).
use super::*;
use std::collections::BTreeSet;

/// The comparator's runs in the kernel's suite.
const INVOCATIONS: usize = 4223;
/// The runs the kernel's suite expects its comparator to refuse.
const KERNEL_REFUSES: usize = 14;
/// The kernel's fixture whose names its refusal list holds.
const OWED_FILE: &str = "browser_containing_block.tsv";
/// The 130 px clamped image (LLP 1177.005 §3.1).
const CLAMPED_IMAGE: &str = "browser_flex.rs/939/R: an image at max-height";
/// The retired kernel's containing-block refusal list, kept as a frozen record.
const KERNEL_LIST: &str = r#"const NOT_IN_THE_KERNEL: &[&str] = &[
    "inset 0 under translate: the box",
    "inset 0 under translate 0: the box",
    "inset 0 under scale: the box",
    "inset 0 under rotate: the box",
    "inset 0 under transform: the box",
    "inset 0 under filter: the box",
    "inset 0 under backdrop-filter: the box",
];"#;

/// A ported case whose source asserts the whole rectangle of each node it
/// names at the comparator's tolerance. The kernel's max-content test
/// repeats that comparison inline, outside the comparator's runs. A popover
/// port's rectangles are the adapter's top-layer observation, not its source's.
fn compared(entry: &corpus::Entry, case: &Case) -> bool {
    let name = entry.id.split_once('/').unwrap().1;
    entry.file != "browser_max_content.tsv"
        && host::observed_top_layer(name).is_none()
        && matches!(
            case.rule,
            ComparisonRule::Centipixel | ComparisonRule::LayoutUnit
        )
        && case.columns.is_none()
        && case.paint.is_none()
        && case.sticky.is_none()
        && !case.scroll_sizes
        && case.raw_content.is_empty()
        && !case.expected.is_empty()
        && case.expected.iter().all(|(_, edges)| {
            edges[..4].iter().all(Option::is_some) && edges[4..].iter().all(Option::is_none)
        })
}

/// One comparator run as its ledger row records it.
#[derive(Clone)]
struct Run<'a> {
    id: &'a str,
    file: &'a str,
    context: &'static str,
    state: &'a str,
    detail: &'a str,
}

/// The names on the kernel's refusal list, read from its source.
fn owed(source: &str) -> BTreeSet<&str> {
    let (_, list) = source
        .split_once("const NOT_IN_THE_KERNEL: &[&str] = &[")
        .expect("the kernel's owed containing-block list");
    list.split_once("];")
        .unwrap()
        .0
        .split('"')
        .skip(1)
        .step_by(2)
        .collect()
}

/// The listed name a run carries, in either of the fixture's root modes.
fn owed_name<'a>(run: &Run<'a>) -> Option<&'a str> {
    let name = run.id.split_once('/').unwrap().1;
    (run.file == OWED_FILE).then(|| name.strip_suffix(" [static root]").unwrap_or(name))
}

fn kernel_refuses(owed: &BTreeSet<&str>, run: &Run) -> bool {
    owed_name(run).is_some_and(|name| owed.contains(name))
}

/// Exact binary32 agreement on every recorded field meets any source
/// tolerance; a unit agreement is within 1/128 px.
fn agrees(state: &str) -> bool {
    matches!(state, "matched" | "partial" | "derived" | "unit")
}

/// The comparator's runs: each ported case it judges, with its ledger row.
fn runs(ledger: &str) -> Vec<Run<'_>> {
    let class: BTreeMap<&str, (&str, &str)> = ledger
        .lines()
        .skip(1)
        .map(|row| {
            let mut f = row.split('\t');
            (f.next().unwrap(), (f.next().unwrap(), f.next().unwrap()))
        })
        .collect();
    let mut runs = Vec::new();
    for entry in corpus::inventory() {
        let case = match &entry.input {
            corpus::Input::Rust(line) => corpus::rust_case(line),
            corpus::Input::Fixture(line, variant) => corpus::fixture(&entry.file, line, *variant),
            corpus::Input::Generated(..) => continue,
        };
        if !compared(&entry, &case) {
            continue;
        }
        let (&id, &(state, detail)) = class
            .get_key_value(entry.id.as_str())
            .unwrap_or_else(|| panic!("{} has no ledger row", entry.id));
        let file = id.split_once('/').unwrap().0;
        assert_eq!(file, entry.file, "{id}");
        runs.push(Run {
            id,
            file,
            context: engine::context(&case),
            state,
            detail,
        });
    }
    runs
}

/// Runs, runs the kernel matches, of those the solvers match, lower, and of
/// those unsupported, by context.
fn by_context(runs: &[Run], owed: &BTreeSet<&str>) -> BTreeMap<&'static str, [usize; 5]> {
    let mut rows: BTreeMap<&str, [usize; 5]> = BTreeMap::new();
    for run in runs {
        let row = rows.entry(run.context).or_default();
        row[0] += 1;
        if kernel_refuses(owed, run) {
            continue;
        }
        row[1] += 1;
        if agrees(run.state) {
            row[2] += 1;
        } else {
            row[3] += 1;
            row[4] += usize::from(run.state == "unsupported");
        }
    }
    rows
}

/// What `1186/parity-not-lower` forbids, each line naming its runs: a run
/// the kernel matches that the solvers do not (lower) or refuse
/// (unsupported); the clamped image not among the runs the solvers match; a
/// count of runs other than 4,223; and a kernel list that refuses other
/// than 14 runs, one in each root mode for each name. Empty when it holds.
fn forbidden(runs: &[Run], owed: &BTreeSet<&str>) -> Vec<String> {
    let mut wrong = Vec::new();
    if runs.len() != INVOCATIONS {
        let contexts = by_context(runs, owed)
            .iter()
            .map(|(context, row)| format!("{context} {}", row[0]))
            .collect::<Vec<_>>();
        wrong.push(format!(
            "{} comparator runs, not {INVOCATIONS}: {}",
            runs.len(),
            contexts.join(", ")
        ));
    }
    let refused: Vec<&str> = runs
        .iter()
        .filter(|run| kernel_refuses(owed, run))
        .map(|run| run.id)
        .collect();
    if refused.len() != KERNEL_REFUSES {
        wrong.push(format!(
            "the kernel's list refuses {} runs, not {KERNEL_REFUSES}: {}",
            refused.len(),
            refused.join("; ")
        ));
    }
    for name in owed {
        let named = runs.iter().filter(|r| owed_name(r) == Some(name)).count();
        if named != 2 {
            wrong.push(format!(
                "the kernel's list names {name:?}: {named} runs, not one in each root mode"
            ));
        }
    }
    let mut image = None;
    for run in runs.iter().filter(|run| !kernel_refuses(owed, run)) {
        if run.id == CLAMPED_IMAGE {
            image = Some(run);
        }
        if !agrees(run.state) {
            let what = if run.state == "unsupported" {
                "unsupported"
            } else {
                "lower"
            };
            wrong.push(format!(
                "{what}\t{}\t{}\t{}\t{}",
                run.context, run.id, run.state, run.detail
            ));
        }
    }
    match image {
        None => wrong.push(format!(
            "the 130 px clamped image ({CLAMPED_IMAGE}) is not a run the kernel matches"
        )),
        Some(run) if !agrees(run.state) => {
            wrong.push(format!("the 130 px clamped image is {}", run.state))
        }
        Some(_) => {}
    }
    wrong
}

#[test]
fn comparator_invocations_by_context() {
    let ledger = floor::live(&ledger_path());
    let runs = runs(&ledger);
    let owed = owed(KERNEL_LIST);
    println!("context\truns\tkernel\tsolvers\tlower\tunsupported");
    let mut sum = [0; 5];
    for (context, row) in by_context(&runs, &owed) {
        println!("{context}\t{}", row.map(|n| n.to_string()).join("\t"));
        sum = std::array::from_fn(|i| sum[i] + row[i]);
    }
    println!("sum\t{}", sum.map(|n| n.to_string()).join("\t"));
    let image = runs.iter().find(|run| run.id == CLAMPED_IMAGE);
    println!(
        "130 px clamped image ({CLAMPED_IMAGE}): {}",
        image.map_or("absent", |run| run.state)
    );
    let refused: Vec<_> = runs.iter().filter(|r| kernel_refuses(&owed, r)).collect();
    let solved = refused.iter().filter(|run| agrees(run.state)).count();
    println!(
        "the kernel's list names {} cases and refuses {} runs; the solvers agree on {solved}",
        owed.len(),
        refused.len()
    );
    let wrong = forbidden(&runs, &owed);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each seed changes the real runs or the kernel's real list once and goes
/// through `forbidden`, which must refuse it with exactly the lines given.
#[test]
fn seeded_shortfalls_are_refused() {
    let ledger = floor::live(&ledger_path());
    let real = runs(&ledger);
    let owed_list = owed(KERNEL_LIST);
    let matched: Vec<usize> = (0..real.len())
        .filter(|&i| real[i].id != CLAMPED_IMAGE && !kernel_refuses(&owed_list, &real[i]))
        .collect();
    let at = |i: usize, state: &'static str| {
        let mut runs = real.clone();
        runs[i].state = state;
        runs[i].detail = "seeded";
        runs
    };
    let line = |what: &str, run: &Run, state: &str| {
        format!("{what}\t{}\t{}\t{state}\tseeded", run.context, run.id)
    };
    let image = real.iter().position(|r| r.id == CLAMPED_IMAGE).unwrap();
    let (lower, unsupported, dropped) = (matched[0], matched[matched.len() / 2], matched[1]);
    let mut without = real.clone();
    without.remove(dropped);
    let mut contexts = by_context(&real, &owed_list);
    contexts.get_mut(real[dropped].context).unwrap()[0] -= 1;
    let contexts: Vec<_> = contexts
        .iter()
        .map(|(context, row)| format!("{context} {}", row[0]))
        .collect();
    // An eighth name, a real case of the fixture, refuses 16 runs; dropping
    // a name leaves 12.
    let first = "\"inset 0 under translate: the box\",";
    let more = "a ratio sizes against the containing block";
    assert!(KERNEL_LIST.contains(first));
    let longer = KERNEL_LIST.replacen(first, &format!("{first}\n    \"{more}\","), 1);
    let shorter = KERNEL_LIST.replacen(first, "", 1);
    let listed = |source: &str| -> String {
        let owed = owed(source);
        let ids: Vec<&str> = real
            .iter()
            .filter(|r| kernel_refuses(&owed, r))
            .map(|r| r.id)
            .collect();
        format!(
            "the kernel's list refuses {} runs, not {KERNEL_REFUSES}: {}",
            ids.len(),
            ids.join("; ")
        )
    };
    let seeds: [(&str, Vec<Run>, &str, Vec<String>); 6] = [
        (
            "one run made lower",
            at(lower, "differs"),
            KERNEL_LIST,
            vec![line("lower", &real[lower], "differs")],
        ),
        (
            "one run made unsupported",
            at(unsupported, "unsupported"),
            KERNEL_LIST,
            vec![line("unsupported", &real[unsupported], "unsupported")],
        ),
        (
            "the clamped image made to differ",
            at(image, "differs"),
            KERNEL_LIST,
            vec![
                line("lower", &real[image], "differs"),
                "the 130 px clamped image is differs".into(),
            ],
        ),
        (
            "one run dropped from the count",
            without,
            KERNEL_LIST,
            vec![format!(
                "{} comparator runs, not {INVOCATIONS}: {}",
                INVOCATIONS - 1,
                contexts.join(", ")
            )],
        ),
        (
            "a name added to the kernel's list",
            real.clone(),
            longer.as_str(),
            vec![listed(&longer)],
        ),
        (
            "a name dropped from the kernel's list",
            real.clone(),
            shorter.as_str(),
            vec![listed(&shorter)],
        ),
    ];
    for (seed, runs, source, expected) in &seeds {
        let wrong = forbidden(runs, &owed(source));
        println!("{seed}:\n  {}", wrong.join("\n  "));
        assert_eq!(&wrong, expected, "{seed}");
    }
}
