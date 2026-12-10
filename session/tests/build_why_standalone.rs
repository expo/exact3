//! Read the receipts of two standalone bakes without starting a session.
mod support;
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const BEFORE: &str = "component App\n  view\n    text \"Before\"\n";
const AFTER: &str = "component App\n  view\n    text \"After\"\n";
const ID: &str = "session.why-unanswered";

fn fixture(app: &Path) {
    fs::create_dir(app).unwrap();
    fs::write(app.join("app.contract"), BEFORE).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Build why","app":{"name":"Build why","id":"dev.exact.build-why"}}"#,
    )
    .unwrap();
}

fn bake_command(app: &Path, out: &Path) -> Command {
    let mut command = Command::new(support::exact_binary());
    command
        .current_dir(app)
        .args(["--static-web", "build", ".", "--out"])
        .arg(out);
    command
}

fn bake(app: &Path, out: &Path, flags: &[&str]) -> std::process::Output {
    bake_command(app, out).args(flags).output().unwrap()
}

fn why(app: &Path, out: &Path) -> Value {
    support::exact(app, &["why", out.to_str().unwrap()]).unwrap()
}

fn accepts(answer: &Value) -> Result<(), &str> {
    if answer["verdict"] != "pass" {
        return Err(answer["findings"][0]["message"].as_str().unwrap());
    }
    let result = &answer["result"];
    let steps = &result["why"]["build"]["steps"];
    if steps[0]["name"] != "publication" || steps[0]["status"] != "rebuilt" {
        return Err("the publication step was rebuilt");
    }
    if steps[0]["inputs"] != serde_json::json!([{"file": "app.contract", "range": [3, 11, 3, 17]}])
    {
        return Err("the build must name the changed old source range");
    }
    Ok(())
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_symlink() {
            let target = fs::read_link(entry.path()).unwrap();
            files.push((name, target.as_os_str().as_encoded_bytes().to_vec()));
        } else if entry.path().is_dir() {
            files.extend(
                snapshot(&entry.path())
                    .into_iter()
                    .map(|(file, bytes)| (format!("{name}/{file}"), bytes)),
            );
        } else {
            files.push((name, fs::read(entry.path()).unwrap()));
        }
    }
    files.sort();
    files
}

