use super::{build, fs, hourly, root, Options, Result, Simulator, Value};
use std::{path::Path, process::Command, time::Instant};

#[test]
#[ignore = "measures UIKit list window moves on a dedicated simulator"]
fn list_window_apply_work() -> Result<()> {
    if std::env::var_os("EXACT_TEST_BOOTED_SIMULATOR").is_some() {
        return Err(
            "unset EXACT_TEST_BOOTED_SIMULATOR so the window test owns its simulator".into(),
        );
    }
    let scratch = root().join("target/list-window-apply");
    let Some(products) = std::env::var_os("EXACT_LIST_WINDOW_PRODUCTS") else {
        let products = scratch.join(format!("products-{}", std::process::id()));
        let status = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "window_work::list_window_apply_work",
            ])
            .env("EXACT_LIST_WINDOW_PRODUCTS", &products)
            .env("EXACT_HOURLY_PRODUCTS", &products)
            .env_remove("EXACT_HOURLY_SHARED_PRODUCTS")
            .status()
            .map_err(|e| e.to_string())?;
        if products.exists() {
            fs::remove_dir_all(products).map_err(|e| e.to_string())?;
        }
        assert!(status.success(), "the list window check failed");
        return Ok(());
    };
    hourly::catalogue(true)?;
    let products = Path::new(&products);
    let mut builds = Vec::new();
    for (rows, app) in [(100, "apple-list-loopback"), (10_000, "apple-list")] {
        let source = source(products, rows)?;
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                app,
                &source,
            )?;
            builds.push((rows, development, product));
        }
    }

    let started = Instant::now();
    let mut device = Simulator::named(&format!("list-window-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut failures = Vec::new();
        let mut dev_counts: Vec<(usize, Vec<Value>)> = Vec::new();
        for (rows, development, product) in builds {
            device.install(&product)?;
            let mode = if development {
                "development"
            } else {
                "release"
            };
            let name = format!("list-window-{rows}.json");
            let report = device.documents(&product)?.join(&name);
            if report.exists() {
                fs::remove_file(report).map_err(|e| e.to_string())?;
            }
            let pid = device.start(
                &product,
                &["--list-suite", "--list-window-work", &rows.to_string()],
            )?;
            let reading = device.tree(&product, &name, pid);
            device.stop(pid)?;
            let reading = reading?;
            eprintln!("{rows} rows {mode}: {reading}");
            let behavior = reading["failures"]
                .as_array()
                .ok_or("no behavior results")?;
            if !behavior.is_empty() {
                failures.push(format!("{rows} rows {mode}: {behavior:?}"));
            }
            let moves = reading["readings"].as_array().ok_or("no move results")?;
            if moves.len() != 10 {
                failures.push(format!("{rows} rows {mode}: {}/10 moves ran", moves.len()));
            }
            if !development {
                continue;
            }
            // Row rebinding (LLP 1078) reuses mounted row views and minimal sibling ordering
            // avoids re-adding already ordered rows; counts stay independent of list length.
            let mut move_work = Vec::with_capacity(moves.len());
            for move_ in moves {
                let entered = move_["entered"].as_u64().ok_or("no entered count")?;
                let counts = &move_["work"];
                if let Some(failure) = parenting_failure(move_, entered)? {
                    failures.push(format!("{rows} rows {}: {failure}", move_["end"]));
                }
                let created = counts.get("created").and_then(Value::as_u64).unwrap_or(0);
                if created > 0 {
                    failures.push(format!(
                        "{rows} rows {} {}: created {created} views instead of reusing rows",
                        move_["end"], move_["shift"]
                    ));
                }
                move_work.push(counts.clone());
            }
            dev_counts.push((rows, move_work));
        }
        if dev_counts.len() == 2 && dev_counts[0].1 != dev_counts[1].1 {
            failures.push(format!(
                "{} rows work {:?} differs from {} rows work {:?}",
                dev_counts[0].0, dev_counts[0].1, dev_counts[1].0, dev_counts[1].1
            ));
        }
        if !failures.is_empty() {
            return Err(failures.join("\n").into());
        }
        Ok(())
    })();
    let deleted = device.delete();
    eprintln!("List window simulator: {:.2?}", started.elapsed());
    result?;
    deleted
}

fn source(scratch: &Path, rows: usize) -> Result<std::path::PathBuf> {
    let source = scratch.join(rows.to_string());
    fs::create_dir_all(&source).map_err(|e| e.to_string())?;
    let fixture = root().join("apps/apple-list");
    fs::copy(fixture.join("app.json"), source.join("app.json")).map_err(|e| e.to_string())?;
    std::os::unix::fs::symlink(fixture.join("data"), source.join("data"))
        .map_err(|e| e.to_string())?;
    let path = source.join("app.contract");
    let authored = include_str!("window.contract");
    assert_eq!(authored.matches("ROW_COUNT").count(), 1);
    fs::write(&path, authored.replace("ROW_COUNT", &rows.to_string()))
        .map_err(|e| e.to_string())?;
    Ok(path)
}

fn parenting_failure(move_: &Value, entered: u64) -> Result<Option<String>> {
    let work = &move_["work"];
    let parented = work.get("parented").and_then(Value::as_u64).unwrap_or(0);
    let scene_count = move_["sceneOrder"]
        .as_array()
        .ok_or("no scene order")?
        .len() as u64;
    if parented > scene_count {
        return Ok(Some(format!(
            "parented {parented} views for {entered} entering rows, exceeding {scene_count} mounted rows"
        )));
    }
    let scene_set: std::collections::BTreeSet<_> = move_["sceneOrder"]
        .as_array()
        .ok_or("no scene order")?
        .iter()
        .map(|id| id.as_u64().ok_or("invalid node ID"))
        .collect::<std::result::Result<_, _>>()?;
    for id in move_["parentedIDs"].as_array().ok_or("no parented IDs")? {
        let id = id.as_u64().ok_or("invalid parented ID")?;
        if !scene_set.contains(&id) {
            return Ok(Some(format!(
                "parented unexpected non-row view {id} outside {scene_set:?}"
            )));
        }
    }
    Ok(None)
}
