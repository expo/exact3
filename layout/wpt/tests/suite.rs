use crate::{
    document, evaluate, floor, input,
    input::Files,
    replay::{browser, replay},
    Font, Outcome,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

fn ledger_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ledger.tsv")
}
fn browser_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("browser.tsv")
}
const BROWSER: &str = include_str!("../browser.tsv");
const BROWSER_HEADER: &str = "file\tbrowser\tharness-tests\tcalls\n";
const HEADER: &str =
    "directory\tselected\tmatched\tdiffers\tunsupported\trefused\ttrapped\tmatched-sha256\n";
const MATCHED_FILES: &str = "# matched files\n";

#[derive(Default)]
struct Directory {
    selected: usize,
    states: [usize; 5],
    matched_names: Sha256,
}

fn report_labels(state: &Outcome) -> (&str, &str) {
    match state {
        Outcome::Matched => ("matched", ""),
        Outcome::Differs(_) => ("differs", ""),
        Outcome::Unsupported(reason) => ("unsupported", reason),
        Outcome::Refused(reason) => ("refused", reason),
        Outcome::Trapped(reason) => ("trapped", reason),
    }
}

fn css_path(path: &Path) -> Option<(&str, &str)> {
    let mut parts = path.strip_prefix("css").ok()?.iter();
    let directory = parts.next()?.to_str()?;
    Some((directory, parts.next_back()?.to_str()?))
}

/// Checks the browser record against the converter's candidates and returns
/// the candidates whose reading the browser computes differently.
fn browser_record<'a>(
    candidates: &[(&'a str, &crate::Run)],
    files: &Files,
    refresh: bool,
) -> BTreeSet<&'a str> {
    if refresh {
        let browser = browser().expect("EXACT_WPT_BROWSER");
        let pages: Vec<_> = candidates
            .iter()
            .map(|(path, run)| (*path, run.html.as_deref().expect("admitted reading")))
            .collect();
        let record = replay(&browser, files, &pages);
        let mut refused = BTreeSet::new();
        for line in record
            .strip_prefix(BROWSER_HEADER)
            .expect("browser replay header")
            .lines()
        {
            let cols: Vec<_> = line.split('\t').collect();
            let status = cols.get(1).copied().unwrap_or("");
            assert!(
                matches!(status, "pass" | "reading-differs" | "fails"),
                "browser replay unexpected status on {}: {line}",
                cols.first().copied().unwrap_or("?")
            );
            if status != "pass" {
                if let Some((path, _)) = candidates.iter().find(|(p, _)| *p == cols[0]) {
                    refused.insert(*path);
                }
            }
        }
        std::fs::write(browser_path(), &record).expect("write layout/wpt/browser.tsv");
        println!("browser-passed\t{}", candidates.len() - refused.len());
        return refused;
    }
    let rows: Vec<Vec<&str>> = BROWSER
        .strip_prefix(BROWSER_HEADER)
        .expect("browser record header")
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    let mut refused = BTreeSet::new();
    let mut expected = BROWSER_HEADER.to_owned();
    for ((path, run), row) in candidates
        .iter()
        .zip(rows.iter().map(Some).chain(std::iter::repeat(None)))
    {
        let status = match row {
            Some(row)
                if row.first() == Some(path)
                    && matches!(row.get(1), Some(&("pass" | "reading-differs" | "fails"))) =>
            {
                row[1]
            }
            _ => "?",
        };
        if status != "pass" {
            refused.insert(*path);
        }
        writeln!(
            expected,
            "{path}\t{status}\t{}\t{}",
            run.reading.harness_tests, run.reading.calls
        )
        .unwrap();
    }
    assert_eq!(
        BROWSER, expected,
        "browser record differs from converter admission or checker counts; replay the pinned harness before updating layout/wpt/browser.tsv"
    );
    let Some(browser) = browser() else {
        return refused;
    };
    let pages: Vec<_> = candidates
        .iter()
        .map(|(path, run)| (*path, run.html.as_deref().expect("admitted reading")))
        .collect();
    let record = replay(&browser, files, &pages);
    if record != BROWSER {
        print!("{record}");
    }
    assert_eq!(record, BROWSER, "browser replay changed");
    println!("browser-passed\t{}", candidates.len() - refused.len());
    refused
}

