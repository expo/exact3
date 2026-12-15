use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct App(PathBuf);

impl App {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "exact-preflight-{}-{nonce}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        let path = path.canonicalize().unwrap_or(path);
        let app = Self(path);
        app.write(
            "app.contract",
            include_str!("fixtures/preflight/app.contract"),
        );
        app.write(
            "recorder.contract",
            include_str!("fixtures/preflight/recorder.contract"),
        );
        app.manifest(&complete());
        app
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn manifest(&self, value: &Value) {
        self.write("app.json", &value.to_string());
    }

    fn run(&self, args: &[&str], status: i32) -> Vec<Value> {
        let output = Command::new(env!("CARGO_BIN_EXE_contract"))
            .current_dir(&self.0)
            .env("PATH", "")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(status),
            "{args:?}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn complete() -> Value {
    serde_json::from_str(include_str!("fixtures/preflight/app.json")).unwrap()
}

const PREFLIGHT: &[&str] = &["preflight", ".", "--json"];
const BUILD: &[&str] = &["build", "app.contract", "--json", "-o", "app.plan"];

#[test]
fn root_lexer_refusal_precedes_typescript_imports() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"unclosed\n",
    );
    app.write("app.ts", "import { readText } from '@exact/clipboard';\n");
    app.manifest(&json!({"app": {"id": "example.lexer", "name": "Lexer"}}));
    for args in [PREFLIGHT, BUILD] {
        let errors = app.run(args, 1);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0]["id"], "syntax-unterminated-string");
    }
}

#[test]
fn three_packages_pass_offline_before_build_and_keep_unused_slices_out() {
    let app = App::new();
    app.write("app.ts", "not valid TypeScript !");
    let start = Instant::now();
    assert!(app.run(PREFLIGHT, 0).is_empty());
    let elapsed = start.elapsed();
    println!("three-package offline preflight: {elapsed:?}");
    assert!(elapsed.as_secs_f64() < 1.0, "{elapsed:?}");
    assert!(!app.0.join("app.plan").exists());
    std::fs::remove_file(app.0.join("app.ts")).unwrap();

    assert!(app.run(BUILD, 0).is_empty());
    let path = app.0.join("app.plan");
    let bytes = std::fs::read(&path).unwrap();
    let plan = exact_plan::Plan::decode(&bytes).unwrap();
    let record: Value =
        serde_json::from_slice(&std::fs::read(contract::package_admission_path(&path)).unwrap())
            .unwrap();
    assert_eq!(record["digest"], contract::plan_digest(&bytes));
    assert_eq!(record["packages"].as_array().unwrap().len(), 3);
    assert!(plan
        .strings
        .iter()
        .all(|text| text != "exact.package-admission.v1"));
    assert_eq!(
        contract::reached_module_slices(&plan),
        [
            ("@exact/keyboard".into(), "core".into()),
            ("@exact/media".into(), "audio".into()),
            ("@exact/sign-in".into(), "apple".into()),
        ]
    );
}

#[test]
fn seeded_manifest_refusals_are_aggregated_and_build_preserves_output() {
    let app = App::new();
    let mut manifest = complete();
    manifest["packages"][0] = json!("@exact/clipboard");
    manifest["grants"] = json!(["signin.apple"]);
    manifest["config"]["@exact/sign-in"]
        .as_object_mut()
        .unwrap()
        .remove("apple.clientId");
    manifest["apple"]["permissions"]
        .as_object_mut()
        .unwrap()
        .remove("NSMicrophoneUsageDescription");
    manifest["pakcages"] = json!([]);
    app.manifest(&manifest);
    app.write("app.plan", "previous output");
    let expected = [
        ("manifest-unknown-key", "/pakcages"),
        ("manifest-package-unlisted", "/packages/-"),
        ("manifest-package-unused", "/packages/0"),
        ("manifest-grant-missing", "/grants/-"),
        (
            "manifest-config-missing",
            "/config/@exact~1sign-in/apple.clientId",
        ),
        (
            "manifest-usage-description-missing",
            "/apple/permissions/NSMicrophoneUsageDescription",
        ),
    ];
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (code, pointer) in expected {
        let error = actual
            .iter()
            .find(|row| row["code"] == code && row["pointer"] == pointer)
            .unwrap_or_else(|| panic!("missing {code} at {pointer}: {actual:?}"));
        assert!(error["file"].as_str().unwrap().ends_with("app.json"));
        assert!(!error["remedy"].as_str().unwrap().is_empty());
    }
    let unknown = actual
        .iter()
        .find(|row| row["code"] == "manifest-unknown-key")
        .unwrap();
    assert!(unknown["remedy"].as_str().unwrap().contains("`packages`"));
    for development in [false, true] {
        let mut args = BUILD.to_vec();
        if development {
            args.push("--dev");
        }
        assert_eq!(app.run(&args, 1), actual);
        assert_eq!(
            std::fs::read(app.0.join("app.plan")).unwrap(),
            b"previous output"
        );
    }
}

#[test]
fn seeded_target_refusal_reports_each_unsupported_package() {
    let app = App::new();
    let actual = app.run(&["preflight", ".", "--json", "--target", "linux"], 1);
    assert_eq!(actual.len(), 3, "{actual:?}");
    for (index, error) in actual.iter().enumerate() {
        assert_eq!(error["code"], "contract-module-target-unsupported");
        assert_eq!(error["pointer"], format!("/packages/{index}"));
        assert!(error["remedy"].as_str().unwrap().contains("linux"));
    }
    let mut args = BUILD.to_vec();
    args.extend(["--target", "linux"]);
    assert_eq!(app.run(&args, 1), actual);
}

#[test]
fn seeded_slice_target_refusal_reports_unsupported_android_slice_before_permissions() {
    let app = App::new();
    app.write(
        "app.contract",
        r#"use queryLibrary from "@exact/photos"

component App
  action load
    queryLibrary()
  view
    button "Load" press=load
"#,
    );
    app.manifest(&json!({
        "name": "PhotosLibraryApp",
        "app": {"id": "example.photos.library", "name": "PhotosLibraryApp"},
        "packages": ["@exact/photos"]
    }));
    let actual = app.run(&["preflight", ".", "--json", "--target", "android"], 1);
    assert_eq!(actual.len(), 1, "{actual:?}");
    assert_eq!(actual[0]["code"], "contract-module-target-unsupported");
    let remedy = actual[0]["remedy"].as_str().unwrap_or("");
    assert!(
        remedy.contains("library") && remedy.contains("android") && remedy.contains("photo picker"),
        "{remedy}"
    );
}

