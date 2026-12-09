use exact_diag::{Diagnostic, Severity};
use exact_static_web::{build, Build};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const MODES: [(&str, bool); 2] = [("release", false), ("development", true)];
const ROUTES: [&str; 2] = ["arrangement", "panes"];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    exit_code: i32,
    findings: Vec<Diagnostic>,
    output_exists: bool,
    documents: [bool; ROUTES.len()],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Census {
    mode: String,
    awaited_sha256: String,
    publication: Publication,
}

impl Publication {
    fn capture(out: &Path, result: exact_op::Envelope) -> Self {
        Self {
            exit_code: result.exit_code,
            findings: result.findings,
            output_exists: out.exists(),
            documents: ROUTES.map(|route| {
                fs::read_to_string(out.join(route).join("index.html"))
                    .is_ok_and(|html| html.starts_with("<!doctype html>"))
            }),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    id: String,
    mechanism: String,
    release: usize,
    development: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Awaited {
    #[serde(default)]
    refusal: Vec<Refusal>,
}

// Read only the leading clause. A field subject ends at its predicate.
// Named projections keep their kind and name. ID references share one
// subject regardless of target. A clause with no named subject is its own key.
fn mechanism(message: &str) -> String {
    let clause = message.split([';', ':']).next().unwrap_or_default();
    let mut words = clause.split_ascii_whitespace();
    let first = words.next().unwrap_or_default();
    let second = words.next().unwrap_or_default();
    match (first, second) {
        ("browser", "Command") | ("semantic", "element") => {
            format!("{first} {second} {}", words.next().unwrap_or_default())
        }
        ("id", "reference") | ("dimension" | "property" | "resource", _) => {
            format!("{first} {second}")
        }
        (_, "is" | "needs" | "requires") => first.into(),
        _ => clause.into(),
    }
}

fn differences(
    expected: &[Refusal],
    mode: &str,
    development: bool,
    result: &Publication,
) -> Vec<String> {
    let mut failures = Vec::new();
    let sites = |row: &Refusal| {
        if development {
            row.development
        } else {
            row.release
        }
    };
    let mut counts = vec![0; expected.len()];
    for finding in result
        .findings
        .iter()
        .flat_map(exact_op::every)
        .filter(|f| f.severity == Severity::Error)
    {
        let subject = mechanism(&finding.message);
        let matches: Vec<_> = expected
            .iter()
            .enumerate()
            .filter(|(_, row)| row.id == finding.id && row.mechanism == subject)
            .map(|(index, _)| index)
            .collect();
        match matches.as_slice() {
            [index] => counts[*index] += 1,
            matches => {
                let difference = if matches.is_empty() {
                    "unlisted refusal"
                } else {
                    "ambiguous refusal"
                };
                failures.push(format!(
                    "{mode}: {difference} {} at {:?}: {}",
                    finding.id, finding.range, finding.message
                ));
            }
        }
    }
    for (row, count) in expected.iter().zip(counts) {
        let sites = sites(row);
        if sites != count {
            failures.push(format!(
                "{mode}: {} {} expected {sites} sites, found {count}",
                row.id, row.mechanism
            ));
        }
    }
    if !expected.iter().any(|row| sites(row) > 0) {
        if result.exit_code != 0 {
            failures.push(format!("{mode}: publication exited {}", result.exit_code));
        }
        for (route, document) in ROUTES.into_iter().zip(result.documents) {
            if !document {
                failures.push(format!("{mode}: missing document for /{route}"));
            }
        }
    } else if result.exit_code == 0 || result.output_exists {
        failures.push(format!(
            "{mode}: refused publication must fail without creating the output directory"
        ));
    }
    failures
}

fn awaited_list(app: &Path) -> String {
    let path = app.join("web-awaited.toml");
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn parse_awaited(list: &str) -> Awaited {
    let awaited: Awaited = toml::from_str(list).expect("parse apps/duo-lab/web-awaited.toml");
    let mut keys = BTreeSet::new();
    for row in &awaited.refusal {
        assert!(!row.id.is_empty() && !row.mechanism.is_empty());
        assert!(row.release > 0 || row.development > 0);
        assert!(
            keys.insert((&row.id, &row.mechanism)),
            "duplicate mechanism {}",
            row.mechanism
        );
    }
    awaited
}

fn duo_lab() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/duo-lab")
}

fn census_directory() -> PathBuf {
    let executable = std::env::current_exe().expect("locate the Duo Lab test executable");
    let dir = executable
        .parent()
        .expect("locate the Duo Lab test directory");
    let profile =
        if dir.ends_with("out") && dir.ancestors().nth(3).is_some_and(|p| p.ends_with("build")) {
            dir.ancestors().nth(4)
        } else {
            dir.parent()
        };
    profile
        .expect("locate the Cargo profile directory")
        .join("duo-lab-census")
}

fn census_path(directory: &Path, mode: &str) -> PathBuf {
    directory.join(format!("{mode}.json"))
}

fn read_census(path: &Path, mode: &str, awaited_sha256: &str) -> Result<Publication, String> {
    let error = |detail: &dyn std::fmt::Display| {
        format!(
            "{mode}: cannot use census {} ({detail}); run duo-lab-publication prepare",
            path.display()
        )
    };
    let bytes = fs::read(path).map_err(|err| error(&err))?;
    let census: Census = serde_json::from_slice(&bytes).map_err(|err| error(&err))?;
    if census.mode != mode || census.awaited_sha256 != awaited_sha256 {
        return Err(error(&"publication mode or awaited list changed"));
    }
    Ok(census.publication)
}

#[test]
#[ignore = "requires the Duo Lab gate preparation"]
fn duo_lab_census_matches_its_awaited_refusals() {
    let list = awaited_list(&duo_lab());
    let awaited = parse_awaited(&list);
    let digest = format!("{:x}", Sha256::digest(list.as_bytes()));
    let directory = census_directory();
    let failures: Vec<_> = MODES
        .into_iter()
        .flat_map(|(mode, development)| {
            match read_census(&census_path(&directory, mode), mode, &digest) {
                Ok(publication) => differences(&awaited.refusal, mode, development, &publication),
                Err(error) => vec![error],
            }
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn publish(app: &Path, out: &Path, development: bool) -> Publication {
    let result = build(&Build {
        app: app.to_owned(),
        out: out.to_owned(),
        development,
        fragment: None,
    });
    Publication::capture(out, result)
}

#[test]
#[ignore = "writes the Duo Lab gate censuses"]
fn prepare_duo_lab_census() {
    let app = duo_lab();
    let digest = format!("{:x}", Sha256::digest(awaited_list(&app).as_bytes()));
    let directory = census_directory();
    fs::create_dir_all(&directory).expect("create the Duo Lab census directory");
    let stage = tempfile::tempdir_in(&directory).expect("stage the Duo Lab censuses");
    for (mode, development) in MODES {
        let publication = publish(&app, &stage.path().join(mode), development);
        assert!(
            matches!(publication.exit_code, 0 | 1),
            "{mode}: publication exited {}: {:?}",
            publication.exit_code,
            publication.findings
        );
        let census = Census {
            mode: mode.into(),
            awaited_sha256: digest.clone(),
            publication,
        };
        let bytes = serde_json::to_vec(&census).expect("serialize the Duo Lab census");
        fs::write(census_path(stage.path(), mode), bytes).expect("write the Duo Lab census");
    }
    for (mode, _) in MODES {
        fs::rename(
            census_path(stage.path(), mode),
            census_path(&directory, mode),
        )
        .expect("install the Duo Lab census");
    }
}

#[test]
#[ignore = "requires the optional exact-web-bake executable"]
fn duo_lab_publication_matches_its_awaited_refusals() {
    let app = duo_lab();
    let awaited = parse_awaited(&awaited_list(&app));
    let temp = tempfile::tempdir().unwrap();
    let failures: Vec<_> = MODES
        .into_iter()
        .flat_map(|(mode, development)| {
            differences(
                &awaited.refusal,
                mode,
                development,
                &publish(&app, &temp.path().join(mode), development),
            )
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_literal_popover_fits_its_byte_ceiling() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("popover");
    fs::create_dir(&app).unwrap();
    fs::write(app.join("app.json"), "{\"name\":\"Popover\",\"app\":{\"id\":\"org.exact.fixture.popover\",\"name\":\"Popover\"},\"host\":{}}\n").unwrap();
    fs::write(
        app.join("app.contract"),
        r#"component App
  view
    main
      button popovertarget="menu"
        text "Show menu"
      column id="menu" popover="auto" role="menu"
        text "Menu"
"#,
    )
    .unwrap();
    for (mode, development, max_raw, max_brotli) in [
        ("release", false, 518, 222),
        ("development", true, 35717, 10086),
    ] {
        let out = temp.path().join(mode);
        let result = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{mode}: {:?}", result.findings);
        let index = result.result["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["file"] == "index.html")
            .unwrap();
        let raw = index["raw"].as_u64().unwrap();
        let brotli = index["brotli"].as_u64().unwrap();
        assert!(
            raw <= max_raw && brotli <= max_brotli,
            "{mode}: {raw} raw and {brotli} Brotli bytes exceed the ceiling of {max_raw} and {max_brotli}"
        );
        let html = fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("popovertarget=\"menu\"") && html.contains("id=\"menu\""));
    }
}

const VIEWPORT_REFUSAL: &str =
    "viewport.devicePosture is not provided on the web yet; use width, height or pointer, or remove this field until its web slice is provided";

fn publication(out: &Path, findings: Vec<Diagnostic>) -> Publication {
    let result = exact_op::Envelope::new(
        Some("build"),
        exact_op::Outcome {
            findings,
            ..Default::default()
        },
        exact_op::Receipt {
            tool: "exact".into(),
            version: "0".into(),
            argv: vec![],
            input: serde_json::Value::Null,
            elapsed_ms: 0,
        },
        false,
    );
    Publication::capture(out, result)
}

fn diagnostic() -> exact_diag::Diagnostic {
    exact_diag::Diagnostic::new(
        exact_diag::Id {
            name: "web.static-required",
            class: exact_diag::Class::Finding,
            severity: Severity::Error,
            title: "The route needs an active region",
        },
        VIEWPORT_REFUSAL,
    )
}

fn viewport_row() -> Refusal {
    Refusal {
        id: "web.static-required".into(),
        mechanism: "viewport.devicePosture".into(),
        release: 1,
        development: 1,
    }
}

#[test]
fn a_word_in_the_fix_is_not_the_subject() {
    let temp = tempfile::tempdir().unwrap();
    let mut row = viewport_row();
    row.mechanism = "width".into();
    let failures = differences(
        &[row],
        "release",
        false,
        &publication(&temp.path().join("out"), vec![diagnostic()]),
    );
    assert!(
        failures
            .iter()
            .any(|line| line.contains("width expected 1 sites, found 0")),
        "width must be refused as a mechanism even when it occurs in the fix: {failures:?}"
    );
    assert!(
        failures
            .iter()
            .any(|line| line.contains("unlisted refusal")),
        "{failures:?}"
    );
    eprintln!("{}", failures.join("\n"));
}

#[test]
fn release_can_publish_while_development_refuses() {
    let temp = tempfile::tempdir().unwrap();
    for route in ["arrangement", "panes"] {
        let dir = temp.path().join(route);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("index.html"), "<!doctype html>").unwrap();
    }
    let mut row = viewport_row();
    row.release = 0;
    let failures = differences(
        std::slice::from_ref(&row),
        "release",
        false,
        &publication(temp.path(), vec![]),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    fs::remove_file(temp.path().join("panes/index.html")).unwrap();
    let failures = differences(
        std::slice::from_ref(&row),
        "release",
        false,
        &publication(temp.path(), vec![]),
    );
    assert_eq!(failures, ["release: missing document for /panes"]);
    let failures = differences(
        &[row],
        "development",
        true,
        &publication(&temp.path().join("development"), vec![diagnostic()]),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_nested_error_adds_another_refusal_site() {
    let temp = tempfile::tempdir().unwrap();
    let nested = diagnostic().consequence(diagnostic());
    let failures = differences(
        &[viewport_row()],
        "release",
        false,
        &publication(&temp.path().join("out"), vec![nested]),
    );
    let counted = "release: web.static-required viewport.devicePosture expected 1 sites, found 2";
    assert_eq!(failures, [counted], "the nested site must be counted");
    eprintln!("{counted}");

    let mut warning = diagnostic().consequence(diagnostic());
    warning.severity = Severity::Warning;
    let failures = differences(
        &[viewport_row()],
        "release",
        false,
        &publication(&temp.path().join("out"), vec![warning]),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn removed_entry_and_wrong_count_are_refused_even_without_live_rows() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out");
    let result = publication(&out, vec![diagnostic()]);
    let mut row = viewport_row();
    assert!(differences(std::slice::from_ref(&row), "release", false, &result).is_empty());
    let failures = differences(&[], "release", false, &result);
    assert!(
        failures
            .iter()
            .any(|line| line.contains("unlisted refusal")),
        "{failures:?}"
    );
    eprintln!("removed entry seed: {}", failures[0]);
    row.release += 1;
    let path = temp.path().join("release.json");
    let read = || read_census(&path, "release", "current");
    let fix = "run duo-lab-publication prepare";
    assert!(read().err().unwrap().contains(fix));
    fs::write(&path, b"{").unwrap();
    assert!(read().err().unwrap().contains(fix));
    let mut census = Census {
        mode: "release".into(),
        awaited_sha256: "previous".into(),
        publication: result,
    };
    fs::write(&path, serde_json::to_vec(&census).unwrap()).unwrap();
    assert!(read().err().unwrap().contains("awaited list changed"));
    census.awaited_sha256 = "current".into();
    fs::write(&path, serde_json::to_vec(&census).unwrap()).unwrap();
    let read = read().unwrap();
    let failures = differences(std::slice::from_ref(&row), "release", false, &read);
    assert_eq!(
        failures,
        ["release: web.static-required viewport.devicePosture expected 2 sites, found 1"]
    );
    assert_eq!(
        failures,
        differences(&[row], "release", false, &census.publication)
    );
    eprintln!("wrong count seed: {}", failures[0]);

    let mut extra = viewport_row();
    extra.mechanism = "viewport.nonexistentField".into();
    let failures = differences(&[viewport_row(), extra], "release", false, &read);
    assert_eq!(
        failures,
        ["release: web.static-required viewport.nonexistentField expected 1 sites, found 0"]
    );
    eprintln!("extra entry seed: {}", failures[0]);
}

#[test]
fn fixed_viewport_messages_name_distinct_subjects() {
    // Every distinct message from the 101 fixed-viewport refusal sites.
    let cases = [
        (r#"LoadItem lowering"#, "LoadItem lowering"),
        (
            r#"browser Command blur needs its declared web lowering; use a supported browser command"#,
            "browser Command blur",
        ),
        (
            r#"browser Command focus needs its declared web lowering; use a supported browser command"#,
            "browser Command focus",
        ),
        (
            r#"dimension margin_left projection"#,
            "dimension margin_left",
        ),
        (
            r#"dimension margin_right projection"#,
            "dimension margin_right",
        ),
        (
            r#"dimension padding_left projection"#,
            "dimension padding_left",
        ),
        (
            r#"dimension padding_right projection"#,
            "dimension padding_right",
        ),
        (
            r#"dimension padding_top projection"#,
            "dimension padding_top",
        ),
        (
            r#"id reference "panes-activity-confirmation" from site Some(174) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "panes-activity-confirmation" from site Some(176) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "panes-workspace-confirmation" from site Some(151) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "panes-workspace-confirmation" from site Some(153) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "pushed-activity-confirmation" from site Some(244) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "pushed-activity-confirmation" from site Some(246) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "pushed-workspace-confirmation" from site Some(221) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"id reference "pushed-workspace-confirmation" from site Some(223) matches target sites []; give exactly one target in the same row or one unconditional target"#,
            "id reference",
        ),
        (
            r#"property dataset projection: this element or compound value needs its browser cases"#,
            "property dataset",
        ),
        (
            r#"property destructive projection: destructive needs menu or grouped-action styling; use an authored button color"#,
            "property destructive",
        ),
        (
            r#"property groupedAction projection: groupedAction needs grouped-list action placement; use an authored button"#,
            "property groupedAction",
        ),
        (
            r#"property groupedRowSeparator projection: groupedRowSeparator needs grouped-list separator layout; use hr"#,
            "property groupedRowSeparator",
        ),
        (
            r#"property hatch projection: this property needs host behaviour beyond an HTML attribute"#,
            "property hatch",
        ),
        (
            r#"property heightDragFor projection: this property needs host behaviour beyond an HTML attribute"#,
            "property heightDragFor",
        ),
        (
            r#"property listStyle projection: listStyle needs grouped-list layout and separators; use a list with authored CSS"#,
            "property listStyle",
        ),
        (
            r#"property retainFocus projection: this property needs host behaviour beyond an HTML attribute"#,
            "property retainFocus",
        ),
        (r#"resource NativeProps lowering"#, "resource NativeProps"),
        (
            r#"semantic element textarea needs its web cases"#,
            "semantic element textarea",
        ),
    ];
    let mut keys = BTreeSet::new();
    for (message, expected) in cases {
        let key = mechanism(message);
        assert_eq!(key, expected, "{message}");
        keys.insert(key);
    }
    assert_eq!(keys.len(), 19);
}
