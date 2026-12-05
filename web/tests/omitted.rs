//! Omitted bindings retain intent without changing their reader's default.
use exact_engine_api::host_seams::web_runtime::WebEngine as Interim;
use exact_engine_api::{Answered, Engine, Question};
use exact_style::StyleRead;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[path = "support/window_keys.rs"]
mod window_keys;

#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .into()
}
fn chain(trace: &serde_json::Value) -> Result<(), String> {
    let o = &trace[0]["origin"];
    if o["kind"] != "omitted"
        || o["record"]["token"] != "control.accent"
        || o["record"]["dial"] != "accent"
        || o["record"]["value"] != "inherit"
        || o["default"] != serde_json::json!({"kind":"default","owner":"css"})
    {
        return Err(format!("missing omitted accent chain: {trace}"));
    }
    Ok(())
}
#[test]
fn engine_style_explains_the_starters_omitted_accent() {
    let app = root().join("apps/forma-starter/app.contract");
    let mut engine = contract::compile_path(&app)
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(std::path::Path::new(&app).parent().unwrap().to_path_buf())
        })
        .unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "starter-primary".into(),
        })
        .unwrap()
    else {
        panic!("mounted primary")
    };
    let trace = serde_json::to_value(engine.style_trace(node, "text_color").unwrap()).unwrap();
    chain(&trace).unwrap();
    let record = &trace[0]["origin"]["record"];
    for (key, expected) in [
        ("applying", "color=\"control.accent\""),
        ("alias", "control.accent = accent"),
        ("declaration", "accent: color = inherit"),
    ] {
        let r = &record[key];
        let source =
            fs::read_to_string(app.parent().unwrap().join(r["file"].as_str().unwrap())).unwrap();
        assert_eq!(
            &source[r["start"].as_u64().unwrap() as usize..r["end"].as_u64().unwrap() as usize],
            expected
        );
    }
    let mut seed = trace.clone();
    seed[0]["origin"] = seed[0]["origin"]["default"].clone();
    assert!(chain(&seed)
        .unwrap_err()
        .starts_with("missing omitted accent chain"));
}
#[test]
fn publication_fixtures_starter() {
    let dest = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let temp = tempfile::tempdir().unwrap();
    let dest = dest.as_deref().unwrap_or(temp.path());
    let mut engine = contract::compile_path(&root().join("apps/forma-starter/app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&root().join("apps/forma-starter/app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })
        .unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "starter-primary".into(),
        })
        .unwrap()
    else {
        panic!("mounted primary")
    };
    fs::create_dir_all(dest).unwrap();
    fs::write(
        dest.join("engine.json"),
        serde_json::to_vec(&engine.style_trace(node, "text_color").unwrap()).unwrap(),
    )
    .unwrap();
    for development in [true, false] {
        let out = dest.join(if development {
            "development"
        } else {
            "release"
        });
        let result = exact_static_web::build(&exact_static_web::Build {
            app: root().join("apps/forma-starter"),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        assert!(fs::read_to_string(out.join("index.html"))
            .unwrap()
            .contains("starter-primary"));
    }
}

#[test]
fn publication_fixtures_inherited() {
    let temp = tempfile::tempdir().unwrap();
    let export = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let dest = export.as_deref().unwrap_or(temp.path());
    let app = design_app(include_str!("../../apps/forma-starter/app.forma"));
    let entry = app.path().join("app.contract");
    fs::write(
        &entry,
        "component App\n  view\n    column\n      column color=\"#123456\" testId=\"parent\"\n        text \"Child\" testId=\"child\" color=\"control.accent\"\n      column color=\"#765432\" testId=\"other-parent\"\n        for item in [1] key=item\n          text \"Row\" testId=\"row\" color=\"control.accent\"\n",
    )
    .unwrap();
    let mut traces = Vec::new();
    for (id, value, line) in [("child", "#123456ff", 4), ("row", "#765432ff", 6)] {
        let trace = read_test_style(app.path(), id).unwrap();
        assert_eq!(trace[0]["origin"]["kind"], "inherited", "{trace}");
        assert_eq!(trace[0]["origin"]["node"], trace[1]["node"]);
        assert_eq!(trace[1]["origin"]["kind"], "authored");
        assert_eq!(trace[1]["origin"]["range"]["line"], line);
        assert_eq!(trace[0]["value"], value);
        assert_eq!(trace[1]["value"], value);
        traces.push(trace);
    }
    fs::write(
        dest.join("inherited.json"),
        serde_json::to_vec(&traces).unwrap(),
    )
    .unwrap();
    for (name, development) in [("inherited", true), ("inherited-release", false)] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.path().into(),
            out: dest.join(name),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{name}: {:?}", result.findings);
    }
    fs::write(app.path().join("app.forma"), TWO_HOP).unwrap();
    for id in ["child", "row"] {
        assert_eq!(
            read_test_style(app.path(), id).unwrap()[0]["origin"]["kind"],
            "inherited"
        );
    }
}