#[test]
fn seeded_keys_name_the_nearest_key_in_their_object() {
    let app = App::new();
    let mut manifest = complete();
    manifest["config"]["@exact/sign-in"] = json!({"apple.clientID": "example.com"});
    manifest["apple"]["permisions"] = manifest["apple"]["permissions"].take();
    manifest["apple"]
        .as_object_mut()
        .unwrap()
        .remove("permissions");
    app.manifest(&manifest);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(actual.len(), 4, "{actual:?}");
    for (pointer, key) in [
        ("/apple/permisions", "permissions"),
        ("/config/@exact~1sign-in/apple.clientID", "apple.clientId"),
    ] {
        let error = actual
            .iter()
            .find(|row| row["code"] == "manifest-unknown-key" && row["pointer"] == pointer)
            .unwrap();
        assert!(error["remedy"]
            .as_str()
            .unwrap()
            .contains(&format!("`{key}`")));
    }
}

#[test]
fn no_imports_still_refuse_an_unused_package_roster() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"Hello\"\n",
    );
    let mut manifest = json!({"app": {"id": "example.hello", "name": "Hello"}});
    manifest["packages"] = json!(["@exact/clipboard"]);
    app.manifest(&manifest);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(actual.len(), 1, "{actual:?}");
    assert_eq!(actual[0]["code"], "manifest-package-unused");
    assert_eq!(actual[0]["pointer"], "/packages/0");
    assert_eq!(app.run(BUILD, 1), actual);
    manifest["packages"] = json!({"@exact/clipboard": {}});
    app.manifest(&manifest);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(actual[0]["pointer"], "/packages/@exact~1clipboard");
    assert_eq!(app.run(BUILD, 1), actual);
}

#[test]
fn broken_edges_preserve_independent_reexported_requirements() {
    let app = App::new();
    app.write(
        "audio.contract",
        "use startAudioRecording as record from \"@exact/media\"\n",
    );
    app.write(
        "app.contract",
        r#"use Missing from "./missing.contract"
use record as start from "./audio.contract"
component App
  action run
    start()
  view
    button "Record" press=run
"#,
    );
    app.manifest(
        &json!({"app": {"id": "example.preflight", "name": "Preflight"},
        "packages": ["@exact/media"]}),
    );
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), actual);
    assert!(actual
        .iter()
        .any(|r| r["code"] == "contract-use-unreadable"));
    assert!(actual
        .iter()
        .any(|r| r["pointer"] == "/grants/-" && r["name"] == "media.microphone"));
    assert!(actual
        .iter()
        .any(|r| r["pointer"] == "/apple/permissions/NSMicrophoneUsageDescription"));
    assert!(actual
        .iter()
        .any(|r| r["pointer"] == "/permissions/android.permission.RECORD_AUDIO"));
    assert!(!actual
        .iter()
        .any(|r| r["code"] == "manifest-package-unused"));
}

#[test]
fn platform_compilers_refuse_the_same_unused_package() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"Hello\"\n",
    );
    app.manifest(
        &json!({"name": "Hello", "app": {"id": "example.hello", "name": "Hello"},
        "packages": ["@exact/clipboard"]}),
    );
    let expected = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), expected);
    let path = app.0.join("app.contract");
    for errors in [
        contract::compile_path_all_with_warnings_inline(&path, true)
            .0
            .err()
            .unwrap(),
        contract::compile_path_mapped_with_omissions(&path, false)
            .err()
            .unwrap(),
        contract::compile_path_mapped_with_omissions(&path, true)
            .err()
            .unwrap(),
        contract::compile_path_ported(&path).err().unwrap(),
    ] {
        assert_eq!(errors.len(), 1);
        let error = &errors[0];
        assert_eq!(error.id, expected[0]["code"]);
        assert_eq!(
            error.file.as_deref(),
            Some(app.0.join("app.json").as_path())
        );
        assert!(error
            .message
            .contains(expected[0]["remedy"].as_str().unwrap()));
        assert!(error
            .message
            .contains(expected[0]["pointer"].as_str().unwrap()));
    }
}

#[test]
fn a_stale_generated_manifest_cannot_restore_revoked_grants() {
    use sha2::{Digest, Sha256};
    let app = App::new();
    let authored = std::fs::read(app.0.join("app.json")).unwrap();
    std::fs::create_dir(app.0.join(".shells")).unwrap();
    app.write(
        ".shells/app.json",
        &String::from_utf8(authored.clone()).unwrap(),
    );
    app.write(
        ".shells/app-source.sha256",
        &format!("{:x}\n", Sha256::digest(authored)),
    );
    assert!(app.run(PREFLIGHT, 0).is_empty());
    let mut manifest = complete();
    manifest["grants"] = json!([]);
    app.manifest(&manifest);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), actual);
    assert!(actual.iter().any(|r| r["pointer"] == "/grants/-"
        && r["name"] == "media.microphone"
        && !r["file"].as_str().unwrap().ends_with(".shells/app.json")));
}

#[test]
fn schema_reports_nested_typos_and_platform_shapes() {
    let app = App::new();
    assert!(web_manifest(&app, None).success());
    for (key, wrong) in [
        ("web", json!([])),
        ("web_drawers", json!([])),
        ("web_entries", json!({})),
        ("worlds", json!([])),
    ] {
        let mut malformed = complete();
        malformed[key] = wrong;
        app.manifest(&malformed);
        assert_eq!(web_manifest(&app, None).code(), Some(4), "{key}");
        assert!(app
            .run(PREFLIGHT, 1)
            .iter()
            .any(|row| row["pointer"] == format!("/{key}")));
    }
    let mut manifest = complete();
    manifest["app"]["nmae"] = manifest["app"]
        .as_object_mut()
        .unwrap()
        .remove("name")
        .unwrap();
    for key in ["web", "web_drawers", "worlds"] {
        manifest[key] = json!([]);
    }
    manifest["web_entries"] = json!({});
    manifest["packages"] = json!({"@exact/media": {"not-a-target": {}}});
    app.manifest(&manifest);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), actual);
    for pointer in [
        "/app/nmae",
        "/app/name",
        "/web",
        "/web_drawers",
        "/worlds",
        "/web_entries",
        "/packages/@exact~1media/not-a-target",
    ] {
        assert!(
            actual.iter().any(|r| r["pointer"] == pointer),
            "{pointer}: {actual:?}"
        );
    }
    assert!(actual
        .iter()
        .any(|r| r["pointer"] == "/app/nmae" && r["remedy"].as_str().unwrap().contains("`name`")));
}

