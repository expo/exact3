//! Every generated table of the comparison, the place that checks it and the one
//! comparison it is checked by. A table that counts differing cases holds every line of
//! every case it counts: a count is never pinned without the detail it counts.
use super::generated::{record, Tally};
use super::ledger::check_ledger;

/// The one comparison a table is checked by. Each holds every difference past the unit
/// of every case the table counts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Check {
    /// `Tally::check`: each differing case named by a work-list row's family and counted
    /// there, the row's digest of its cases' lines, and on the default catalogue each
    /// line against the record (`work-list-cases.tsv.gz`).
    WorkList,
    /// `check_ledger`: the recorded file line for line, a line a case with all its
    /// differences.
    Ledger,
    /// `check_reply_ledger`: the reply ledger line for line, by plan and schedule.
    Replies,
}

/// A table: a tally's name or a recorded file, the file and function that check it,
/// and how.
struct Table {
    name: &'static str,
    file: &'static str,
    function: &'static str,
    check: Check,
}

const fn table(name: &'static str, file: &'static str, function: &'static str) -> Table {
    Table {
        name,
        file,
        function,
        check: Check::WorkList,
    }
}

const fn ledger(name: &'static str, file: &'static str, function: &'static str) -> Table {
    Table {
        name,
        file,
        function,
        check: Check::Ledger,
    }
}

const TABLES: &[Table] = &[
    table(
        "matrix",
        "matrix.rs",
        "every_admitted_property_on_every_node_kind_and_parent_matches_the_current_engine",
    ),
    table(
        "absolute",
        "absolute.rs",
        "absolutely_positioned_boxes_lay_out_alike_in_both_engines",
    ),
    table(
        "button-boxes",
        "buttons.rs",
        "pressables_without_a_destination_lay_out_alike_in_both_engines",
    ),
    table(
        "gap-columns",
        "columns.rs",
        "automatic_columns_with_gaps_lay_out_alike_in_both_engines",
    ),
    table(
        "edits",
        "edits.rs",
        "edits_that_change_a_containers_children_match_the_current_engine_and_a_cold_build",
    ),
    table(
        "fit-content",
        "fit.rs",
        "containers_that_size_to_their_content_lay_out_alike_in_both_engines",
    ),
    table("lines", "lines.rs", "flex_lines"),
    table("wrapped-lines", "lines.rs", "wrapping"),
    table("alignment-lines", "lines.rs", "alignment"),
    table("padded-lines", "lines.rs", "padding"),
    table("border-lines", "lines.rs", "borders"),
    table("bounded-lines", "lines.rs", "bounds"),
    table("item-alignment-lines", "lines.rs", "item_alignment"),
    table("percentage-lines", "lines.rs", "percentages"),
    table(
        "large-lines",
        "lines.rs",
        "large_shrinking_shares_are_compared_at_their_published_precision",
    ),
    table(
        "styled-measurer",
        "measured.rs",
        "admitted_text_measures_alike_under_a_measurer_that_sees_style",
    ),
    table(
        "shrinking-text",
        "shrink.rs",
        "three_measured_items_that_shrink_stay_within_one_unit",
    ),
    table(
        "style-statics",
        "style_values.rs",
        "generated_style_values_publish_the_same_scene_in_both_engines",
    ),
    table(
        "style-values",
        "style_values.rs",
        "generated_style_values_publish_the_same_scene_in_both_engines",
    ),
    table(
        "roots",
        "roots.rs",
        "a_root_filling_the_viewport_publishes_the_same_scene_in_both_engines",
    ),
    table(
        "theme",
        "themes.rs",
        "fixed_theme_colours_publish_the_same_scene_in_both_engines",
    ),
    ledger(
        "ledger.tsv",
        "ledger.rs",
        "host_comparison_matches_its_ledger",
    ),
    ledger(
        "ledger-native.tsv",
        "ledger.rs",
        "host_comparison_matches_its_ledger",
    ),
    ledger(
        "ledger-fields.tsv",
        "ledger.rs",
        "host_comparison_matches_its_ledger",
    ),
    ledger(
        "ledger-images.tsv",
        "ledger.rs",
        "host_comparison_matches_its_ledger",
    ),
    ledger(
        "properties.tsv",
        "properties.rs",
        "every_schema_property_agrees_on_each_node_kind",
    ),
    ledger("property-column-sums.tsv", "properties.rs", "table"),
    ledger(
        "app-styles.tsv",
        "app_styles.rs",
        "every_app_style_field_has_a_count_of_whole_plans",
    ),
    ledger(
        "browser.tsv",
        "browser.rs",
        "recorded_browser_cases_class_as_their_ledger_says",
    ),
    ledger(
        "calls.tsv",
        "calls.rs",
        "each_function_agrees_with_the_current_engine_as_recorded",
    ),
    ledger(
        "roots.tsv",
        "roots.rs",
        "a_root_filling_the_viewport_publishes_the_same_scene_in_both_engines",
    ),
    ledger(
        "themes.tsv",
        "themes.rs",
        "fixed_theme_colours_publish_the_same_scene_in_both_engines",
    ),
    Table {
        name: "replies-ledger.tsv",
        file: "strict.rs",
        function: "check_reply_ledger",
        check: Check::Replies,
    },
];

