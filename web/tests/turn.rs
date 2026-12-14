const _: &str = include_str!("../ratchets/requests.toml");
const _: &str = include_str!("../ratchets/reach.toml");
const _: &str = include_str!("../ratchets/turn_derives.toml");
const _: &str = include_str!("../ratchets/turn_bindings.toml");
const _: &str = include_str!("../ratchets/turn_scopes.toml");
const _: &str = include_str!("../ratchets/turn_history.toml");
const _: &str = include_str!("../ratchets/turn_members.toml");
const _: &str = include_str!("../ratchets/turn_equality.toml");
const _: &str = include_str!("../ratchets/turn_numbers.toml");
const _: &str = include_str!("../ratchets/turn_leaves.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
use std::path::Path;
#[test]
fn turn_fixture_publications() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let out = std::env::var_os("EXACT_TURN_OUTPUT").map(std::path::PathBuf::from);
    let temp = tempfile::tempdir().unwrap();
    for app in ["turn", "turn-shop"] {
        for development in [false, true] {
            let dest = out.as_deref().unwrap_or(temp.path()).join(if development {
                "dev"
            } else {
                "release"
            });
            let dest = if app == "turn" { dest } else { dest.join(app) };
            let result = exact_static_web::build(&exact_static_web::Build {
                app: root.join("apps/web-fixture").join(app),
                out: dest.clone(),
                development,
                fragment: None,
            });
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let html = std::fs::read_to_string(dest.join("index.html")).unwrap();
            assert_eq!(html.contains("r.turnWork=$work;"), development);
        }
    }
}
fn compressed(bytes: &[u8]) -> usize {
    use std::io::Write;
    let mut out = vec![];
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
        writer.write_all(bytes).unwrap();
    }
    out.len()
}
#[test]
fn turn_mechanisms_are_priced() {
    let temp = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: root.join("apps/web-fixture/turn"),
        out: temp.path().join("site"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let script = recorded::inline_scripts(&html);
    println!(
        "TURN_BYTES=document {}/{}; script {}/{}",
        html.len(),
        compressed(html.as_bytes()),
        script.len(),
        compressed(script.as_bytes())
    );
    let mut unguarded = script.to_owned();
    for (from, to) in [
        (",publishing=0", ""),
        ("publishing++;try{if(publishing>1)return;", ""),
        ("published=nav;}finally{publishing--;}", "published=nav;"),
        ("if(publishing||!r.isConnected", "if(!r.isConnected"),
    ] {
        assert_eq!(unguarded.matches(from).count(), 1);
        unguarded = unguarded.replace(from, to);
    }
    let history_raw = script.len() - unguarded.len();
    let history_brotli =
        compressed(script.as_bytes()) as isize - compressed(unguarded.as_bytes()) as isize;
    println!("TURN_HISTORY_DELTA={history_raw}/{history_brotli}");
    let limits: toml::Value = recorded::ratchets();
    assert!(history_raw <= limits["turn_history"]["raw"].as_integer().unwrap() as usize);
    assert!(history_brotli <= limits["turn_history"]["brotli"].as_integer().unwrap() as isize);
    let numbers = [
        include_str!("../src/number-rows.js"),
        include_str!("../src/number-retain.js"),
    ]
    .concat();
    let scopes = concat!(
        include_str!("../src/binding-scopes.js"),
        include_str!("../src/scope-retire.js")
    )
    .replace("/*scope.entry.retired*/", "");
    for (name, helper) in [
        ("turn_derives", include_str!("../src/derive.js")),
        ("turn_bindings", include_str!("../src/bindings.js")),
        ("turn_scopes", scopes.as_str()),
        ("turn_members", include_str!("../src/binding-members.js")),
        ("turn_equality", include_str!("../src/cache-equal.js")),
        ("turn_numbers", numbers.as_str()),
        ("turn_leaves", include_str!("../src/leaf-updates.js")),
    ] {
        let raw = helper.len();
        let brotli = compressed(helper.as_bytes());
        println!("TURN_HELPER={name}: {raw}/{brotli}");
        let accepts = |raw, brotli| {
            raw <= limits[name]["raw"].as_integer().unwrap() as usize
                && brotli <= limits[name]["brotli"].as_integer().unwrap() as usize
        };
        assert!(accepts(raw, brotli));
        assert!(!accepts(
            limits[name]["raw"].as_integer().unwrap() as usize + 1,
            0
        ));
        assert!(accepts(0, 0));
    }
}

#[test]
#[ignore = "Explicit final publication byte capture"]
fn turn_capture_publication_costs() {
    use std::{collections::BTreeSet, io::Write};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let development = std::env::var_os("EXACT_TURN_DEV_COSTS").is_some();
    let fixture = |name: &str| format!("apps/web-fixture/{name}");
    let mut apps =
        BTreeSet::from(["turn", "turn-shop", "turn-startup/8", "turn-startup/64"].map(fixture));
    if !development {
        let baseline = recorded::json("events-baseline");
        apps.extend(baseline.as_object().unwrap().keys().cloned());
        apps.extend(
            [
                "reach",
                "requests",
                "state-inputs",
                "routes/links",
                "routes/navigate",
                "dynamic-controls",
            ]
            .map(fixture),
        );
    }
    let temp = tempfile::tempdir().unwrap();
    let mut rows = vec![];
    let mut scripts = vec![];
    let mut failures = vec![];
    let mut accepted = 0;
    let mut captured = BTreeSet::new();
    for app in &apps {
        let site = temp.path().join(app.replace('/', "-"));
        let result = exact_static_web::build(&exact_static_web::Build {
            app: root.join(app),
            out: site.clone(),
            development,
            fragment: None,
        });
        if result.exit_code != 0 {
            failures.push(format!("{app}: {:?}", result.findings));
            continue;
        }
        accepted += 1;
        for file in result.result["files"].as_array().unwrap() {
            let name = file["file"].as_str().unwrap();
            let bytes = std::fs::read(site.join(name)).unwrap();
            if let Some(root) = std::env::var_os("EXACT_TURN_ARTIFACTS") {
                let dest = artifact_path(std::path::Path::new(&root), app, name);
                assert!(
                    captured.insert(dest.clone()),
                    "artifact capture must not overwrite {dest:?}"
                );
                std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                std::fs::write(dest, &bytes).unwrap();
            }
            let text = String::from_utf8_lossy(&bytes);
            let script = if name.ends_with(".js") {
                text.into_owned()
            } else {
                recorded::inline_scripts(&text)
            };
            rows.push(serde_json::json!({"app":app,"file":name,"raw":file["raw"],"brotli":file["brotli"],"script":script.len()}));
            scripts.push(script);
        }
    }
    assert_eq!(
        accepted,
        apps.len(),
        "every declared publication must be accepted: {failures:?}"
    );
    let mut child=std::process::Command::new("bun").args(["-e","import{brotliCompressSync,constants as c}from'node:zlib';console.log(JSON.stringify((await Bun.stdin.json()).map(s=>s?brotliCompressSync(Buffer.from(s),{params:{[c.BROTLI_PARAM_QUALITY]:11,[c.BROTLI_PARAM_LGWIN]:22}}).length:0)))"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(&scripts).unwrap().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let compressed: Vec<usize> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(compressed.len(), rows.len());
    for (row, n) in rows.iter_mut().zip(compressed) {
        row["script_brotli"] = serde_json::json!(n);
    }
    let path =
        std::env::var_os("EXACT_TURN_COSTS").expect("set EXACT_TURN_COSTS to the output receipt");
    std::fs::write(path, serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
    println!(
        "TURN_PUBLICATION_COSTS={accepted} accepted apps, {} artifacts",
        rows.len()
    );
}

fn artifact_path(root: &Path, app: &str, file: &str) -> std::path::PathBuf {
    root.join(app.replace('/', "--")).join(file)
}
#[test]
fn seeded_artifact_capture_refuses_overlapping_app_and_document_names() {
    let check = |path: fn(&Path, &str, &str) -> std::path::PathBuf| {
        path(Path::new("capture"), "apps/page", "counter/index.html")
            != path(Path::new("capture"), "apps/page/counter", "index.html")
    };
    assert!(check(artifact_path));
    assert!(!check(|root, app, file| root.join(app).join(file)));
}