#[test]
fn capability_names_do_not_supply_origin_scopes() {
    let app = App::new();
    app.write(
        "app.contract",
        r#"use enqueueTransfer, TransferReceipt from "@exact/background"
component App
  mutation transfer as shape TransferReceipt
  action enqueue
    send transfer = enqueueTransfer(transferId="job", url="https://example.com/data")
  view
    button "Transfer" press=enqueue
"#,
    );
    app.manifest(
        &json!({"app": {"id": "example.preflight", "name": "Preflight"},
        "packages": ["@exact/background"], "grants": ["background.transfer", "net.fetch"]}),
    );
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), errors);
    assert!(errors
        .iter()
        .any(|row| row["code"] == "manifest-grant-scope-owed"
            && row["name"] == "net.fetch"
            && row["pointer"] == "/grants/-"
            && row["remedy"].as_str().unwrap().contains("enqueueTransfer")
            && row["remedy"].as_str().unwrap().contains("owed")));
}

fn local_maps(app: &App, declaration: &Value) {
    std::fs::create_dir_all(app.0.join("node_modules/@exact")).unwrap();
    std::fs::create_dir_all(app.0.join("packages/maps")).unwrap();
    app.write(
        "package.json",
        r#"{"dependencies":{"@exact/maps":"workspace:*"}}"#,
    );
    app.write(
        "packages/maps/package.json",
        r#"{"name":"@exact/maps","version":"1.0.0","exports":"./exact.json"}"#,
    );
    app.write("packages/maps/exact.json", &declaration.to_string());
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        app.0.join("packages/maps"),
        app.0.join("node_modules/@exact/maps"),
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn legacy_config_and_pinned_roster_build_and_match_the_web_packagers_schema() {
    let app = App::new();
    let mut maps: Value = serde_json::from_str(include_str!(
        "../../tests/reference/packages/maps/exact.json"
    ))
    .unwrap();
    maps["names"] = json!([{"send": "ping", "answers": null}]);
    maps["operations"] = json!([{"name": "ping"}]);
    local_maps(&app, &maps);
    app.write(
        "app.contract",
        r#"use ping from "@exact/maps"
use dismiss from "@exact/keyboard"
component App
  action go
    ping()
    dismiss()
  view
    button "Go" press=go
"#,
    );
    let mut manifest = json!({"app": {"id": "example.compat", "name": "Compat"},
        "host": {"web": {}},
        "packages": {"@exact/maps": {"web": {"tiles": "https://example.com/{z}/{x}/{y}"}},
            "@exact/keyboard": {}}});
    app.manifest(&manifest);
    assert!(app.run(PREFLIGHT, 0).is_empty());
    assert!(app.run(BUILD, 0).is_empty());
    let (plan, map) =
        contract::compile_path_mapped_with_omissions(&app.0.join("app.contract"), false).unwrap();
    let mut bindings =
        contract::web_package_bindings(&plan, &map, map.admitted_manifest().unwrap().0);
    assert!(web_manifest(&app, Some(&bindings)).success());

    let mut shorthand = manifest.clone();
    shorthand["packages"] = json!(["@exact/maps", "@exact/keyboard"]);
    app.manifest(&shorthand);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), actual);
    assert!(actual
        .iter()
        .any(|row| row["code"] == "maps-tiles-missing" && row["name"] == "tiles"));
    bindings["maps"]["settings"] = json!(null);
    assert_eq!(web_manifest(&app, Some(&bindings)).code(), Some(5));

    manifest["packages"]["@exact/maps"]["not-a-target"] = json!({});
    app.manifest(&manifest);
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), actual);
    assert!(actual
        .iter()
        .any(|row| row["pointer"] == "/packages/@exact~1maps/not-a-target"));
    assert_eq!(web_manifest(&app, None).code(), Some(4));

    let mut malformed: Value = serde_json::from_str(include_str!(
        "../../../modules/registry/declarations/device.json"
    ))
    .unwrap();
    malformed["name"] = json!("@exact/maps");
    malformed["operations"][0]["slice"] = json!("missing-slice");
    app.write("packages/maps/exact.json", &malformed.to_string());
    let actual = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), actual);
    assert!(actual
        .iter()
        .any(|row| row["code"] == "contract-use-declaration"
            && row["remedy"].as_str().unwrap().contains("missing-slice")));
}

