use super::{build, fs, write, Build};

#[test]
fn relative_app_imports_share_modules_and_track_their_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("editor");
    write(
        &app,
        "app.json",
        r#"{"name":"Editor","app":{"id":"org.example.editor","name":"Editor"}}"#,
    );
    write(&app, "app.contract", "component App:\n  state gain = 1\n  resource label = describe(gain) as shape string\n  view:\n    text label\n");
    write(&app, "app.ts", "import { label as format } from './lib/label';\nimport { unit } from './unit.ts';\nexport function describe(n: number) { return format(n) + unit(); }");
    write(&app, "lib/label.ts", "import { type Unit, unit } from '../unit';\nexport function label(n: number) { return n.toString() + unit(); }");
    let publish = |name: &str| {
        build(&Build {
            development: true,
            app: app.clone(),
            out: tmp.path().join(name),
            fragment: None,
        })
    };
    let mut previous = None;
    for (name, symbol) in [("gain", "dB"), ("time", "ms")] {
        write(
            &app,
            "unit.ts",
            &format!("import {{ describe }} from './app'; export type Unit = string; export function unit(): Unit {{ return '{symbol}'; }}"),
        );
        let result = publish(name);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let site = tmp.path().join(name);
        let assets = site.join("assets");
        let group = fs::read_dir(&assets)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        assert_eq!(fs::read_dir(&group).unwrap().count(), 3);
        let output = std::process::Command::new("bun")
            .args([
                "-e",
                "import { describe } from './m0.mjs'; console.log(describe(2));",
            ])
            .current_dir(&group)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            format!("2{symbol}{symbol}")
        );
        let provenance: serde_json::Value =
            serde_json::from_slice(&fs::read(site.join("provenance.json")).unwrap()).unwrap();
        let now = (
            group.file_name().unwrap().to_owned(),
            provenance["inputs_sha256"].clone(),
        );
        if let Some((asset, inputs)) = previous {
            assert_ne!(now.0, asset);
            assert_ne!(now.1, inputs);
        }
        previous = Some(now);
    }
    write(
        &app,
        "unit.ts",
        "export function unit() { return Date.now(); }",
    );
    let invalid = publish("impure");
    assert_ne!(invalid.exit_code, 0);
    assert!(format!("{:?}", invalid.findings).contains("forbidden global"));
    write(&app, "unit.ts", "export function other() { return 'dB'; }");
    let missing = publish("missing");
    assert_ne!(missing.exit_code, 0);
    assert!(format!("{:?}", missing.findings).contains("does not export `unit`"));

    write(
        tmp.path(),
        "outside.ts",
        "export function unit() { return 'private'; }",
    );
    write(
        &app,
        "app.ts",
        "import { unit } from '../outside'; export function describe() { return unit(); }",
    );
    let escaped = publish("outside");
    assert_ne!(escaped.exit_code, 0);
    assert!(format!("{:?}", escaped.findings).contains("inside the app"));
    assert!(!tmp.path().join("outside").exists());
}
