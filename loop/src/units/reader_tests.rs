use crate::under;
use crate::units::{Unit, Units};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

// Inputs read by the blocking commands that used to rely on another row's declaration.
// Keep this independent of the current unit declarations so removing a path is caught.
const RETAINED: &[(&str, &[&str])] = &[
    ("apple-session-lib", &["apps/apple-alerts", "engine", "scene"]),
    (
        "copied/contract.toml#copy[13]",
        &[
            "contract/cli/tests/fixtures/read-after-write",
            "diag/fixtures/analyze-read-after-assign",
        ],
    ),
    ("copied/kernel.toml#gate_subset[0]", &["vendor/taffy"]),
    ("copied/web.toml#copy[1]", &["kernel/src/bars.rs", "tools/browser/launch.mjs"]),
    ("core-engine-generated", &["apps/caltrain", "engine/cost/fixtures/rows.contract"]),
    ("loop-core-checks", &["owners.toml"]),
    ("loop-day-two", &["owners.toml"]),
    ("loop-followup", &["owners.toml"]),
    ("loop-hourly-artifacts", &["owners.toml"]),
    ("loop-queue-checks", &["owners.toml"]),
    ("loop-queue-regressions", &["owners.toml"]),
    ("loop-receipts", &["owners.toml"]),
    ("loop-revision-checks", &["owners.toml"]),
    ("scene-navigation", &["apps/caltrain"]),
    ("session-cli-gate", &["apps/caltrain", "apps/web-fixture/feed", "tools/browser/launch.mjs"]),
];

fn missing_inputs(units: &Units, paths: &[&str], row: &Unit, inputs: &[&str]) -> Vec<String> {
    let mut missing = Vec::new();
    for input in inputs {
        let mut files = paths.iter().filter(|path| under(path, input)).peekable();
        if files.peek().is_none() {
            missing.push(format!("{}: audit names an absent input {input}", row.id));
        }
        for path in files {
            if !row.paths.iter().any(|prefix| prefix == "." || under(path, prefix))
                || units.reads(row, path, None).is_none()
            {
                missing.push(format!("{}: declare the input {path}", row.id));
            }
        }
    }
    missing
}

#[test]
fn blocking_rows_retain_their_inputs_from_the_pooled_selection() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let listing = crate::process::capture(root, &["git", "ls-files", "-z"], &[], None).unwrap();
    let paths: Vec<_> = listing.split_terminator('\0').collect();
    let retained: BTreeMap<_, _> = RETAINED.iter().copied().collect();
    let mut audited = BTreeSet::new();
    let mut missing = Vec::new();
    let mut retired = 0;
    for row in units.units.iter().filter(|row| row.gate()) {
        let pool: BTreeSet<_> = units
            .selection_packages(row)
            .filter_map(|name| units.inputs.get(name))
            .flatten()
            .collect();
        let outside_own_paths: Vec<_> = pool
            .into_iter()
            .filter(|input| !row.paths.iter().any(|scope| scope == "." || under(input, scope)))
            .collect();
        if !outside_own_paths.is_empty() {
            for path in &paths {
                // Control files have their own projection. This compares the inherited
                // ordinary paths with the actual new row projection.
                if crate::receipt::partial(path) || crate::units::file_unit(path).is_some() {
                    continue;
                }
                let selected_by_pool = outside_own_paths.iter().any(|prefix| {
                    if prefix.as_str() == "." {
                        !matches!(*path, "pieces.toml" | "owners.toml")
                    } else {
                        under(path, prefix)
                    }
                });
                if selected_by_pool && units.reads(row, path, None).is_none() {
                    retired += 1;
                    if retained
                        .get(row.id.as_str())
                        .is_some_and(|inputs| inputs.iter().any(|input| under(path, input)))
                    {
                        missing.push(format!("{}: pooling used to select {path}", row.id));
                    }
                }
            }
        }
        if let Some(inputs) = retained.get(row.id.as_str()) {
            missing.extend(missing_inputs(&units, &paths, row, inputs));
            audited.insert(row.id.as_str());
        }
    }
    assert!(retired > 0, "at least one row used to inherit an unread input");
    assert_eq!(audited, retained.keys().copied().collect());
    assert!(missing.is_empty(), "{}", missing.join("\n"));

    let row = units.units.iter().find(|r| r.id == "session-cli-gate").unwrap();
    let feed = "apps/web-fixture/feed";
    let mut without_feed = row.clone();
    without_feed.paths.retain(|input| !under("apps/web-fixture/feed/app.contract", input));
    let seed = missing_inputs(&units, &paths, &without_feed, &[feed]);
    assert!(seed.contains(&format!("{}: declare the input {feed}/app.contract", row.id)));

    let parser = "piece-table/src/lib.rs";
    let selection = units.select(&[parser.into()].into(), |_| false, false, None);
    assert!(selection.widened.is_none());
    assert!(selection
        .gate
        .iter()
        .any(|i| units.units[*i].package_names().any(|p| p == "exact-piece-table")));
}

#[test]
fn timing_reader_must_name_each_file_exactly() {
    let repo = crate::tests::Repo::new();
    let file = "loop/tables/units/timing-reader.toml";
    for path in crate::hourly::timings::DATA {
        repo.write(path, "");
        let check = format!("test -s ./{path}");
        let declare = |check: &str, paths: &str| {
            repo.write(file, &format!("check = {check:?}\ngate = false\npaths = [{paths}]\n"));
        };
        let refusal = || {
            let Err(reason) = Units::load(repo.directory.path(), None) else {
                panic!("timing-reader accepted a reference to {path} without its exact path");
            };
            assert_eq!(reason, format!("timing-reader: name {path} exactly in paths"));
            println!("{reason}");
        };

        declare(&check, r#""loop""#);
        refusal();

        let spelling = path.replace('/', "//");
        declare("true", &format!("{spelling:?}"));
        refusal();

        declare(&check, &format!(r#""loop", {path:?}"#));
        assert!(Units::load(repo.directory.path(), None).is_ok());
    }
}