fn web_manifest(app: &App, bindings: Option<&Value>) -> std::process::ExitStatus {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("bun")
        .current_dir(root)
        .args([
            "-e",
            r#"
          import { readManifest } from "./tools/browser/app.mjs";
          import { packageConfig } from "./modules/web/package-config.mjs";
          const [app, bindings] = process.argv.slice(1);
          let manifest;
          try { manifest = readManifest(app, "Compat"); }
          catch (error) {
            if (!error.message.includes("does not conform")) throw error;
            process.exit(4);
          }
          if (bindings !== "null") {
            let config;
            try { config = packageConfig(JSON.parse(bindings)); }
            catch (error) {
              if (error.message.startsWith("maps-tiles-missing:")) process.exit(5);
              throw error;
            }
            if (config.get("maps")?.tiles !== "https://example.com/{z}/{x}/{y}") process.exit(6);
            if (Object.keys(manifest.packages["@exact/keyboard"]).length) process.exit(6);
          }
        "#,
            app.0.to_str().unwrap(),
            &bindings.map_or_else(|| "null".into(), Value::to_string),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success() || matches!(output.status.code(), Some(4 | 5)),
        "{output:?}"
    );
    output.status
}

#[cfg(unix)]
#[test]
fn package_resolution_cannot_follow_a_link_outside_the_app() {
    let outer = App::new();
    std::fs::create_dir(outer.0.join("nested")).unwrap();
    let app = App(outer.0.join("nested"));
    let maps = json!({"kind": "interface", "name":"@exact/maps", "names":[{"send":"ping","answers":null}]});
    local_maps(&app, &maps);
    std::fs::rename(app.0.join("packages/maps"), outer.0.join("maps")).unwrap();
    std::fs::remove_file(app.0.join("node_modules/@exact/maps")).unwrap();
    std::os::unix::fs::symlink(outer.0.join("maps"), app.0.join("node_modules/@exact/maps"))
        .unwrap();
    app.write("app.contract", "use ping from \"@exact/maps\"\ncomponent App\n  action go\n    ping()\n  view\n    button \"Go\" press=go\n");
    app.manifest(
        &json!({"app":{"id":"example.compat","name":"Compat"}, "packages":["@exact/maps"]}),
    );
    let errors = app.run(PREFLIGHT, 1);
    assert!(errors
        .iter()
        .any(|row| row["code"] == "contract-use-package-outside"
            && row["remedy"].as_str().unwrap().contains("@exact/maps")));
    assert!(!errors
        .iter()
        .any(|row| row["code"] == "manifest-package-unused"));

    std::fs::create_dir_all(outer.0.join("node_modules/@exact")).unwrap();
    std::os::unix::fs::symlink(
        outer.0.join("maps"),
        outer.0.join("node_modules/@exact/keyboard"),
    )
    .unwrap();
    outer.write(
        "package.json",
        r#"{"dependencies":{"@exact/keyboard":"workspace:*"}}"#,
    );
    app.write("app.contract", "use dismiss from \"@exact/keyboard\"\ncomponent App\n  action go\n    dismiss()\n  view\n    button \"Go\" press=go\n");
    app.manifest(&json!({"app":{"id":"example.compat","name":"Compat"},
        "host":{"ios":{}}, "packages":["@exact/keyboard"]}));
    assert!(app.run(PREFLIGHT, 0).is_empty());
    assert!(app.run(BUILD, 0).is_empty());
}

#[test]
fn an_android_entry_requires_its_reached_android_permission() {
    let app = App::new();
    app.write(
        "app.contract",
        include_str!("fixtures/preflight/recorder.contract"),
    );
    let mut manifest = json!({"app": {"id": "example.android", "name": "Recorder"},
        "packages": ["@exact/media"], "grants": ["media.microphone"]});
    app.manifest(&manifest);
    let preflight = ["preflight", ".", "--json", "--target", "android"];
    let mut build = BUILD.to_vec();
    build.extend(["--target", "android"]);
    let denied = app.run(&preflight, 1);
    assert_eq!(denied.len(), 1, "{denied:?}");
    assert_eq!(denied[0]["code"], "manifest-android-permission-missing");
    assert_eq!(
        denied[0]["pointer"],
        "/permissions/android.permission.RECORD_AUDIO"
    );
    assert_eq!(app.run(&build, 1), denied);
    manifest["permissions"] = json!({"android.permission.RECORD_AUDIO": "Record an audio note."});
    app.manifest(&manifest);
    assert!(app.run(&preflight, 0).is_empty());
    assert!(app.run(&build, 0).is_empty());
    let full = app.run(PREFLIGHT, 1);
    assert_eq!(full.len(), 1, "{full:?}");
    assert_eq!(
        full[0]["pointer"],
        "/apple/permissions/NSMicrophoneUsageDescription"
    );
    assert_eq!(app.run(BUILD, 1), full);
}

#[cfg(unix)]
#[test]
fn the_passkey_relying_party_is_reported_beside_a_data_only_import() {
    let app = App::new();
    workspace_package(
        &app,
        "@exact/passkeys",
        &json!({
            "kind": "module-schema",
            "schemaVersion": 1,
            "name": "@exact/passkeys",
            "operations": [{
                "name": "get",
                "slice": "core",
                "answers": "PasskeyAssertion",
                "grants": [{"kind": "capability", "name": "passkeys"}],
                "options": {
                    "challenge": {"optional": false, "type": "string", "wire": {"kind": "string", "max_bytes": 256}}
                }
            }],
            "shapes": {
                "PasskeyAssertion": {
                    "signature": {"optional": false, "type": "bytes", "wire": {"kind": "bytes", "max_bytes": 4096}}
                }
            },
            "slices": {
                "core": {
                    "linkUnit": "fixture_passkeys",
                    "grants": [{"kind": "capability", "name": "passkeys"}],
                    "requiredConfigKeys": ["passkeys.rpId"]
                }
            },
            "targetRefusals": {}
        }),
    );
    app.write(
        "app.contract",
        r#"use get, PasskeyAssertion from "@exact/passkeys"
component App
  mutation assertion as shape PasskeyAssertion
  action authenticate
    send assertion = get(challenge="challenge")
  view
    button "Authenticate" press=authenticate
"#,
    );
    let mut manifest = json!({"app":{"id":"example.passkeys","name":"Passkeys"},
        "host":{"ios":{}}, "packages":["@exact/passkeys"], "grants":["passkeys"]});
    app.manifest(&manifest);
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), errors);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors
        .iter()
        .any(|row| row["pointer"] == "/config/@exact~1passkeys/passkeys.rpId"));
    assert!(errors
        .iter()
        .any(|row| row["code"] == "contract-module-bytes"));

    manifest["config"] = json!({"@exact/passkeys":{"passkeys.rpId":"example.com"}});
    app.manifest(&manifest);
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["code"], "contract-module-bytes");
}

const RECORD: &str = r#"use startAudioRecording from "@exact/media"
component App
  action record
    startAudioRecording()
  view
    button "Record" press=record
"#;

#[test]
fn an_unplaced_recorder_does_not_require_its_grant() {
    let app = App::new();
    let source = RECORD.replace("component App", "component Recorder");
    let source = source.replace(
        "component Recorder",
        "component App\n  view\n    text \"Hello\"\ncomponent Recorder",
    );
    app.write("app.contract", &source);
    app.manifest(&json!({"app": {"id": "example.hello", "name": "Hello"},
                          "host": {"ios": {}}, "packages": ["@exact/media"]}));
    assert!(app.run(PREFLIGHT, 0).is_empty());
    assert!(app.run(BUILD, 0).is_empty());
    app.write(
        "app.contract",
        &source.replace("text \"Hello\"", "Recorder()"),
    );
    assert!(app
        .run(PREFLIGHT, 1)
        .iter()
        .any(|r| r["name"] == "media.microphone"));
}