/// Recorded files read where nothing is checked against them: the work list and its
/// record by `Tally::compare` and its classes, the admission records of the cases equal
/// on main, the census and oracle inputs, the awaited record, and seeds.
const READS: &[(&str, &str, &str)] = &[
    ("work-list.tsv", "generated.rs", "compare"),
    ("work-list-cases.tsv.gz", "generated.rs", "record"),
    ("work-list-cases-native.tsv.gz", "generated.rs", "record"),
    (
        "work-list.tsv",
        "browser.rs",
        "every_work_list_class_rests_on_what_it_names",
    ),
    ("equal-main.tsv", "generated.rs", "compare"),
    (
        "equal-main.tsv",
        "generated.rs",
        "a_case_no_longer_admitted_or_a_difference_off_the_work_list_is_refused",
    ),
    (
        "equal-matrix.tsv",
        "matrix.rs",
        "every_admitted_property_on_every_node_kind_and_parent_matches_the_current_engine",
    ),
    ("census.tsv", "ledger.rs", "plan_census"),
    ("census-native.tsv", "ledger.rs", "plan_census"),
    ("census-fields.tsv", "ledger.rs", "plan_census"),
    ("census-images.tsv", "ledger.rs", "plan_census"),
    ("programs.tsv", "ledger.rs", "ledger"),
    ("awaited.tsv", "differences.rs", "check"),
    ("awaited.tsv", "words.rs", "intrinsic"),
    (
        "calls.tsv",
        "calls.rs",
        "a_function_exchanged_for_another_is_refused",
    ),
    (
        "calls.tsv",
        "calls.rs",
        "a_program_refused_at_admission_is_no_case",
    ),
    (
        "properties.tsv",
        "properties.rs",
        "a_property_agrees_only_with_cases_that_ran",
    ),
];