#[test]
fn publication_fixtures_without_omissions() {
    let temp = tempfile::tempdir().unwrap();
    let export = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let dest = export.as_deref().unwrap_or(temp.path());
    let mut accepted = 0;
    for count in [8, 64, 512] {
        let input = tempfile::tempdir().unwrap();
        let app = input.path().join("app");
        fs::create_dir(&app).unwrap();
        fs::write(
            app.join("app.json"),
            include_str!("../../apps/hello/app.json"),
        )
        .unwrap();
        let mut source = String::from(
            "component App\n  state shown = false\n  action toggle\n    shown = not shown\n  view\n    column\n      button press=toggle testId=\"toggle\"\n        text \"Toggle\"\n      if shown\n        select value=\"one\" testId=\"child\" aria-label=\"Choice\"\n          option \"One\" value=\"one\"\n",
        );
        for i in 0..count {
            source.push_str(&format!("      text \"Retained {i}\"\n"));
        }
        fs::write(app.join("app.contract"), source).unwrap();
        for (kind, development) in [("plain", true), ("plain-release", false)] {
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: dest.join(format!("{kind}-{count}")),
                development,
                fragment: None,
            });
            assert_eq!(result.exit_code, 0, "{kind}/{count}: {:?}", result.findings);
            accepted += 1;
        }
    }
    assert_eq!(accepted, 6);
}

type ReleaseRows = BTreeMap<String, ReleaseRow>;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct ReleaseRow {
    inputs_sha256: String,
    files: BTreeMap<String, ReleaseFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct ReleaseFile {
    sha256: String,
    raw: u64,
}

const RELEASE_ARCHIVE: &str = "web/tests/omitted-release";
const RELEASE_RECORD: &str = "EXACT_OMITTED_RELEASE_RECORD";

fn rerecord_release(app: &str) -> String {
    let app = app.replace('\'', "'\\''");
    format!(
        "{RELEASE_RECORD}='{app}' cargo test -p exact-static-web --test omitted \
         release_publications_keep_every_byte -- --exact --nocapture"
    )
}

fn release_input_digest(repo: &Path, app: &Path) -> String {
    use sha2::{Digest, Sha256};
    let names = std::process::Command::new("git")
        .current_dir(repo)
        .args(["ls-files", "-z", "--"])
        .arg(app)
        .output()
        .unwrap();
    assert!(
        names.status.success(),
        "list tracked inputs for {}",
        app.display()
    );
    let mut digest = Sha256::new();
    for name in names.stdout.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        if name == b"apps/web-fixture/bar-readings.toml" {
            continue;
        }
        let path = repo.join(std::str::from_utf8(name).unwrap());
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("{}: cannot read release input: {error}", path.display()),
        };
        digest.update(name);
        digest.update([0]);
        digest.update(bytes);
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

fn release_files(out: &Path) -> BTreeMap<String, ReleaseFile> {
    use sha2::{Digest, Sha256};
    fn collect(dir: &Path, root: &Path, files: &mut BTreeMap<String, ReleaseFile>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, root, files);
            } else {
                let bytes = fs::read(&path).unwrap();
                files.insert(
                    path.strip_prefix(root).unwrap().to_str().unwrap().into(),
                    ReleaseFile {
                        sha256: format!("{:x}", Sha256::digest(&bytes)),
                        raw: bytes.len() as u64,
                    },
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    collect(out, out, &mut files);
    files
}

fn publish_release(
    app: &Path,
    out: &Path,
    inputs_sha256: impl FnOnce() -> String,
) -> Option<ReleaseRow> {
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.into(),
        development: false,
        fragment: None,
    });
    (result.exit_code == 0).then(|| ReleaseRow {
        inputs_sha256: inputs_sha256(),
        files: release_files(out),
    })
}

fn release_file_deltas(old: Option<&ReleaseRow>, new: &ReleaseRow) -> Vec<String> {
    let old_files = old.into_iter().flat_map(|row| row.files.keys());
    let names: BTreeSet<_> = old_files.chain(new.files.keys()).collect();
    names
        .into_iter()
        .filter_map(|file| {
            let before = old.and_then(|row| row.files.get(file));
            let after = new.files.get(file);
            (before != after).then(|| {
                let old_raw = before.map_or(0, |f| f.raw);
                let new_raw = after.map_or(0, |f| f.raw);
                let delta = i128::from(new_raw) - i128::from(old_raw);
                format!("{file}: {delta:+} raw B ({old_raw} -> {new_raw})")
            })
        })
        .collect()
}

