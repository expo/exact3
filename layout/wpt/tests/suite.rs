use crate::{document, evaluate, input, Font, Outcome};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt::Write, path::Path};

const LEDGER: &str = include_str!("../ledger.tsv");
const HEADER: &str =
    "directory\tselected\tmatched\tdiffers\tunsupported\trefused\ttrapped\tmatched-sha256\n";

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
    let mut selected = 0;
    let mut elements = 0;
    let mut expectations = 0;
    for (path, bytes) in &files {
        let Some((directory, name)) = css_path(Path::new(path)) else {
            continue;
        };
        let Some(directory) = directories.get_mut(directory) else {
            continue;
        };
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
    assert_eq!(ledger, LEDGER, "held-out ledger changed; inspect the census and the first differences with EXACT_WPT_DETAILS=1 before updating layout/wpt/ledger.tsv");
}