#[test]
fn watch_requirements_are_shared_across_build_entries() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"Hello\"\n",
    );
    app.write("watch.contract", RECORD);
    let mut manifest = json!({"app": {"id": "example.hello", "name": "Hello"},
        "host": {"ios": {}, "android": {}}, "watch": {"source": "watch.contract", "component": "App"},
        "packages": ["@exact/media"]});
    app.manifest(&manifest);
    let grants = "/grants/-";
    let ios = "/apple/permissions/NSMicrophoneUsageDescription";
    let android = "/permissions/android.permission.RECORD_AUDIO";
    let pointers = |args: &[&str]| {
        app.run(args, 1)
            .into_iter()
            .map(|r| r["pointer"].as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    for args in [PREFLIGHT, BUILD] {
        assert_eq!(
            pointers(args),
            [grants, ios, android].map(str::to_owned).into()
        );
        let mut args = args.to_vec();
        args.extend(["--target", "ios"]);
        assert_eq!(pointers(&args), [grants, ios].map(str::to_owned).into());
    }
    let path = app.0.join("app.contract");
    for development in [false, true] {
        let errors = contract::compile_path_mapped_with_omissions(&path, development)
            .err()
            .unwrap();
        assert!(format!("{errors:?}").contains("media.microphone"));
    }
    assert!(format!(
        "{:?}",
        contract::compile_path_ported_for_target(&path, "ios")
            .err()
            .unwrap()
    )
    .contains("NSMicrophoneUsageDescription"));
    manifest["grants"] = json!(["media.microphone"]);
    manifest["apple"]["permissions"]["NSMicrophoneUsageDescription"] = json!("Record a note.");
    manifest["permissions"]["android.permission.RECORD_AUDIO"] = json!("Record a note.");
    app.manifest(&manifest);
    assert!(app.run(PREFLIGHT, 0).is_empty());
    assert!(app.run(BUILD, 0).is_empty());
}

#[test]
fn apple_admits_ios_even_when_the_manifest_declares_only_web() {
    let app = App::new();
    app.write("app.contract", RECORD);
    app.manifest(
        &json!({"app": {"id": "example.preflight", "name": "Preflight"},
        "host": {"web": {}}, "packages": ["@exact/media"], "grants": ["media.microphone"]}),
    );
    assert!(app.run(PREFLIGHT, 0).is_empty());
    let expected = app.run(&["preflight", ".", "--target", "ios", "--json"], 1);
    assert_eq!(
        expected[0]["pointer"],
        "/apple/permissions/NSMicrophoneUsageDescription"
    );
    let path = app.0.join("app.contract");
    assert!(format!(
        "{:?}",
        contract::compile_path_ported_for_target(&path, "ios")
            .err()
            .unwrap()
    )
    .contains("NSMicrophoneUsageDescription"));
}

#[cfg(unix)]
fn workspace_package(app: &App, name: &str, declaration: &Value) -> PathBuf {
    let package = app.0.join("library");
    std::fs::create_dir(&package).unwrap();
    app.write(
        "library/package.json",
        &json!({"name": name, "exports": "./exact.json"}).to_string(),
    );
    app.write("library/exact.json", &declaration.to_string());
    app.write(
        "package.json",
        &json!({"workspaces": ["library"], "dependencies": {(name): "workspace:*"}}).to_string(),
    );
    let link = app.0.join("node_modules").join(name);
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&package, link).unwrap();
    package.join("exact.json")
}

#[cfg(unix)]
#[test]
fn workspace_interface_operations_and_each_supplied_setting_are_checked() {
    let app = App::new();
    workspace_package(
        &app,
        "@exact/camera",
        &json!({
            "kind": "interface", "name": "@exact/camera", "names": [{"send": "takePhoto", "answers": null}],
            "operations": [{"name": "takePhoto", "grants": [{"kind": "capability", "name": "device.camera"}]}],
            "config": {"web": {"maxZoom": {"type": "number"}, "tiles": {"type": "string"}}}
        }),
    );
    app.write(
        "app.contract",
        &RECORD
            .replace("startAudioRecording", "takePhoto")
            .replace("@exact/media", "@exact/camera"),
    );
    let mut manifest = json!({"app": {"id": "example.preflight", "name": "Preflight"},
        "packages": {"@exact/camera": {"web": {"maxZom": 2, "tiles": false}}}});
    app.manifest(&manifest);
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), errors);
    assert_eq!(errors.len(), 3, "{errors:?}");
    for (code, pointer, name) in [
        ("manifest-grant-missing", "/grants/-", "device.camera"),
        (
            "manifest-unknown-key",
            "/packages/@exact~1camera/web/maxZom",
            "maxZom",
        ),
        (
            "manifest-value",
            "/packages/@exact~1camera/web/tiles",
            "tiles",
        ),
    ] {
        assert!(
            errors
                .iter()
                .any(|r| r["code"] == code && r["pointer"] == pointer && r["name"] == name),
            "{errors:?}"
        );
    }
    let declaration = app.0.join("library/exact.json");
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&declaration).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("operations");
    legacy["names"][0]["grants"] = json!(["device.camera"]);
    std::fs::write(&declaration, legacy.to_string()).unwrap();
    assert!(app
        .run(PREFLIGHT, 1)
        .iter()
        .any(|row| row["name"] == "device.camera"));
    legacy["names"][0]["grants"] = json!({"*": "device.camera"});
    std::fs::write(&declaration, legacy.to_string()).unwrap();
    manifest["packages"]["@exact/camera"]["web"] = json!(false);
    app.manifest(&manifest);
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), errors);
    assert!(
        errors.iter().any(|r| r["name"] == "device.camera"),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(
            |r| r["code"] == "manifest-value" && r["pointer"] == "/packages/@exact~1camera/web"
        ),
        "{errors:?}"
    );
    manifest["packages"]["@exact/camera"]["web"] = json!({"maxZoom": 2, "tiles": "local"});
    app.manifest(&manifest);
    for (condition, value) in [
        ("matches", json!("target")),
        ("when", json!({"mode": "target"})),
        ("omitted", json!("page")),
        ("refuse", json!("passkey-target")),
    ] {
        legacy["names"][0]["grants"] = json!({"*": {"line": "auth.passkey", (condition): value}});
        std::fs::write(&declaration, legacy.to_string()).unwrap();
        app.run(PREFLIGHT, 0);
    }
    legacy["names"][0]["grants"] = json!({"*": {"line": "device.camera"}});
    std::fs::write(&declaration, legacy.to_string()).unwrap();
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["name"], "device.camera");
    manifest["grants"] = json!(["device.camera"]);
    app.manifest(&manifest);
    assert!(app.run(PREFLIGHT, 0).is_empty());
    app.run(BUILD, 0);
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("app.plan")).unwrap()).unwrap();
    assert!(plan
        .modules
        .iter()
        .any(|row| plan.str(row.declared) == "takePhoto"));
}