fn reconcile_release_archive(
    actual: &ReleaseRows,
    expected: &ReleaseRows,
    selected: &BTreeSet<&str>,
    minimum_accepted: usize,
    archive: &Path,
    export: Option<&Path>,
) -> Result<(), String> {
    let mut compared = 0;
    let mut updates = Vec::new();
    let mut failures = Vec::new();
    if actual.len() < minimum_accepted {
        failures.push(format!(
            "accepted publication floor: measured {}, expected at least {minimum_accepted}",
            actual.len()
        ));
    }
    for (app, row) in actual {
        let old = expected.get(app);
        if old == Some(row) {
            compared += 1;
        } else if selected.contains(app.as_str()) {
            updates.push(app);
        } else {
            let reason = match old {
                None => "missing release archive row".into(),
                Some(old) if old.inputs_sha256 != row.inputs_sha256 => format!(
                    "stale release inputs (recorded {}, measured {})",
                    old.inputs_sha256.get(..8).unwrap_or(&old.inputs_sha256),
                    row.inputs_sha256.get(..8).unwrap_or(&row.inputs_sha256),
                ),
                Some(_) => "release publication bytes changed".into(),
            };
            failures.push(format!("{app}: {reason}; run {}", rerecord_release(app)));
        }
    }
    for app in expected.keys().filter(|app| !actual.contains_key(*app)) {
        failures.push(format!(
            "{app}: release archive row has no accepted app; remove its record from {RELEASE_ARCHIVE}"
        ));
    }
    for app in selected {
        if !actual.contains_key(*app) && !expected.contains_key(*app) {
            failures.push(format!("{app}: {RELEASE_RECORD} must name an accepted app"));
        }
    }
    let rerecorded = if failures.is_empty() {
        if let Some(path) = export {
            fs::write(path, serde_json::to_vec_pretty(actual).unwrap()).unwrap();
        } else {
            for app in &updates {
                recorded::write_at(archive, app, &serde_json::to_value(&actual[*app]).unwrap());
            }
        }
        for app in &updates {
            let changes = release_file_deltas(expected.get(*app), &actual[*app]);
            let changes = if changes.is_empty() {
                "no publication files changed".into()
            } else {
                changes.join(", ")
            };
            eprintln!("re-recorded {app}: {changes}");
        }
        updates.len()
    } else {
        failures.extend(
            updates
                .into_iter()
                .map(|app| format!("{app}: re-recording withheld; resolve the archive failures")),
        );
        0
    };
    eprintln!(
        "release byte identity: {compared} compared, {rerecorded} re-recorded, {} failed",
        failures.len()
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// The apps this sweep does not publish, each with why. The web build refuses an app with an
/// origin collection for want of the collection port; each named app must be refused so, and
/// an app refused so must be named.
const UNPUBLISHED: &[(&str, &str)] = &[(
    "apps/notebook",
    "an origin collection: the web build carries no collection port",
)];

/// Whether the web build refuses `app` for want of the collection port.
fn port_refused(app: &Path) -> bool {
    let out = tempfile::tempdir().unwrap();
    let envelope = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.path().join("site"),
        development: false,
        fragment: None,
    });
    let port = "no target carries the collection port yet";
    (envelope.findings.iter()).any(|d| d.id == "web.input-invalid" && d.message.starts_with(port))
}