#[test]
fn standalone_build_why_holds_and_refuses_bad_records() {
    for mode in [None, Some("--dev")] {
        let scratch = support::Scratch::new(if mode.is_some() {
            "why-dev"
        } else {
            "why-release"
        });
        let app = scratch.0.join("app");
        let foreign = scratch.0.join("other");
        fixture(&app);
        fixture(&foreign);
        let first = scratch.0.join("first");
        let built = bake(&app, &first, &mode.into_iter().collect::<Vec<_>>());
        assert!(built.status.success(), "{:?}", built);
        let answer = why(&app, &first);
        assert_eq!(answer["verdict"], "pass", "first bake why: {answer}");
        let build = &answer["result"]["why"]["build"];
        assert_eq!(
            build["target"],
            first.canonicalize().unwrap().to_str().unwrap()
        );
        assert!(build["previous_key"].is_null());
        assert_eq!(build["steps"][0]["status"], "rebuilt");
        let first_key = build["key"].as_str().unwrap();
        assert_eq!(first_key.len(), 64);
        let relative = support::exact(&scratch.0, &["why", "./first"]).unwrap();
        assert_eq!(relative["result"]["why"]["build"], *build);

        fs::write(app.join("app.contract"), AFTER).unwrap();
        let second = scratch.0.join("second");
        let mut flags = vec!["--json", "--previous", first.to_str().unwrap()];
        flags.extend(mode);
        let baked = bake(&app, &second, &flags);
        let e: Value = serde_json::from_slice(&baked.stdout).unwrap();
        assert!(baked.status.success(), "{e}");
        let all = snapshot(&scratch.0);
        let answer = why(&app, &second);
        assert_eq!(answer["verdict"], "pass", "{answer}");
        assert_eq!(answer["result"]["why"]["build"]["previous_key"], first_key);
        let key = &answer["result"]["why"]["build"]["key"];
        assert_ne!(key, first_key);
        assert_eq!(*key, e["receipt"]["input"]["inputs_sha256"]);
        accepts(&answer).unwrap();
        assert_eq!(snapshot(&scratch.0), all, "why wrote files");
        let filenames: Vec<_> = snapshot(&second)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let mut expected = vec!["404.html", "index.html"];
        if mode.is_some() {
            expected.push("provenance.json");
        }
        assert_eq!(filenames, expected);
        assert_ne!(
            snapshot(&first),
            snapshot(&second),
            "the edit reached no artifact"
        );

        let sidecar = fs::read_dir(&scratch.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("exact-build")
                    && serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["build"]
                        ["target"]
                        == second.canonicalize().unwrap().to_str().unwrap()
            })
            .expect("the sibling receipt addresses the accepted output");
        let bytes = fs::read(&sidecar).unwrap();
        let mut record: Value = serde_json::from_slice(&bytes).unwrap();
        record["build"]["steps"][0]["status"] = "reused".into();
        fs::write(&sidecar, serde_json::to_vec(&record).unwrap()).unwrap();
        let answer = why(&app, &second);
        assert_eq!(answer["findings"][0]["id"], ID, "{answer}");
        let failed = accepts(&answer).unwrap_err();
        assert_eq!(
            failed,
            "The build record must mark the standalone publication step rebuilt"
        );
        println!("seed refused: {failed}");

        let refuse = |from: &Path, text: &str| {
            let before = snapshot(&scratch.0);
            let e = why(from, &second);
            assert_eq!(e["findings"][0]["id"], ID, "{e}");
            assert_eq!(e["findings"][0]["message"], text, "{e}");
            assert!(e["result"].is_null(), "{e}");
            assert_eq!(snapshot(&scratch.0), before, "refused why wrote files");
            println!("{ID}: {text}");
        };
        record["toolchain"] = "another-revision".into();
        fs::write(&sidecar, serde_json::to_vec(&record).unwrap()).unwrap();
        refuse(
            &app,
            "The build record belongs to a different toolchain revision",
        );
        fs::write(&sidecar, &bytes[..bytes.len() / 2]).unwrap();
        refuse(&app, "The build record is truncated or invalid");
        fs::remove_file(&sidecar).unwrap();
        refuse(&app, "The output has no build record");
        fs::write(&sidecar, &bytes).unwrap();
        refuse(&foreign, "The build record belongs to a different app");

        let before = snapshot(&scratch.0);
        let refused = bake(&app, &second, &flags);
        assert!(!refused.status.success(), "{refused:?}");
        assert_eq!(snapshot(&scratch.0), before, "refused bake wrote files");

        let blocked = scratch.0.join("blocked");
        std::os::unix::fs::symlink("absent", &blocked).unwrap();
        let before = snapshot(&scratch.0);
        let aborted = bake(&app, &blocked, &flags);
        assert!(!aborted.status.success(), "{aborted:?}");
        let e: Value = serde_json::from_slice(&aborted.stdout).unwrap();
        assert_eq!(e["findings"][0]["id"], "web.environment", "{e}");
        assert!(
            e["findings"][0]["message"]
                .as_str()
                .unwrap()
                .starts_with("Cannot publish staging directory"),
            "{e}"
        );
        assert_eq!(
            snapshot(&scratch.0),
            before,
            "aborted publication wrote files"
        );
        fs::remove_file(&blocked).unwrap();
        assert!(bake(&app, &blocked, &flags).status.success());
        accepts(&why(&app, &blocked)).unwrap();

        let long = scratch.0.join("x".repeat(240));
        let baked = bake(&app, &long, &flags);
        assert!(baked.status.success(), "valid output name: {baked:?}");
        accepts(&why(&app, &long)).unwrap();
    }
}

