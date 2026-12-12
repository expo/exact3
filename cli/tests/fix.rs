//! `exact fix` writes files. Each test sets up a case in which writing could
//! lose data or report what it did not do, and checks the files and the
//! envelope.

mod support;

use std::collections::BTreeMap;
use std::path::Path;

use exact_diag::Applicability;
use exact_op::{Envelope, Verdict};
use serde_json::{json, Value};
use support::Scratch;

fn run(line: &str, dir: &Path) -> Envelope {
    let args: Vec<String> = line.split_whitespace().skip(1).map(String::from).collect();
    exact_cli::run(&args, dir)
}

fn edit(file: &str, content: &str, start: usize, end: usize, text: &str) -> Value {
    json!({ "file": file, "revision": exact_diag::revision(content.as_bytes()),
            "replacements": [{ "start": start, "end": end, "text": text }] })
}

fn edit_fix(files: Vec<Value>) -> Value {
    json!({ "title": "Edit", "applicability": "machine-applicable",
            "action": { "kind": "edit", "files": files } })
}

fn command_fix(argv: &[&str]) -> Value {
    json!({ "title": "Run", "applicability": "machine-applicable",
            "action": { "kind": "command", "argv": argv } })
}

fn record(id: &str, fixes: Vec<Value>) -> Value {
    json!({ "id": id, "class": "finding", "severity": "error", "message": "m", "range": null,
            "lost": null, "expected": null, "actual": null, "related": [], "host_fact": null,
            "fixes": fixes, "doc": "d", "consequences": [] })
}

fn scratch(files: &[(&str, &str)], records: Vec<Value>) -> Scratch {
    let records = serde_json::to_string(&records).unwrap();
    let mut all: Vec<(&str, &[u8])> = files.iter().map(|(p, t)| (*p, t.as_bytes())).collect();
    all.push(("records.json", records.as_bytes()));
    Scratch::new(&all)
}