/// Compare every accepted release publication with its archived inputs and files.
#[test]
fn release_publications_keep_every_byte() {
    fn apps(dir: &Path, out: &mut Vec<PathBuf>) {
        if dir.join("app.json").is_file() && dir.join("app.contract").is_file() {
            out.push(dir.into());
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && path.file_name().unwrap() != ".exact" {
                apps(&path, out);
            }
        }
    }

    let repo = root();
    let archive = repo.join(RELEASE_ARCHIVE);
    let control = std::env::var_os("EXACT_OMITTED_RELEASE_CONTROL").map(PathBuf::from);
    let export = std::env::var_os("EXACT_OMITTED_RELEASE_EXPORT").map(PathBuf::from);
    let selection = std::env::var_os(RELEASE_RECORD).unwrap_or_default();
    let selection = selection
        .to_str()
        .expect("release recording apps must be UTF-8 paths");
    let selected = selection.split_terminator(',').collect::<BTreeSet<_>>();
    assert!(
        control.is_none() || export.is_some() || selected.is_empty(),
        "set EXACT_OMITTED_RELEASE_EXPORT to a destination when recording against a control"
    );

    let mut offered = Vec::new();
    apps(&repo.join("apps"), &mut offered);
    let mut actual = ReleaseRows::new();
    let mut documents = 0;
    let mut key_failures = Vec::new();
    for app in &offered {
        let temp = tempfile::tempdir().unwrap();
        let relative = app.strip_prefix(&repo).unwrap();
        let name = relative.to_str().unwrap();
        let named = UNPUBLISHED.iter().find(|(app, _)| *app == name);
        let published = publish_release(app, &temp.path().join("site"), || {
            release_input_digest(&repo, relative)
        });
        match (published, named) {
            (Some(row), None) => {
                documents +=
                    window_keys::check_tree(&temp.path().join("site"), name, &mut key_failures);
                actual.insert(name.into(), row);
            }
            (Some(_), Some(_)) => {
                key_failures.push(format!("{name}: named unpublished, published"))
            }
            (None, named) => match (named, port_refused(app)) {
                (Some((_, why)), true) => eprintln!("{name}: not published, {why}"),
                (Some(_), false) => key_failures.push(format!("{name}: refused, not by the port")),
                (None, true) => key_failures.push(format!("{name}: name it in UNPUBLISHED")),
                (None, false) => {}
            },
        }
    }
    eprintln!(
        "release publications: accepted {}/{} offered",
        actual.len(),
        offered.len()
    );
    eprintln!("release window key selection: {documents} documents");
    assert!(key_failures.is_empty(), "{}", key_failures.join("\n"));
    let expected = if let Some(path) = control {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    } else {
        recorded::read(&archive)
            .into_iter()
            .map(|(app, row)| {
                let row = serde_json::from_value(row)
                    .unwrap_or_else(|error| panic!("{app}: invalid release record: {error}"));
                (app, row)
            })
            .collect()
    };
    if let Err(refusal) = reconcile_release_archive(
        &actual,
        &expected,
        &selected,
        25,
        &archive,
        export.as_deref(),
    ) {
        panic!("{refusal}");
    }
}