#[test]
#[ignore = "runs the optional Rust evaluator and builds the app's Wasm module"]
fn standalone_build_why_names_the_changed_rust_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let evaluator = std::env::var_os("EXACT_WEB_BAKE").map_or_else(
        || {
            let profile = support::exact_binary()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .to_owned();
            let binary = profile.join("exact-web-bake");
            if !binary.is_file() {
                let status = Command::new(env!("CARGO"))
                    .current_dir(root)
                    .args(["build", "-p", "exact-web-bake", "--target-dir"])
                    .arg(profile.parent().unwrap())
                    .env("CARGO_INCREMENTAL", "0")
                    .status()
                    .unwrap();
                assert!(status.success(), "could not build the Rust evaluator");
            }
            binary
        },
        Into::into,
    );
    let scratch = support::Scratch::new("why-rust");
    let app = scratch.0.join("app");
    let fixture = root.join("apps/web-fixture/data");
    let source = app.join("rust/src/lib.rs");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::copy(fixture.join("app.contract"), app.join("app.contract")).unwrap();
    fs::copy(fixture.join("app.rust.json"), app.join("app.json")).unwrap();
    let mut manifest = fs::read_to_string(fixture.join("rust/Cargo.toml")).unwrap();
    for dependency in ["logic/abi", "runner"] {
        let relative = format!("../../../../{dependency}");
        assert_eq!(manifest.matches(&relative).count(), 1);
        manifest = manifest.replacen(&relative, root.join(dependency).to_str().unwrap(), 1);
    }
    fs::write(app.join("rust/Cargo.toml"), manifest).unwrap();
    let original = fs::read_to_string(fixture.join("rust/src/lib.rs")).unwrap();
    let anchor = "count(args, 97)";
    assert_eq!(original.matches(anchor).count(), 1);
    let edited = original.replacen(anchor, "count(args, 98)", 1);

    let publish = |out: &Path, flags: &[&str]| {
        let output = bake_command(&app, out)
            .env("EXACT_WEB_BAKE", &evaluator)
            .arg("--json")
            .args(flags)
            .output()
            .unwrap();
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{result}");
        result
    };
    for (mode, flags) in [("release", &[][..]), ("development", &["--dev"][..])] {
        let first = scratch.0.join(format!("{mode}-first"));
        fs::write(&source, &original).unwrap();
        let before = publish(&first, flags);
        let previous = &before["receipt"]["input"];
        let mut flags = flags.to_vec();
        flags.extend(["--previous", first.to_str().unwrap()]);
        let second = scratch.0.join(format!("{mode}-second"));
        fs::write(&source, &edited).unwrap();
        let after = publish(&second, &flags);
        let current = &after["receipt"]["input"];
        let module = "app_data_wasm_sha256";
        assert_eq!(previous[module].as_str().map(str::len), Some(64));
        assert_eq!(current[module].as_str().map(str::len), Some(64));
        assert_ne!(previous[module], current[module]);
        assert_ne!(previous["inputs_sha256"], current["inputs_sha256"]);
        for (out, answer) in [(&first, 6), (&second, 1)] {
            let html = fs::read_to_string(out.join("answer/index.html")).unwrap();
            assert!(html.contains(&format!("data-testid=\"data-answer\">{answer}</div>")));
        }
        let result = why(&app, &second);
        assert_eq!(result["verdict"], "pass", "{result}");
        let build = &result["result"]["why"]["build"];
        assert_eq!(build["previous_key"], previous["inputs_sha256"]);
        assert_eq!(build["key"], current["inputs_sha256"]);
        let steps = build["steps"].as_array().expect("steps array");
        assert_eq!(steps.len(), 1, "{mode} why: {result}");
        assert_eq!(steps[0]["name"], "publication", "{mode} why: {result}");
        assert_eq!(steps[0]["status"], "rebuilt", "{mode} why: {result}");
        assert_eq!(
            steps[0]["inputs"],
            serde_json::json!([{"file": module, "range": null}]),
            "{mode} why: {result}"
        );
        assert!(
            steps[0]["elapsed_ms"].as_u64().is_some(),
            "{mode} why step must record elapsed_ms: {result}"
        );
        assert!(result["result"]["text"]
            .as_str()
            .unwrap()
            .contains("step publication rebuilt\n    input app_data_wasm_sha256 changed"));
    }
}