#[cfg(unix)]
#[test]
fn all_invalid_operation_slices_name_the_declaration_on_every_entry() {
    let app = App::new();
    let mut declaration: Value = serde_json::from_str(include_str!(
        "../../../modules/registry/declarations/media.json"
    ))
    .unwrap();
    declaration["operations"][0]["slice"] = json!("missing-first");
    declaration["operations"][1]["slice"] = json!("missing-second");
    declaration["shapes"]["Broken"] = json!({"value": false});
    let file = workspace_package(&app, "@exact/media", &declaration);
    app.write("app.contract", RECORD);
    app.manifest(&json!({"app": {"id": "example.preflight", "name": "Preflight"}, "packages": ["@exact/media"]}));
    let errors = app.run(PREFLIGHT, 1);
    assert_eq!(app.run(BUILD, 1), errors);
    let pointers = ["/operations/0/slice", "/operations/1/slice", "/shapes"];
    assert_eq!(errors.len(), pointers.len(), "{errors:?}");
    for (row, pointer) in errors.iter().zip(pointers) {
        assert_eq!(row["file"], json!(file));
        assert_eq!(row["pointer"], pointer);
    }
    let path = app.0.join("app.contract");
    for outcome in [
        format!("{:?}", contract::compile_path_ported(&path).err().unwrap()),
        format!(
            "{:?}",
            contract::compile_path_mapped_with_omissions(&path, false)
                .err()
                .unwrap()
        ),
        format!(
            "{:?}",
            contract::compile_path_mapped_with_omissions(&path, true)
                .err()
                .unwrap()
        ),
        format!(
            "{:?}",
            contract::compile_path_all_with_warnings_inline(&path, true)
                .0
                .err()
                .unwrap()
        ),
    ] {
        for pointer in pointers {
            assert!(
                outcome.contains(pointer) && outcome.contains(file.to_str().unwrap()),
                "{outcome}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn a_declared_file_dependency_can_live_beside_the_app() {
    let app = App::new();
    let library = App::new();
    let name = "fixture-library";
    library.write(
        "package.json",
        &json!({"name": name, "exports": "./index.contract"}).to_string(),
    );
    library.write(
        "index.contract",
        "use Label from \"fixture-label\"\ncomponent Card\n  view\n    Label()\n",
    );
    std::fs::create_dir_all(library.0.join("node_modules/fixture-label")).unwrap();
    library.write(
        "node_modules/fixture-label/package.json",
        r#"{"name":"fixture-label","exports":"./index.contract"}"#,
    );
    library.write(
        "node_modules/fixture-label/index.contract",
        "component Label\n  view\n    text \"Library\"\n",
    );
    app.write(
        "app.contract",
        &format!("use Card from \"{name}\"\ncomponent App\n  view\n    Card()\n"),
    );
    let dependency = format!(
        "file:../{}",
        library.0.file_name().unwrap().to_str().unwrap()
    );
    app.write(
        "package.json",
        &json!({"dependencies": {(name): dependency}}).to_string(),
    );
    app.manifest(&json!({"app": {"id": "example.hello", "name": "Hello"}}));
    std::fs::create_dir(app.0.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&library.0, app.0.join("node_modules").join(name)).unwrap();
    assert!(app.run(BUILD, 0).is_empty());
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("app.plan")).unwrap()).unwrap();
    assert!(plan.strings.iter().any(|text| text == "Library"));

    let outside = App::new();
    library.write(
        "index.contract",
        "use Label from \"./label.contract\"\ncomponent Card\n  view\n    Label()\n",
    );
    let label = library.0.join("label.contract");
    std::os::unix::fs::symlink(outside.0.join("app.contract"), label).unwrap();
    assert!(app
        .run(PREFLIGHT, 1)
        .iter()
        .any(|row| row["code"] == "contract-use-path"));
}

fn require_microphone(app: &App) {
    for args in [PREFLIGHT, BUILD] {
        let errors = app.run(args, 1);
        assert!(
            errors.iter().any(|r| r["name"] == "media.microphone"),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .any(|r| r["name"] == "NSMicrophoneUsageDescription"),
            "{errors:?}"
        );
    }
}

#[test]
fn reached_members_use_the_members_files_import_aliases() {
    let app = App::new();
    app.write("app.contract", "component App\n  members \"./recorder.contract\"\n  view\n    button \"Record\" press=record\n");
    app.write("recorder.contract", "use startAudioRecording as begin from \"@exact/media\"\nmembers App\n  action record\n    begin()\n");
    let mut manifest = json!({"app": {"id": "example.hello", "name": "Hello"},
        "host": {"ios": {}}, "packages": ["@exact/media"]});
    app.manifest(&manifest);
    require_microphone(&app);
    manifest["grants"] = json!(["media.microphone"]);
    manifest["apple"]["permissions"]["NSMicrophoneUsageDescription"] = json!("Record a note.");
    app.manifest(&manifest);
    app.run(BUILD, 0);
}

#[test]
fn named_snapshot_roots_resolve_imported_components() {
    let app = App::new();
    app.write("app.contract", "use Card as Recording from \"./recorder.contract\"\ncomponent App\n  view\n    text \"Hello\"\n");
    app.write(
        "recorder.contract",
        &RECORD.replace("component App", "component Card"),
    );
    for (key, entry) in [
        (
            "widgets",
            json!({"kind": "recorder", "component": "Recording", "families": ["systemSmall"], "props": "Props", "refresh": "refreshCard", "preview": {}}),
        ),
        (
            "live_activities",
            json!({"kind": "recorder", "component": "Recording", "state": "Status", "preview": {}}),
        ),
    ] {
        app.manifest(&json!({"app": {"id": "example.hello", "name": "Hello"},
            "host": {"ios": {}}, "packages": ["@exact/media"], (key): [entry]}));
        require_microphone(&app);
    }
}

#[test]
fn widget_build_lowers_the_imported_component_and_props_aliases() {
    let app = App::new();
    app.write("app.contract", "use Card as Recording, CardProps as Props from \"./card.contract\"\ncomponent App\n  view\n    text \"Hello\"\n");
    app.write("card.contract", "type CardProps = {\n  label: string,\n}\ncomponent Card:\n  props:\n    label: string\n  view:\n    text label\n");
    app.manifest(&json!({"app": {"id": "example.widget", "name": "Widget"},
        "widgets": [{"kind": "recorder", "title": "Recorder", "description": "A card",
            "component": "Recording", "props": "Props", "families": ["systemSmall"],
            "refresh": "refreshCard", "preview": {"label": "Card"}}]}));
    app.run(
        &[
            "build",
            "app.contract",
            "--entry",
            "recorder",
            "--json",
            "-o",
            "widget.plan",
        ],
        0,
    );
    let bytes = std::fs::read(app.0.join("widget.plan")).unwrap();
    let plan = exact_plan::Plan::decode_snapshot(&bytes, "recorder").unwrap();
    assert_eq!(plan.snapshot_entry, "recorder");
}

#[test]
fn local_widget_declarations_match_the_saved_record() {
    let app = App::new();
    app.write("app.contract", "type Props = {\n  label: string,\n}\ncomponent App:\n  view:\n    text \"Hello\"\ncomponent Card:\n  props:\n    label: string\n  view:\n    text label\n");
    app.write("app.contract.d.ts", "stale");
    app.manifest(&json!({"app": {"id": "example.widget", "name": "Widget"},
        "widgets": [{"kind": "status", "title": "Status", "description": "A card",
            "component": "Card", "props": "Props", "families": ["systemSmall"],
            "refresh": "refreshStatus", "preview": {"label": "Ready"}}]}));
    app.run(BUILD, 0);
    let sidecar = contract::package_admission_path(&app.0.join("app.plan"));
    let record: Value = serde_json::from_slice(&std::fs::read(sidecar).unwrap()).unwrap();
    let declarations = std::fs::read_to_string(app.0.join("app.contract.d.ts")).unwrap();
    assert!(declarations.contains("refreshStatus"));
    assert_eq!(record["declarations"], declarations);
}

#[test]
fn a_forwarded_primary_component_has_the_same_grant_requirements() {
    let app = App::new();
    app.write(
        "ui.contract",
        include_str!("fixtures/standard_modules/clipboard.contract"),
    );
    app.write("app.contract", "use App from \"./ui.contract\"\n");
    let mut manifest = json!({"app": {"id": "example.forwarded", "name": "Forwarded"},
        "packages": ["@exact/clipboard"]});
    app.manifest(&manifest);
    for args in [PREFLIGHT, BUILD] {
        let errors = app.run(args, 1);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0]["code"], "manifest-grant-missing");
        assert_eq!(errors[0]["name"], "clipboard.read");
        assert!(!app.0.join("app.plan").exists());
    }
    manifest["grants"] = json!(["clipboard.read"]);
    app.manifest(&manifest);
    app.run(PREFLIGHT, 0);
    app.run(BUILD, 0);
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("app.plan")).unwrap()).unwrap();
    assert!(plan
        .modules
        .iter()
        .any(|row| plan.str(row.declared) == "readText"));
}