#[test]
fn release_archive_rejects_stale_missing_and_orphan_rows() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let fixture = "apps/web-fixture";
    let app = repo.join(fixture);
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        include_str!("../../apps/hello/app.json"),
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        include_str!("../../apps/hello/app.contract"),
    )
    .unwrap();
    let input = app.join("input.txt");
    fs::write(&input, "first").unwrap();
    for args in [&["init", "--quiet"][..], &["add", "-f", fixture][..]] {
        assert!(std::process::Command::new("git")
            .current_dir(repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let publish = |name: &str| {
        publish_release(&app, &repo.join(name), || {
            release_input_digest(repo, Path::new(fixture))
        })
    };
    let old = publish("before").unwrap();
    fs::write(input, "changed").unwrap();
    let measured = publish("after").unwrap();
    assert_eq!(old.files, measured.files);
    assert_ne!(old.inputs_sha256, measured.inputs_sha256);

    let actual = ReleaseRows::from([(fixture.into(), measured.clone())]);
    let mut expected = ReleaseRows::from([
        (fixture.into(), old.clone()),
        ("apps/unaccepted-seed".into(), old.clone()),
    ]);
    let check = |actual: &ReleaseRows, expected: &ReleaseRows| {
        reconcile_release_archive(actual, expected, &BTreeSet::new(), 0, repo, None).unwrap_err()
    };
    let failures = check(&actual, &expected);
    assert!(
        failures.contains(&format!(
            "{fixture}: stale release inputs (recorded {}, measured {}); run {}",
            &old.inputs_sha256[..8],
            &measured.inputs_sha256[..8],
            rerecord_release(fixture),
        )),
        "{failures}"
    );
    assert!(
        failures.contains("apps/unaccepted-seed: release archive row has no accepted app"),
        "{failures}"
    );
    expected.remove(fixture).unwrap();
    let failures = check(&actual, &expected);
    assert!(
        failures.contains(&format!(
            "{fixture}: missing release archive row; run {}",
            rerecord_release(fixture)
        )),
        "{failures}"
    );

    fs::write(app.join("app.contract"), "").unwrap();
    assert!(publish("refused").is_none());
    let failures = check(&ReleaseRows::new(), &actual);
    assert!(failures.contains(&format!(
        "{fixture}: release archive row has no accepted app"
    )));
}

#[test]
fn release_recorder_changes_only_selected_rows() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path();
    let fixture = "apps/web-fixture";
    let site = archive.join("site");
    let app = root().join(fixture);
    let digest = || release_input_digest(&root(), Path::new(fixture));
    let row = publish_release(&app, &site, digest).unwrap();
    let mut changed = row.clone();
    let document = site.join("index.html");
    let mut bytes = fs::read(&document).unwrap();
    bytes.push(b' ');
    fs::write(document, bytes).unwrap();
    changed.files = release_files(&site);
    fs::remove_dir_all(site).unwrap();

    let expected = ReleaseRows::from([(fixture.into(), row.clone())]);
    let actual = ReleaseRows::from([(fixture.into(), changed.clone())]);
    recorded::write_at(archive, fixture, &serde_json::to_value(&row).unwrap());
    let export = archive.join("export.json");
    let refusal = reconcile_release_archive(
        &actual,
        &expected,
        &BTreeSet::new(),
        1,
        archive,
        Some(&export),
    )
    .unwrap_err();
    assert!(refusal.contains(&format!("{fixture}: release publication bytes changed")));
    assert!(!export.exists());
    assert_eq!(
        recorded::read(archive)[fixture],
        serde_json::to_value(&row).unwrap()
    );

    assert_eq!(
        release_file_deltas(Some(&row), &changed),
        [format!(
            "index.html: +1 raw B ({} -> {})",
            row.files["index.html"].raw, changed.files["index.html"].raw
        )]
    );
    let selected = BTreeSet::from([fixture]);
    let mut incomplete = actual.clone();
    incomplete.insert("apps/unselected-seed".into(), row);
    let refusal =
        reconcile_release_archive(&incomplete, &expected, &selected, 1, archive, None).unwrap_err();
    assert!(refusal.contains("apps/unselected-seed: missing release archive row"));
    assert!(refusal.contains(&format!("{fixture}: re-recording withheld")));
    assert_eq!(
        recorded::read(archive)[fixture],
        serde_json::to_value(&expected[fixture]).unwrap()
    );

    reconcile_release_archive(&actual, &expected, &selected, 1, archive, None).unwrap();
    assert_eq!(
        recorded::read(archive)[fixture],
        serde_json::to_value(&changed).unwrap()
    );
}

fn design_app(design: &str) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("app.json"),
        include_str!("../../apps/hello/app.json"),
    )
    .unwrap();
    fs::write(temp.path().join("app.contract"), "component App\n  view\n    button color=\"control.accent\" testId=\"primary\"\n      text \"Action\"\n").unwrap();
    fs::write(temp.path().join("app.forma"), design).unwrap();
    temp
}

const TWO_HOP: &str = "forma test\n\ndials\n  accent: color = inherit\n\ntheme\n  brand = accent\n  control.accent = brand\n";

fn shared_style_app(design: &str) -> tempfile::TempDir {
    let app = design_app(design);
    fs::write(
        app.path().join("app.contract"),
        "style Accent\n  color=\"control.accent\"\ncomponent App\n  view\n    column\n      text \"Shared\" class=Accent testId=\"primary\"\n      text \"Override\" class=Accent color=\"#765432\" testId=\"override\"\n",
    )
    .unwrap();
    app
}

fn read_design(design: &str) -> Result<serde_json::Value, String> {
    let app = design_app(design);
    read_test_style(app.path(), "primary")
}

fn read_test_style(app: &Path, id: &str) -> Result<serde_json::Value, String> {
    read_test_style_with_table(app, id, None)
}

fn read_test_style_with_table(
    app: &Path,
    id: &str,
    table: Option<&[u8]>,
) -> Result<serde_json::Value, String> {
    let mut engine = contract::compile_path(&app.join("app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&app.join("app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })?;
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
    else {
        panic!("mounted primary")
    };
    let trace = match table {
        Some(bytes) => engine.style_trace_from(node, "text_color", bytes),
        None => engine.style_trace(node, "text_color"),
    }?;
    Ok(serde_json::to_value(trace).unwrap())
}
#[test]
fn two_hop_omitted_alias_is_refused_by_name() {
    let e = read_design(TWO_HOP).unwrap_err();
    assert!(e.contains("dial-provenance.chain"), "{e}");
}
#[test]
fn when_between_inherited_dials_is_refused_by_name() {
    let e = read_design(WHEN).unwrap_err();
    assert!(e.contains("dial-provenance.when"), "{e}");
}
#[test]
fn computed_literal_dial_keeps_the_emitted_token_origin() {
    let t = read_design(COMPUTED_LITERAL).unwrap();
    assert_eq!(t[0]["origin"]["kind"], "token");
    assert_eq!(t[0]["origin"]["name"], "control.accent");
}
#[test]
fn computed_inherited_dial_keeps_its_existing_refusal() {
    let e = read_design("forma test\n\ndials\n  accent: color = inherit\n\ntheme\n  control.accent = color-mix(in srgb, accent 60%, white)\n").unwrap_err();
    assert!(e.contains("forma.inherit-computed"), "{e}");
}