/// The comparison's sources, each by file name, outside this file.
fn sources() -> Vec<(String, String)> {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut out = vec![(
        "comparison.rs".to_owned(),
        std::fs::read_to_string(tests.join("comparison.rs")).unwrap(),
    )];
    let mut pending = vec![tests.join("comparison")];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                pending.push(path);
            } else if name.ends_with(".rs") && name != "tables.rs" {
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// What a source does with a table, at its file and function.
#[derive(Debug, PartialEq)]
enum Use {
    /// A tally checked by `Tally::check`, by its name.
    Checks(String),
    /// A recorded file included.
    Reads(String),
    /// A tally's differing cases counted outside `Tally::compare`.
    Counts,
}

/// Every use in `sources`, as (use, file, function): the function is the last `fn`
/// declared above it.
fn uses(sources: &[(String, String)]) -> Vec<(Use, String, String)> {
    let mut out = vec![];
    for (file, text) in sources {
        let mut function = String::new();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            if let Some(at) = code.find("fn ") {
                let head = &code[..at];
                if head.is_empty() || head.ends_with("pub ") || head.ends_with(") ") {
                    let name: String = code[at + 3..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    function = name;
                }
            }
            // A tally's check names its table in the call, or first on the next line.
            let next = lines.get(i + 1).map_or("", |l| l.trim_start());
            let mut rest = code.to_owned();
            if rest.ends_with(".check(") && next.starts_with('"') {
                rest.push_str(next);
            }
            let mut rest = rest.as_str();
            while let Some(at) = rest.find(".check(\"") {
                let name = &rest[at + 8..];
                let name = &name[..name.find('"').unwrap()];
                out.push((Use::Checks(name.into()), file.clone(), function.clone()));
                rest = &rest[at + 8..];
            }
            for include in ["include_str!(\"", "include_bytes!(\""] {
                let mut rest = code;
                while let Some(at) = rest.find(include) {
                    let path = &rest[at + include.len()..];
                    let path = &path[..path.find('"').unwrap()];
                    let name = path.rsplit('/').next().unwrap();
                    if name.ends_with(".tsv") || name.ends_with(".tsv.gz") {
                        out.push((Use::Reads(name.into()), file.clone(), function.clone()));
                    }
                    rest = &rest[at + include.len()..];
                }
            }
            if code.contains(".differ.len()") || code.contains(".differ.is_empty()") {
                out.push((Use::Counts, file.clone(), function.clone()));
            }
        }
    }
    out
}

/// The uses that are not as the tables name them: each table checked once, where its
/// row says and by its comparison; each recorded file read only where a row or a read
/// names it; and a tally's differing cases counted only where a work-list table is
/// checked.
fn unnamed(sources: &[(String, String)]) -> Vec<String> {
    let mut wrong = vec![];
    let mut checked = vec![0usize; TABLES.len()];
    let body = |file: &str, function: &str| -> String {
        let text = &sources.iter().find(|(f, _)| f == file).unwrap().1;
        let at = text.find(&format!("fn {function}(")).unwrap_or(text.len());
        let end = text[at..].find("\n}\n").map_or(text.len(), |e| at + e);
        text[at..end].to_owned()
    };
    for (found, file, function) in uses(sources) {
        let at = |t: &Table| t.file == file && t.function == function;
        match &found {
            Use::Checks(name) => match TABLES.iter().position(|t| t.name == name && at(t)) {
                Some(i) if TABLES[i].check == Check::WorkList => checked[i] += 1,
                _ => wrong.push(format!("{name}: checked in {file}::{function}, unnamed")),
            },
            Use::Reads(name) => {
                let read = READS
                    .iter()
                    .any(|r| (r.0, r.1, r.2) == (name, &file, &function));
                match TABLES.iter().position(|t| t.name == name && at(t)) {
                    Some(i) => {
                        let call = match TABLES[i].check {
                            Check::Ledger => "check_ledger(",
                            Check::Replies => "ledger_problems(",
                            Check::WorkList => ".check(",
                        };
                        if body(&file, &function).contains(call) {
                            checked[i] += 1;
                        } else {
                            wrong
                                .push(format!("{name}: read in {file}::{function}, not by {call}"));
                        }
                    }
                    None if read => {}
                    None => wrong.push(format!("{name}: read in {file}::{function}, unnamed")),
                }
            }
            Use::Counts => {
                let named = TABLES.iter().any(|t| t.check == Check::WorkList && at(t))
                    || file == "generated.rs";
                if !named {
                    wrong.push(format!(
                        "a tally's differing cases counted in {file}::{function}"
                    ));
                }
            }
        }
    }
    for (t, n) in TABLES.iter().zip(checked) {
        if n != 1 {
            wrong.push(format!(
                "{}: checked {n} times, named once in {}::{}",
                t.name, t.file, t.function
            ));
        }
    }
    wrong
}

/// A line's last coordinate past the unit moved by two units, where the line holds one.
fn moved(line: &str) -> Option<String> {
    let at = line.rfind("core ")? + 5;
    let digits = line[at..]
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .map_or(line.len(), |end| at + end);
    let value: f64 = line[at..digits].parse().ok()?;
    Some(format!(
        "{}{:?}{}",
        &line[..at],
        value + 2. / 64.,
        &line[digits..]
    ))
}

const LATER: &str = " | open\tnode 999 y: core 1.0, interim 3.0";

/// The two seeds of a table's lines: in the first case that differs at more than one
/// place (else the first that differs, else the first line), its last coordinate moved
/// and a later difference added.
fn seeded(lines: &[String]) -> Vec<(usize, String)> {
    let differing = |l: &&String| l.contains("core ");
    let later = |l: &&String| l.rsplit(" | ").next().is_some_and(|p| p.contains("core "));
    let at = (lines.iter().position(|l| l.contains(" | ") && later(&l)))
        .or_else(|| lines.iter().position(|l| differing(&l)))
        .unwrap_or(0);
    let Some(line) = lines.get(at) else {
        return vec![];
    };
    let mut seeds: Vec<_> = moved(line).map(|m| (at, m)).into_iter().collect();
    seeds.push((at, format!("{line}{LATER}")));
    seeds
}

/// What each table's own comparison makes of its seeds: for each seed, whether it was
/// refused. A work-list table's lines are its record; a seed is run through
/// `Tally::compare`, where a table no case of which differs is given one.
fn refusals(t: &Table) -> Vec<(String, bool)> {
    let mut out = vec![];
    match t.check {
        Check::WorkList => {
            let prefix = format!("{}\t", t.name);
            let record = record();
            let lines: Vec<String> = (record.lines())
                .filter_map(|l| l.strip_prefix(&prefix))
                .map(String::from)
                .collect();
            let mut seeds = seeded(&lines);
            if lines.is_empty() {
                seeds = vec![(0, format!("seeded\topen\tnode 1 y: core 1.0, interim 3.0"))];
            }
            let refuses = |differ: Vec<String>, seed: &str| {
                let mut tally = Tally::default();
                tally.differ = differ;
                let failures = tally.compare(t.name, 0);
                failures.iter().any(|f| f.contains(seed))
            };
            let mut tally = Tally::default();
            tally.differ = lines.clone();
            let base = tally.compare(t.name, 0);
            let off = base.iter().filter(|f| !f.contains("was equal on main"));
            assert_eq!(off.count(), 0, "{}: its record {base:?}", t.name);
            for (at, seed) in seeds {
                let mut differ = lines.clone();
                match differ.get_mut(at) {
                    Some(line) => *line = seed.clone(),
                    None => differ.push(seed.clone()),
                }
                out.push((seed.clone(), refuses(differ, &seed)));
            }
        }
        Check::Ledger | Check::Replies => {
            let recorded = recorded(t.name);
            let lines: Vec<String> = recorded.lines().map(String::from).collect();
            for (at, seed) in seeded(&lines) {
                let mut changed = lines.clone();
                changed[at] = seed.clone();
                let changed = changed.join("\n") + "\n";
                let refused = match t.check {
                    Check::Ledger => check_ledger(&changed, recorded).is_err(),
                    _ => !super::replies::strict::ledger_problems(&changed, recorded).is_empty(),
                };
                out.push((seed, refused));
            }
        }
    }
    out
}

fn recorded(name: &str) -> &'static str {
    match name {
        "ledger.tsv" => include_str!("../ledger.tsv"),
        "ledger-native.tsv" => include_str!("../ledger-native.tsv"),
        "ledger-fields.tsv" => include_str!("../ledger-fields.tsv"),
        "ledger-images.tsv" => include_str!("../ledger-images.tsv"),
        "properties.tsv" => include_str!("../properties.tsv"),
        "property-column-sums.tsv" => include_str!("../property-column-sums.tsv"),
        "app-styles.tsv" => include_str!("../app-styles.tsv"),
        "browser.tsv" => include_str!("../browser.tsv"),
        "calls.tsv" => include_str!("../calls.tsv"),
        "roots.tsv" => include_str!("roots.tsv"),
        "themes.tsv" => include_str!("themes.tsv"),
        "replies-ledger.tsv" => include_str!("../replies-ledger.tsv"),
        _ => panic!("{name} is no recorded table"),
    }
}