#[test]
fn live_activity_build_lowers_imported_component_and_state_aliases() {
    let app = App::new();
    app.write(
        "app.contract",
        &format!(
            "use Card as Recording, CardState as Status from \"./recorder.contract\"\n{RECORD}"
        ),
    );
    app.write(
        "recorder.contract",
        r#"type CardState = {
  label: string,
}
component Card:
  props:
    label: string
  view:
    view slot="lockScreen":
      text label
    view slot="compactLeading":
      text label
    view slot="compactTrailing":
      text label
    view slot="minimal":
      text label
    view slot="expanded":
      view slot="leading":
        text label
      view slot="trailing":
        text label
      view slot="center":
        text label
      view slot="bottom":
        text label
"#,
    );
    app.manifest(
        &json!({"app": {"id": "example.activity", "name": "Activity"},
        "packages": ["@exact/media"], "grants": ["media.microphone"],
        "host": {"ios": {}},
        "apple": {"permissions": {"NSMicrophoneUsageDescription": "Record an audio note."}},
        "live_activities": [{"kind": "recorder", "component": "Recording",
            "state": "Status", "preview": {"label": "Recording"}}]}),
    );
    app.run(
        &[
            "build",
            "app.contract",
            "--entry",
            "recorder",
            "--json",
            "-o",
            "activity.plan",
        ],
        0,
    );
    let bytes = std::fs::read(app.0.join("activity.plan")).unwrap();
    let plan = exact_plan::Plan::decode_snapshot(&bytes, "recorder").unwrap();
    assert_eq!(plan.activity_slots.len(), 8);
}