#[test]
fn publication_fixtures_query_work() {
    let temp = tempfile::tempdir().unwrap();
    let export = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let dest = export.as_deref().unwrap_or(temp.path());
    let mut accepted = 0;
    for selection in ["static", "live", "routes-scroll"] {
        for kind in ["nodes", "dials"] {
            for count in [8, 64, 512] {
                let app = tempfile::tempdir().unwrap();
                fs::write(
                    app.path().join("app.json"),
                    include_str!("../../apps/hello/app.json"),
                )
                .unwrap();
                let mut source = String::new();
                if selection == "routes-scroll" {
                    source.push_str(
                        "routes nav\n  home \"/\" render=build\n  away \"/away\" render=build\n\n",
                    );
                }
                source.push_str("component App\n");
                if selection != "static" {
                    source
                        .push_str("  state count = 0\n  action increment\n    count = count + 1\n");
                }
                source.push_str(if selection == "routes-scroll" {
                    "  view\n    column height=64 overflow-y=\"scroll\"\n"
                } else {
                    "  view\n    column\n"
                });
                for i in 0..if kind == "nodes" { count } else { 0 } {
                    source.push_str(&format!("      text \"Retained {i}\"\n"));
                }
                source.push_str("      button color=\"control.accent\" testId=\"primary\"");
                if selection != "static" {
                    source.push_str(" press=increment");
                }
                source.push_str("\n        text \"Action\"\n");
                if selection != "static" {
                    source.push_str("      text `${count}` testId=\"count\"\n");
                }
                let mut design = String::from("forma counts\n\ndials\n  accent: color = inherit\n");
                for i in 0..if kind == "dials" { count } else { 0 } {
                    design.push_str(&format!("  spare{i}: color = inherit\n"));
                }
                design.push_str("\ntheme\n  control.accent = accent\n");
                for i in 0..if kind == "dials" { count } else { 0 } {
                    design.push_str(&format!("  extra{i} = spare{i}\n"));
                }
                fs::write(app.path().join("app.contract"), &source).unwrap();
                fs::write(app.path().join("app.forma"), &design).unwrap();
                let out = dest.join(format!("{selection}-{kind}-{count}"));
                let result = exact_static_web::build(&exact_static_web::Build {
                    app: app.path().into(),
                    out,
                    development: true,
                    fragment: None,
                });
                assert_eq!(
                    result.exit_code, 0,
                    "{selection}/{kind}/{count}: {:?}",
                    result.findings
                );
                accepted += 1;
            }
        }
    }
    assert_eq!(accepted, 18, "every generated publication is accepted");
    eprintln!("query law publications: {accepted}/18 offered inputs accepted");
}

const SIMPLE: &str =
    "forma test\n\ndials\n  accent: color = inherit\n\ntheme\n  control.accent = accent\n";
const WHEN: &str = "forma test\n\naxes\n  tone = a | b\n\ndials\n  accent: color = inherit\n  other: color = inherit\n\ntheme\n  control.accent = accent\n    when tone=b: other\n";
const COMPUTED_LITERAL: &str = "forma test\n\ndials\n  accent: color = #245f93\n\ntheme\n  control.accent = color-mix(in srgb, accent 60%, white)\n";

fn named_refusal(app: &Path, id: &str) -> Result<(), String> {
    match read_test_style(app, "primary") {
        Err(refusal) if refusal.split_once(':').map(|(name, _)| name) == Some(id) => Ok(()),
        result => Err(format!("expected {id}, got {result:?}")),
    }
}

#[test]
fn publication_fixtures_named_refusals() {
    for (name, design, id) in [
        ("two-hop", TWO_HOP, "dial-provenance.chain"),
        ("when", WHEN, "dial-provenance.when"),
    ] {
        let app = design_app(design);
        publish_fixture(app.path(), name, true);
        publish_fixture(app.path(), &format!("{name}-release"), false);
        named_refusal(app.path(), id).unwrap();
        let seed = design_app(SIMPLE);
        assert!(
            named_refusal(seed.path(), id)
                .unwrap_err()
                .contains("got Ok"),
            "the supported alias must fail the same refusal assertion"
        );
    }
}

