use exact_static_web::{build_with_cold_entries, Build, ColdEntries};
use serde_json::Value;
use std::{fs, path::Path, thread};

pub fn fixture_jobs<T: Sync, U: Send>(items: &[T], run: impl Fn(&T) -> U + Sync) -> Vec<U> {
    let workers = thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 8));
    thread::scope(|scope| {
        let jobs: Vec<_> = items
            .chunks(items.len().div_ceil(workers).max(1))
            .map(|chunk| scope.spawn(|| chunk.iter().map(&run).collect::<Vec<_>>()))
            .collect();
        jobs.into_iter()
            .flat_map(|job| job.join().unwrap())
            .collect()
    })
}

pub fn publish(
    root: &Path,
    id: &str,
    source: &str,
    manifest_fields: impl IntoIterator<Item = (&'static str, Value)>,
    modes: &[&str],
) -> Vec<Option<String>> {
    publish_with_cold_entries(
        root,
        id,
        source,
        manifest_fields,
        modes,
        ColdEntries::Automatic,
    )
}

pub fn publish_with_cold_entries(
    root: &Path,
    id: &str,
    source: &str,
    manifest_fields: impl IntoIterator<Item = (&'static str, Value)>,
    modes: &[&str],
    cold_entries: ColdEntries,
) -> Vec<Option<String>> {
    let app = root.join("apps").join(id);
    fs::create_dir_all(&app).unwrap();
    let template = include_str!("../../../apps/hello/app.json")
        .replace("  \"contractEdition\": \"slate-1\",\n", "")
        .into_bytes();
    let mut fields = manifest_fields.into_iter().peekable();
    if fields.peek().is_none() {
        fs::write(app.join("app.json"), template).unwrap();
    } else {
        let mut manifest: Value = serde_json::from_slice(&template).unwrap();
        for (key, value) in fields {
            manifest[key] = value;
        }
        fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    }
    fs::write(app.join("app.contract"), source).unwrap();
    modes
        .iter()
        .map(|&mode| {
            let result = build_with_cold_entries(
                &Build {
                    app: app.clone(),
                    out: root.join("sites").join(id).join(mode),
                    development: mode == "development",
                    fragment: None,
                },
                cold_entries,
            );
            (result.exit_code != 0).then(|| format!("{id}/{mode}: {:?}", result.findings))
        })
        .collect()
}