#[test]
fn watch_pages_require_the_route_sources_grant_and_permission() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"Hello\"\n",
    );
    app.write("watch.contract", "use queryLibrary from \"@exact/photos\"\nroutes nav\n  home \"/\"\n  photo \"/photos/:id\" render=build pages=queryLibrary()\ncomponent Wrist\n  view\n    text \"Photos\"\n");
    let manifest = json!({"app": {"id": "example.hello", "name": "Hello"},
        "host": {"ios": {}}, "packages": ["@exact/photos"],
        "watch": {"source": "watch.contract", "component": "Wrist"}});
    app.manifest(&manifest);
    for args in [PREFLIGHT, BUILD] {
        let errors = app.run(args, 1);
        for name in ["photos.library", "NSPhotoLibraryUsageDescription"] {
            assert!(errors.iter().any(|r| r["name"] == name), "{errors:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_reached_imported_component_can_place_a_workspace_view() {
    let app = App::new();
    workspace_package(
        &app,
        "@example/camera",
        &json!({
            "kind": "interface", "name": "@example/camera",
            "views": {"camera-preview": {}},
            "names": [{"send": "capture", "answers": null, "grants": ["device.camera"]}]
        }),
    );
    app.write(
        "app.contract",
        "use Card from \"./card.contract\"\ncomponent App\n  view\n    Card()\n",
    );
    app.write(
        "card.contract",
        "component Card\n  view\n    camera-preview\n",
    );
    app.manifest(&json!({"app": {"id": "example.hello", "name": "Hello"},
        "packages": ["@example/camera"], "grants": ["device.camera"]}));
    app.run(PREFLIGHT, 0);
    app.run(BUILD, 0);
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("app.plan")).unwrap()).unwrap();
    assert_eq!(plan.views.len(), 1);
    assert_eq!(plan.str(plan.views[0].tag), "camera-preview");
}

#[cfg(unix)]
#[test]
fn a_malformed_implicit_import_preserves_the_next_view_package() {
    let app = App::new();
    workspace_package(
        &app,
        "@fixture/camera",
        &json!({
            "kind": "interface", "name": "@fixture/camera",
            "views": {"camera-preview": {}}, "names": [],
            "config": {"web": {"lens": {"type": "string", "required": true}}}
        }),
    );
    let bad = app.0.join("node_modules/bad");
    std::fs::create_dir(&bad).unwrap();
    app.write(
        "node_modules/bad/package.json",
        r#"{"name":"bad","exports":"./exact.json"}"#,
    );
    app.write("node_modules/bad/exact.json", "{");
    app.write("app.ts", "import { ignored } from 'bad';\n");
    app.write(
        "app.contract",
        "component App\n  view\n    camera-preview\n",
    );
    let mut manifest = json!({"app": {"id": "example.recovery", "name": "Recovery"},
        "packages": ["@fixture/camera"]});
    app.manifest(&manifest);
    for args in [PREFLIGHT, BUILD] {
        let errors = app.run(args, 1);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|error| error["id"] == "contract-use-declaration"
                    && error["message"]
                        .as_str()
                        .unwrap()
                        .contains("bad/exact.json: not JSON")),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .any(|error| error["id"] == "manifest-config-missing" && error["name"] == "lens"),
            "{errors:?}"
        );
    }
    std::fs::remove_file(app.0.join("app.ts")).unwrap();
    manifest["packages"] = json!({"@fixture/camera": {"web": {"lens": "wide"}}});
    app.manifest(&manifest);
    app.run(PREFLIGHT, 0);
    app.run(BUILD, 0);
}

#[test]
fn a_package_imported_only_by_typescript_counts_in_the_roster() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"Hello\"\n",
    );
    app.write("app.ts", "import './clipboard';\n");
    for (name, reexport) in [
        ("readText", false),
        (r"read\u0054ext", false),
        (r#""read\u0054ext""#, false),
        (r"read\u{54}ext", false),
        (r#""read\x54ext""#, false),
        (r#""read\u0054ext""#, true),
    ] {
        let source = if reexport {
            format!("export {{ {name} }} from '@exact/clipboard';\n")
        } else {
            format!("import {{ {name} as read, type writeText }} from '@exact/clipboard';\nexport {{ read }};\n")
        };
        app.write("clipboard.ts", &source);
        app.manifest(&json!({"app": {"id": "example.hello", "name": "Hello"},
            "packages": ["@exact/clipboard"]}));
        for args in [PREFLIGHT, BUILD] {
            let errors = app.run(args, 1);
            assert_eq!(errors.len(), 1, "{name}: {errors:?}");
            assert_eq!(errors[0]["name"], "clipboard.read", "{name}: {errors:?}");
        }
        app.manifest(&json!({"app": {"id": "example.hello", "name": "Hello"},
            "packages": ["@exact/clipboard"], "grants": ["clipboard.read"]}));
        app.run(PREFLIGHT, 0);
        let (plan, _) = contract::compile_path_all(&app.0.join("app.contract"), true).unwrap();
        assert_eq!(
            plan.modules
                .iter()
                .map(|row| plan.str(row.declared))
                .collect::<Vec<_>>(),
            ["readText"]
        );
    }
    std::fs::remove_file(app.0.join("clipboard.ts")).unwrap();
    let errors = app.run(PREFLIGHT, 1);
    assert!(
        errors
            .iter()
            .any(|r| r["code"] == "manifest-package-unused"),
        "{errors:?}"
    );
}

#[test]
fn a_typescript_only_recording_import_requires_the_microphone_and_usage_description() {
    let app = App::new();
    app.write(
        "app.contract",
        "component App\n  view\n    text \"Hello\"\n",
    );
    app.write(
        "app.ts",
        "export { startAudioRecording as record } from '@exact/media';\n",
    );
    let mut manifest = json!({"app": {"id": "example.record", "name": "Record"},
        "host": {"ios": {}}, "packages": ["@exact/media"]});
    app.manifest(&manifest);
    require_microphone(&app);
    manifest["grants"] = json!(["media.microphone"]);
    manifest["apple"]["permissions"]["NSMicrophoneUsageDescription"] = json!("Record a note.");
    app.manifest(&manifest);
    app.run(PREFLIGHT, 0);
}

#[test]
fn module_schema_platform_settings_are_checked_at_their_paths() {
    let app = App::new();
    let mut manifest = complete();
    manifest["packages"] = json!({"@exact/sign-in": {"web": false}, "@exact/keyboard": {"web": {"unknown": true}}, "@exact/media": {}});
    app.manifest(&manifest);
    for args in [PREFLIGHT, BUILD] {
        let errors = app.run(args, 1);
        for (code, pointer) in [
            ("manifest-value", "/packages/@exact~1sign-in/web"),
            (
                "manifest-unknown-key",
                "/packages/@exact~1keyboard/web/unknown",
            ),
        ] {
            assert!(
                errors
                    .iter()
                    .any(|r| r["code"] == code && r["pointer"] == pointer),
                "{errors:?}"
            );
        }
    }
}

#[path = "preflight/local.rs"]
mod local;
#[path = "preflight/providers.rs"]
mod providers;
#[path = "preflight/regressions.rs"]
mod regressions;