#[test]
fn publication_fixtures_computed_literal() {
    let app = design_app(COMPUTED_LITERAL);
    publish_fixture(app.path(), "computed-literal", true);
    publish_fixture(app.path(), "computed-literal-release", false);
    let trace = read_test_style(app.path(), "primary").unwrap();
    assert_eq!(trace[0]["origin"]["kind"], "token");
    assert_eq!(trace[0]["origin"]["name"], "control.accent");
}

fn publish_fixture(app: &Path, name: &str, development: bool) {
    let temp = tempfile::tempdir().unwrap();
    let export = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let dest = export.as_deref().unwrap_or(temp.path());
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: dest.join(name),
        development,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{name}: {:?}", result.findings);
}

#[test]
fn publication_fixtures_state_look() {
    for (design, fixture) in [(SIMPLE, "state-look"), (TWO_HOP, "state-look-two-hop")] {
        let app = design_app(design);
        fs::write(
            app.path().join("app.contract"),
            "component App\n  view\n    text testId=\"primary\" \"Hello\"\n      :hover\n        color=\"control.accent\"\n",
        ).unwrap();
        if design == SIMPLE {
            let trace = read_test_style(app.path(), "primary").unwrap();
            chain(&trace).unwrap();
            assert_eq!(trace[0]["origin"]["record"]["applying"]["line"], 5);
            assert_eq!(trace[0]["origin"]["record"]["applying"]["col"], 9);
            publish_fixture(app.path(), "state-look-release", false);

            let (plan, map) = contract::compile_path_mapped_with_omissions(
                &app.path().join("app.contract"),
                false,
            )
            .unwrap();
            let seed = map.selection_table(&plan.encode(), app.path()).unwrap();
            let trace = read_test_style_with_table(app.path(), "primary", Some(&seed)).unwrap();
            assert!(chain(&trace)
                .unwrap_err()
                .contains("missing omitted accent chain"));
        } else {
            named_refusal(app.path(), "dial-provenance.chain").unwrap();
        }
        publish_fixture(app.path(), fixture, true);
    }
}

#[test]
fn publication_fixtures_app_token_wins() {
    let app = design_app(SIMPLE);
    let package = app.path().join("node_modules/control");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"control","version":"1.0.0","exports":{".":"./index.contract"}}"#,
    )
    .unwrap();
    fs::write(
        package.join("index.contract"),
        "component Label\n  view\n    text \"Package\"\n",
    )
    .unwrap();
    fs::write(
        package.join("control.forma"),
        "forma control\n\ntheme\n  control.accent = #abcdef\n",
    )
    .unwrap();
    fs::write(
        app.path().join("app.contract"),
        "use Label from \"control\"\ncomponent App\n  view\n    column\n      Label()\n      text \"App\" testId=\"primary\" color=\"control.accent\"\n",
    ).unwrap();
    for (name, development) in [("app-token", true), ("app-token-release", false)] {
        publish_fixture(app.path(), name, development);
    }
    let trace = read_test_style(app.path(), "primary").unwrap();
    chain(&trace).unwrap();
    let record = &trace[0]["origin"]["record"];
    assert_eq!(record["alias"]["file"], "app.forma");
    assert_eq!(record["declaration"]["file"], "app.forma");

    fs::rename(
        app.path().join("app.forma"),
        app.path().join("theme.design"),
    )
    .unwrap();
    let config = app.path().join("app.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    manifest["forma"] = "theme.design".into();
    fs::write(config, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let trace = read_test_style(app.path(), "primary").unwrap();
    chain(&trace).unwrap();
    assert_eq!(
        trace[0]["origin"]["record"]["alias"]["file"],
        "theme.design"
    );

    fs::remove_file(app.path().join("theme.design")).unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/hello/app.json"),
    )
    .unwrap();
    let seed = read_test_style(app.path(), "primary").unwrap();
    assert_eq!(seed[0]["origin"]["kind"], "token");
    assert_eq!(seed[0]["value"], "#abcdefff");
    assert!(chain(&seed)
        .unwrap_err()
        .contains("missing omitted accent chain"));
}