/// Every generated table is named with the one place and the one comparison that check
/// it, read from the sources: a table checked or a recorded file read anywhere the list
/// does not name, a table checked by another comparison, and a tally's differing cases
/// counted outside it each fail. Seeds: a second check of a named table, a table the list
/// lacks, a recorded file read elsewhere and a count of differing cases elsewhere.
#[test]
fn every_generated_table_is_checked_once_by_its_comparison() {
    let sources = sources();
    assert_eq!(unnamed(&sources), Vec::<String>::new());
    for seed in [
        "fn elsewhere() {\n    tally.check(\"matrix\", 0);\n}\n",
        "fn elsewhere() {\n    tally.check(\"unlisted\", 0);\n}\n",
        "fn elsewhere() {\n    let l = include_str!(\"../ledger.tsv\");\n}\n",
        "fn elsewhere() {\n    assert_eq!(tally.differ.len(), 3);\n}\n",
    ] {
        let mut sources = sources.clone();
        sources.push(("seeded.rs".into(), seed.into()));
        assert_eq!(unnamed(&sources).len(), 1, "{seed}");
    }
}

/// Seeds through each table's own comparison, as the suite runs it: in a case that
/// already differs, the last coordinate moved by two units, and a later difference
/// added, are each refused. A table none of whose cases differ is given one, which is
/// refused.
#[test]
fn a_later_difference_in_a_differing_case_fails_its_tables_check() {
    let mut missed = vec![];
    for t in TABLES {
        let seeds = refusals(t);
        assert!(!seeds.is_empty(), "{}: no seed", t.name);
        for (seed, refused) in seeds {
            if !refused {
                missed.push(format!("{}: {seed}", t.name));
            }
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn a_seed_moves_the_last_coordinate_and_adds_a_later_difference() {
    let line = "a\topen\tnode 1 y: core 2.0, interim 3.0 | open\tnode 2 y: core 4.5, interim 3.0";
    assert_eq!(
        moved(line).unwrap(),
        "a\topen\tnode 1 y: core 2.0, interim 3.0 | open\tnode 2 y: core 4.53125, interim 3.0"
    );
    let lines = vec!["b\tequal".to_string(), line.to_string()];
    let seeds = seeded(&lines);
    assert_eq!(seeds.len(), 2);
    assert_eq!(seeds[1], (1, format!("{line}{LATER}")));
}
