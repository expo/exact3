use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

type Counts = BTreeMap<String, usize>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    #[serde(default)]
    app: Vec<App>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct App {
    directory: String,
    llp: String,
    errors: Counts,
}

pub struct Ahead {
    apps: BTreeMap<PathBuf, App>,
}

impl Ahead {
    pub fn load(root: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(root.join("apps/ahead.toml"))
            .map_err(|e| format!("apps/ahead.toml: {e}; restore the ledger"))?;
        let ledger: Ledger = toml::from_str(&text)
            .map_err(|e| format!("apps/ahead.toml: {e}; repair the ledger"))?;
        let mut apps = BTreeMap::new();
        for app in ledger.app {
            let directory = root.join(&app.directory);
            if !directory.is_dir() {
                return Err(format!(
                    "{}: ledger directory does not exist; delete its row from apps/ahead.toml or restore the app",
                    app.directory
                ));
            }
            if app.llp.trim().is_empty()
                || app.errors.is_empty()
                || app.errors.values().any(|count| *count == 0)
            {
                return Err(format!(
                    "{}: name the LLP section and nonzero error counts in apps/ahead.toml",
                    app.directory
                ));
            }
            let path = directory.join("app.contract").canonicalize().map_err(|e| {
                format!(
                    "{}: {e}; restore app.contract or delete its ledger row",
                    app.directory
                )
            })?;
            if apps.insert(path, app).is_some() {
                return Err("apps/ahead.toml: duplicate app; keep one row per directory".into());
            }
        }
        let ahead = Self { apps };
        // Check every row even if a sweep reaches its root through another app's imports.
        for path in ahead.apps.keys() {
            ahead.check(path, None)?;
        }
        Ok(ahead)
    }

    /// Compile a recorded app, or leave an unrecorded source to its sweep.
    pub fn check(&self, path: &Path, source: Option<&str>) -> Result<bool, String> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let Some(app) = self.apps.get(&path) else {
            return Ok(false);
        };
        let result = match source {
            Some(source) => contract::compile_path_source_all(&path, source, false),
            None => contract::compile_path_all(&path, false),
        };
        let mut observed = Counts::new();
        if let Err(errors) = &result {
            for error in errors.iter().filter(|error| !error.is_warning()) {
                *observed.entry(error.id.clone()).or_default() += 1;
            }
        }
        if result.is_ok() || observed != app.errors {
            let fix = if result.is_ok() {
                "the compiler now accepts the app; delete its row from apps/ahead.toml"
            } else {
                "the errors changed; update its row in apps/ahead.toml"
            };
            return Err(format!(
                "{} ({}): recorded errors {:?}; observed errors {observed:?}; {fix}",
                app.directory, app.llp, app.errors
            ));
        }
        Ok(true)
    }
}

#[test]
fn a_ledger_row_for_a_compiling_app_is_refused() {
    let dir = std::env::temp_dir().join(format!("exact-ahead-compiles-{}", std::process::id()));
    let app = dir.join("apps/ready");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"ready\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("apps/ahead.toml"),
        r#"
[[app]]
directory = "apps/ready"
llp = "LLP 1177.007 §4"
errors = { lower-unknown-attr = 1 }
"#,
    )
    .unwrap();
    let error = Ahead::load(&dir)
        .err()
        .expect("a compiling app must leave the ledger");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(error, "apps/ready (LLP 1177.007 §4): recorded errors {\"lower-unknown-attr\": 1}; observed errors {}; the compiler now accepts the app; delete its row from apps/ahead.toml");
}

#[test]
fn a_ledger_row_for_a_missing_directory_is_refused() {
    let dir = std::env::temp_dir().join(format!("exact-ahead-missing-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("apps")).unwrap();
    std::fs::write(
        dir.join("apps/ahead.toml"),
        r#"
[[app]]
directory = "apps/missing"
llp = "LLP 1177.007 §4"
errors = { lower-unknown-attr = 1 }
"#,
    )
    .unwrap();
    let error = Ahead::load(&dir)
        .err()
        .expect("a missing directory must leave the ledger");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(error, "apps/missing: ledger directory does not exist; delete its row from apps/ahead.toml or restore the app");
}

#[test]
fn changed_error_ids_and_counts_are_refused_but_warnings_are_allowed() {
    let dir = std::env::temp_dir().join(format!("exact-ahead-errors-{}", std::process::id()));
    let app = dir.join("apps/future");
    std::fs::create_dir_all(&app).unwrap();
    let path = app.join("app.contract");
    let source = "component App\n  state n = 0\n  action go\n    n = n + 1\n  view\n    column\n      button press=go aria-label=\"Add\"\n        image \"symbol:plus\"\n      image \"symbol:add\" missing-priority=\"high\" missing-loading=\"lazy\"\n";
    std::fs::write(&path, source).unwrap();
    let (result, warnings) = contract::compile_path_all_with_warnings(&path, false);
    assert!(result.is_err());
    assert!(warnings
        .iter()
        .any(|warning| warning.id == "lower-symbol-alias"));
    std::fs::write(
        dir.join("apps/ahead.toml"),
        r#"
[[app]]
directory = "apps/future"
llp = "LLP 1177.007 §4"
errors = { lower-unknown-attr = 2 }
"#,
    )
    .unwrap();
    let ahead = Ahead::load(&dir).unwrap();
    for changed in [
        source.replace(" missing-loading=\"lazy\"", ""),
        source.replace(
            "missing-priority=\"high\"",
            "missing-priority=\"high\" missing-decoding=\"async\"",
        ),
        source.replace("missing-priority=\"high\"", "width=\"invalid\""),
    ] {
        let error = ahead.check(&path, Some(&changed)).unwrap_err();
        assert!(error.contains("apps/future"), "{error}");
        assert!(
            error.contains("recorded errors {\"lower-unknown-attr\": 2}"),
            "{error}"
        );
        assert!(error.contains("observed errors"), "{error}");
        assert!(
            error.contains("delete its row") || error.contains("update its row"),
            "{error}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