#[test]
fn seeded_non_css_unicode_path_is_not_selected() {
    assert_eq!(css_path(Path::new("resources/éabcde/file.js")), None);
    assert_eq!(
        css_path(Path::new("css/css-grid/éabcde/test.html")),
        Some(("css-grid", "test.html"))
    );
}

#[test]
#[ignore = "requires the pinned checkout in EXACT_WPT_DIR"]
fn held_out_geometry_ledger() {
    let refresh = std::env::var("EXACT_WPT_REFRESH").as_deref() == Ok("1");
    if refresh {
        assert!(
            browser().is_some(),
            "set EXACT_WPT_BROWSER to refresh the ledger"
        );
    }
    let files = input::load().unwrap_or_else(|reason| panic!("{reason}"));
    let font = Font::read(files.get("fonts/Ahem.ttf").map(Vec::as_slice)).expect("pinned Ahem");
    let helpers = document::helpers(&files);
    let mut directories: BTreeMap<_, _> = input::PIN
        .lines()
        .skip(2)
        .filter_map(|path| {
            let path = path.strip_prefix("css/")?;
            (path == "CSS2/" || path.starts_with("css-"))
                .then_some((path.trim_end_matches('/'), Directory::default()))
        })
        .collect();
    let show_details = std::env::var_os("EXACT_WPT_DETAILS").is_some();
    let mut areas: BTreeMap<&str, [usize; 5]> = BTreeMap::new();
    let mut reasons = BTreeMap::new();
    let mut runs = Vec::new();
    let mut selected = 0;
    let mut elements = 0;
    let mut expectations = 0;
    let mut matched_paths = Vec::new();
    for (path, bytes) in &files {
        let Some((directory, name)) = css_path(Path::new(path)) else {
            continue;
        };
        if !directories.contains_key(directory) {
            continue;
        }
        if ![".html", ".htm", ".xht", ".xhtml", ".svg", ".xml"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        {
            continue;
        }
        // HTML's UTF-8 decoder replaces malformed sequences. Conversion still
        // refuses non-UTF-8 documents rather than assuming their encoding.
        let source = String::from_utf8_lossy(bytes);
        if !document::candidate(&source, &helpers) || !document::has_check(&source, path, &files) {
            continue;
        }
        let run = if !name.ends_with(".html") && !name.ends_with(".htm") {
            crate::Run::unsupported("document format".into())
        } else if matches!(source, std::borrow::Cow::Owned(_)) || input::has_headers(&files, path) {
            crate::Run::unsupported("document encoding".into())
        } else {
            evaluate(&source, path, &files, &font, |_| true)
        };
        runs.push((path.as_str(), directory, run));
    }
    let candidates: Vec<_> = runs
        .iter()
        .filter(|(_, _, run)| run.outcome.state() <= 1)
        .map(|(path, _, run)| (*path, run))
        .collect();
    let refused = browser_record(&candidates, &files, refresh);
    for (path, directory, mut run) in runs {
        if refused.contains(path) {
            run.outcome = Outcome::Unsupported("browser reading differs".into());
        }
        let directory = directories.get_mut(directory).unwrap();
        selected += 1;
        directory.selected += 1;
        let state = run.outcome.state();
        directory.states[state] += 1;
        if let Some(area) = run.area {
            areas.entry(area).or_default()[state] += 1;
        }
        elements += run.reading.elements;
        expectations += run.reading.expectations;
        if let Outcome::Matched = run.outcome {
            matched_paths.push(path);
            directory.matched_names.update(path.as_bytes());
            directory.matched_names.update([0]);
        }
        if let Outcome::Unsupported(reason) = &run.outcome {
            let class = reason
                .strip_prefix("selector ")
                .map_or(reason.as_str(), |_| "selector");
            *reasons.entry(class.to_owned()).or_insert(0usize) += 1;
        }
        if show_details {
            let (state, reason) = report_labels(&run.outcome);
            let area = run.area.unwrap_or("-");
            if let Outcome::Differs(diff) = &run.outcome {
                println!(
                    "file\t{state}\t{area}\t{path}\t{}\t{}\t{}\t{}",
                    diff.element, diff.attribute, diff.expected, diff.got
                );
            } else {
                println!("file\t{state}\t{area}\t{path}\t{reason}");
            }
        }
    }
    let mut ledger = HEADER.to_owned();
    let mut totals = [0; 5];
    for (name, directory) in directories {
        let [matched, differs, unsupported, refused, trapped] = directory.states;
        assert_eq!(
            directory.selected,
            matched + differs + unsupported + refused + trapped,
            "{name}"
        );
        for (total, n) in totals.iter_mut().zip(directory.states) {
            *total += n;
        }
        let digest = input::digest(directory.matched_names);
        writeln!(
            ledger,
            "css/{name}\t{}\t{matched}\t{differs}\t{unsupported}\t{refused}\t{trapped}\t{digest}",
            directory.selected
        )
        .unwrap();
    }
    assert_eq!(selected, totals.iter().sum::<usize>());
    assert!(
        expectations > 0 && totals[0] > 0,
        "no matching geometry was checked"
    );
    let mut reasons: Vec<_> = reasons.into_iter().collect();
    reasons.sort_by_key(|(reason, count)| (std::cmp::Reverse(*count), reason.clone()));
    print!("{ledger}");
    let [matched, differs, unsupported, refused, trapped] = totals;
    println!("total\t{selected}\t{matched}\t{differs}\t{unsupported}\t{refused}\t{trapped}");
    println!("compared\t{elements}\t{expectations}");
    for (area, [matched, differs, _, refused, trapped]) in areas {
        println!("area\t{area}\t{matched}\t{differs}\t{refused}\t{trapped}");
    }
    for (reason, count) in reasons {
        println!("unsupported\t{count}\t{reason}");
    }
    let live = floor::live(&ledger_path());
    ledger.push_str(MATCHED_FILES);
    for path in &matched_paths {
        writeln!(ledger, "{path}").unwrap();
    }
    let recorded = |text: &str| -> Vec<String> {
        let (_, recorded) = text
            .split_once(MATCHED_FILES)
            .expect("web-platform-tests ledger needs a match floor");
        recorded.lines().map(str::to_owned).collect()
    };
    if refresh {
        let current: Vec<&str> = matched_paths.iter().map(|p| p.as_ref()).collect();
        if let Err(lost) = floor::refresh(&ledger_path(), recorded, &current, &ledger) {
            panic!("{}", lost.join("\n"));
        }
        return;
    }
    let before = recorded(&live);
    let changes = floor::changes(
        before.iter().map(String::as_str),
        matched_paths.iter().map(|p| p.as_ref()),
        false,
    );
    assert!(changes.is_empty(), "{}", changes.join("\n"));
    assert_eq!(ledger, live, "held-out ledger changed; inspect the census and the first differences with EXACT_WPT_DETAILS=1 before updating layout/wpt/ledger.tsv");
}

#[test]
fn seeded_match_swap_is_refused_by_file_name() {
    use crate::seeds::{fixture, CHECK, HARNESS};
    let paths = ["css/CSS2/first.html", "css/CSS2/second.html"];
    let matching = |widths| {
        paths
            .into_iter()
            .zip(widths)
            .filter_map(|(path, width)| {
                let body = format!(
                    r#"<div id="t" style="width:{width}px" data-expected-width="20"></div>"#
                );
                let run = fixture(&body, CHECK, HARNESS);
                assert!(run.outcome.state() <= 1, "{path}: {:?}", run.outcome);
                matches!(run.outcome, Outcome::Matched).then_some(path)
            })
            .collect::<Vec<_>>()
    };
    let before = matching([20, 30]);
    let after = matching([30, 20]);
    assert_eq!(before, [paths[0]]);
    assert_eq!(after, [paths[1]]);
    assert_eq!(
        floor::changes(before, after, false),
        [
            "previous match lost: css/CSS2/first.html",
            "new match requires refresh: css/CSS2/second.html",
        ]
    );
}