/// Every file under `dir` but the records, with its text.
fn files(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_symlink() {
                let to = std::fs::read_link(&path).unwrap();
                out.insert(name, format!("-> {}", to.display()));
            } else if meta.is_dir() {
                walk(root, &path, out);
            } else if name != "records.json" {
                out.insert(name, std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn tree(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

const BLUE: &str = "colour = blue\n";

/// Each file row: its path, outcome and how many items it groups.
fn outcomes(e: &Envelope) -> Vec<(&str, &str, u64)> {
    let rows = e.result["files"].as_array().unwrap().iter();
    rows.map(|f| {
        (
            f["path"].as_str().unwrap(),
            f["outcome"].as_str().unwrap(),
            f["items"].as_u64().unwrap(),
        )
    })
    .collect()
}

#[test]
#[cfg(unix)]
fn a_file_at_the_old_temporary_name_is_left_alone() {
    let s = scratch(
        &[
            ("notes.txt", BLUE),
            ("notes.txt.exact-fix", "someone's backup"),
            ("victim.txt", "secret"),
        ],
        vec![record(
            "a",
            vec![edit_fix(vec![edit("notes.txt", BLUE, 9, 13, "green")])],
        )],
    );
    let e = run("exact fix records.json", &s.0);
    assert_eq!(e.verdict, Verdict::Pass, "{:#?}", e.findings);
    assert_eq!(
        files(&s.0),
        tree(&[
            ("notes.txt", "colour = green\n"),
            ("notes.txt.exact-fix", "someone's backup"),
            ("victim.txt", "secret"),
        ])
    );
}

#[test]
#[cfg(unix)]
fn a_private_file_stays_private() {
    use std::os::unix::fs::PermissionsExt;
    let s = scratch(
        &[("secret.txt", BLUE)],
        vec![record(
            "a",
            vec![edit_fix(vec![edit("secret.txt", BLUE, 9, 13, "green")])],
        )],
    );
    let path = s.0.join("secret.txt");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let e = run("exact fix records.json", &s.0);
    assert_eq!(e.verdict, Verdict::Pass, "{:#?}", e.findings);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o600);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "colour = green\n");
}

#[test]
#[cfg(unix)]
fn two_spellings_of_one_file_are_one_file() {
    let content = "a = 1\nb = 2\n";
    let s = scratch(
        &[("notes.txt", content)],
        vec![
            record(
                "one",
                vec![edit_fix(vec![edit("notes.txt", content, 4, 5, "x")])],
            ),
            record(
                "two",
                vec![edit_fix(vec![edit("./notes.txt", content, 10, 11, "y")])],
            ),
            record(
                "three",
                vec![edit_fix(vec![edit("link.txt", content, 0, 1, "A")])],
            ),
        ],
    );
    std::os::unix::fs::symlink("notes.txt", s.0.join("link.txt")).unwrap();
    let e = run("exact fix records.json", &s.0);
    assert_eq!(e.verdict, Verdict::Pass, "{:#?}", e.findings);
    assert_eq!(
        files(&s.0),
        tree(&[
            ("notes.txt", "A = x\nb = y\n"),
            ("link.txt", "-> notes.txt")
        ])
    );
    assert_eq!(e.artifacts.len(), 1, "{:#?}", e.artifacts);
}

#[test]
fn overlapping_edits_through_two_spellings_skip_the_file() {
    let content = "a = 1\n";
    let s = scratch(
        &[("notes.txt", content)],
        vec![
            record(
                "one",
                vec![edit_fix(vec![edit("notes.txt", content, 4, 5, "x")])],
            ),
            record(
                "two",
                vec![edit_fix(vec![edit("./notes.txt", content, 4, 5, "y")])],
            ),
        ],
    );
    let e = run("exact fix records.json", &s.0);
    assert_eq!(e.findings.len(), 1, "{:#?}", e.findings);
    assert_eq!(e.findings[0].id, "fix.edit-invalid");
    assert_eq!(e.verdict, Verdict::Findings);
    assert_eq!(outcomes(&e), [("notes.txt", "skipped", 2)]);
    assert_eq!(files(&s.0), tree(&[("notes.txt", content)]));
}

#[test]
#[cfg(unix)]
fn a_file_with_a_second_hard_link_is_skipped_and_the_others_applied() {
    let s = scratch(
        &[("first.txt", BLUE), ("linked.txt", BLUE)],
        vec![record(
            "a",
            vec![edit_fix(vec![
                edit("first.txt", BLUE, 9, 13, "green"),
                edit("linked.txt", BLUE, 9, 13, "green"),
            ])],
        )],
    );
    std::fs::hard_link(s.0.join("linked.txt"), s.0.join("other.txt")).unwrap();
    let dry = run("exact fix records.json --dry-run", &s.0);
    assert_eq!(
        outcomes(&dry),
        [
            ("first.txt", "would-apply", 1),
            ("linked.txt", "skipped", 1)
        ]
    );
    let all_blue = [
        ("first.txt", BLUE),
        ("linked.txt", BLUE),
        ("other.txt", BLUE),
    ];
    assert_eq!(files(&s.0), tree(&all_blue));
    let e = run("exact fix records.json", &s.0);
    assert_eq!(
        outcomes(&e),
        [("first.txt", "applied", 1), ("linked.txt", "skipped", 1)]
    );
    assert_eq!(e.findings.len(), 1, "{:#?}", e.findings);
    assert_eq!(e.findings[0].id, "fix.io-failed");
    assert!(e.findings[0].message.contains("linked.txt"));
    assert_eq!((e.verdict, e.exit_code), (Verdict::Findings, 1));
    assert_eq!(
        files(&s.0),
        tree(&[
            ("first.txt", "colour = green\n"),
            ("linked.txt", BLUE),
            ("other.txt", BLUE)
        ])
    );
}

#[test]
fn an_edit_after_a_command_fix_is_applied_and_every_command_is_next() {
    let s = scratch(
        &[("notes.txt", BLUE)],
        vec![record(
            "a",
            vec![
                command_fix(&["exact", "help", "fix"]),
                edit_fix(vec![edit("notes.txt", BLUE, 9, 13, "green")]),
            ],
        )],
    );
    let e = run("exact fix records.json", &s.0);
    assert_eq!(e.verdict, Verdict::Pass, "{:#?}", e.findings);
    assert_eq!(files(&s.0), tree(&[("notes.txt", "colour = green\n")]));
    assert_eq!(e.result["items"][0]["outcome"], "applied");
    assert_eq!(e.next.len(), 1);
    assert_eq!(e.next[0].argv, ["exact", "help", "fix"]);
    assert_eq!(e.next[0].applicability, Applicability::MachineApplicable);
    let text = exact_cli::render::envelope(&e);
    assert!(
        text.contains("exact help fix  a: Run [machine-applicable]"),
        "{text}"
    );
}

#[test]
fn every_machine_applicable_edit_is_applied_and_every_other_is_a_finding() {
    let content = "a = 1\nb = 2\nc = 3\n";
    let mut cause = record(
        "root",
        vec![
            edit_fix(vec![edit("notes.txt", content, 4, 5, "x")]),
            edit_fix(vec![edit("notes.txt", content, 10, 11, "y")]),
        ],
    );
    let mut unsure = edit_fix(vec![edit("notes.txt", content, 0, 1, "A")]);
    unsure["applicability"] = json!("possibly-wrong");
    cause["consequences"] = json!([
        record(
            "nested",
            vec![edit_fix(vec![edit("notes.txt", content, 16, 17, "z")])]
        ),
        record("unsure", vec![unsure]),
    ]);
    let s = scratch(
        &[("notes.txt", content)],
        vec![cause, record("bare", vec![])],
    );
    let e = run("exact fix records.json", &s.0);
    assert_eq!(files(&s.0), tree(&[("notes.txt", "a = x\nb = y\nc = z\n")]));
    let items: Vec<(&str, &str)> = e.result["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["record"].as_str().unwrap(),
                i["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        items,
        [
            ("root", "applied"),
            ("root", "applied"),
            ("nested", "applied"),
            ("unsure", "skipped")
        ]
    );
    assert_eq!(
        outcomes(&e),
        [("notes.txt", "applied", 3), ("notes.txt", "skipped", 1)]
    );
    let ids: Vec<&str> = e.findings.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["fix.not-machine-applicable", "fix.unrepaired"]);
    assert_eq!(
        e.findings[0].fixes[0].applicability,
        Applicability::PossiblyWrong
    );
    assert_eq!((e.verdict, e.exit_code), (Verdict::Findings, 1));
}

#[test]
fn a_records_file_cut_inside_a_character_is_refused_not_a_panic() {
    let s = Scratch::new(&[("records.json", "[\"é".as_bytes())]);
    let e = run("exact fix records.json", &s.0);
    assert_eq!(
        e.findings[0].id, "fix.records-malformed",
        "{:#?}",
        e.findings
    );
    let range = e.findings[0].range.clone().unwrap();
    assert!("[\"é".is_char_boundary(range.start), "{range:?}");
}

#[test]
fn the_target_is_found_from_the_end_of_the_command() {
    let s = Scratch::new(&[]);
    let e = run("exact --dry-run fix fix", &s.0);
    let range = e.findings[0].range.clone().unwrap();
    assert_eq!(range.start, "exact --dry-run fix ".len(), "{range:?}");
}

/// Oversized records must leave every target untouched, even if the JSON is valid.
#[test]
fn records_file_obeys_the_stdin_limit() {
    let edit = edit_fix(vec![edit("notes.txt", BLUE, 9, 13, "red")]);
    let mut records = serde_json::to_vec(&[record("a", vec![edit])]).unwrap();
    records.resize(16 * 1024 * 1024 + 1, b' ');
    let s = Scratch::new(&[("records.json", &records), ("notes.txt", BLUE.as_bytes())]);
    let e = run("exact fix records.json", &s.0);
    assert_eq!(files(&s.0), tree(&[("notes.txt", BLUE)]));
    assert_eq!(e.findings[0].id, "fix.records-malformed");
    records.pop();
    std::fs::write(s.0.join("records.json"), records).unwrap();
    assert_eq!(run("exact fix records.json", &s.0).verdict, Verdict::Pass);
    assert_eq!(files(&s.0), tree(&[("notes.txt", "colour = red\n")]));
}