#[test]
fn shared_style_retains_its_omitted_binding_and_the_winning_override() {
    let app = shared_style_app(include_str!("../../apps/forma-starter/app.forma"));
    let trace = read_test_style(app.path(), "primary").unwrap();
    shared_omission(&trace).unwrap();
    assert_eq!(trace[0]["origin"]["record"]["applying"]["line"], 2);
    chain(&trace).unwrap();
    let trace = read_test_style(app.path(), "override").unwrap();
    assert_eq!(trace[0]["origin"]["kind"], "authored");
    assert_eq!(trace[0]["value"], "#765432ff");

    let (plan, map) =
        contract::compile_path_mapped_with_omissions(&app.path().join("app.contract"), false)
            .unwrap();
    let seed = map.selection_table(&plan.encode(), app.path()).unwrap();
    let trace = read_test_style_with_table(app.path(), "primary", Some(&seed)).unwrap();
    assert_eq!(trace[0]["origin"]["kind"], "default");
    assert_eq!(
        shared_omission(&trace),
        Err("missing shared omitted origin")
    );
}

fn shared_omission(trace: &serde_json::Value) -> Result<(), &'static str> {
    if trace[0]["origin"]["kind"] == "omitted" {
        Ok(())
    } else {
        Err("missing shared omitted origin")
    }
}

#[test]
fn shared_style_refuses_a_two_hop_omitted_alias_by_name() {
    let app = shared_style_app(TWO_HOP);
    let e = read_test_style(app.path(), "primary").unwrap_err();
    assert!(e.contains("dial-provenance.chain"), "{e}");
    assert_eq!(
        read_test_style(app.path(), "override").unwrap()[0]["origin"]["kind"],
        "authored"
    );
}

#[test]
fn publication_fixtures_shared_style() {
    let temp = tempfile::tempdir().unwrap();
    let export = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let dest = export.as_deref().unwrap_or(temp.path());
    let design = include_str!("../../apps/forma-starter/app.forma");
    for (name, design, development) in [
        ("shared-style", design, true),
        ("shared-style-release", design, false),
        ("shared-style-two-hop", TWO_HOP, true),
    ] {
        let app = shared_style_app(design);
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.path().into(),
            out: dest.join(name),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{name}: {:?}", result.findings);
    }
}

#[test]
fn omitted_radius_expansion_is_refused_by_name() {
    let mut engine = contract::compile_path(&root().join("apps/forma-starter/app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&root().join("apps/forma-starter/app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })
        .unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "starter-primary".into(),
        })
        .unwrap()
    else {
        panic!("mounted primary")
    };
    for property in [
        "border_radius_top_left",
        "border_radius_top_right",
        "border_radius_bottom_left",
        "border_radius_bottom_right",
    ] {
        let refusal = engine.style_trace(node, property).unwrap_err();
        assert!(refusal.contains("dial-provenance.kind"), "{refusal}");
    }
}

#[test]
fn publication_fixtures_explicit_clears() {
    let temp = tempfile::tempdir().unwrap();
    let export = std::env::var_os("EXACT_OMITTED_PUBLICATIONS").map(std::path::PathBuf::from);
    let dest = export.as_deref().unwrap_or(temp.path());
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/hello/app.json"),
    )
    .unwrap();
    fs::write(
        app.path().join("app.contract"),
        "component App\n  view\n    column\n      column color=\"#112233\" font-size=20 testId=\"outer\"\n        column color=\"inherit\" font-size=\"inherit\" testId=\"mid-inherit\"\n          text \"Leaf\" testId=\"leaf-inherit\"\n        column color=\"unset\" testId=\"mid-unset\"\n          text \"Leaf\" testId=\"leaf-unset\"\n        column color=\"currentColor\" testId=\"mid-current\"\n          text \"Leaf\" testId=\"leaf-current\"\n      column color=\"inherit\" testId=\"bare-inherit\"\n        text \"Bare\" testId=\"bare-leaf\"\n",
    )
    .unwrap();
    let mut engine = contract::compile_path(&app.path().join("app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&app.path().join("app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })
        .unwrap();
    engine.open("/").unwrap();
    let mut expected = serde_json::Map::new();
    for (id, prop) in [
        ("mid-inherit", "text_color"),
        ("leaf-inherit", "text_color"),
        ("mid-inherit", "font_size"),
        ("leaf-inherit", "font_size"),
        ("mid-unset", "text_color"),
        ("leaf-unset", "text_color"),
        ("mid-current", "text_color"),
        ("leaf-current", "text_color"),
        ("bare-inherit", "text_color"),
        ("bare-leaf", "text_color"),
    ] {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("missing {id}");
        };
        let trace = serde_json::to_value(engine.style_trace(node, prop).unwrap()).unwrap();
        expected.insert(format!("{id}:{prop}"), trace);
    }
    fs::create_dir_all(dest).unwrap();
    fs::write(
        dest.join("explicit-clears.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.path().into(),
        out: dest.join("explicit-clears"),
        development: true,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
}
