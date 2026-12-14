//! Concurrent delivery and key repeat on an applied window.
use super::*;

const CASES: [&str; 4] = ["repeat", "busy", "pressure", "resize"];

fn valid_run(case: &str, report: &serde_json::Value) -> bool {
    let Some(samples) = report["samples"].as_array() else {
        return false;
    };
    CASES.contains(&case)
        && report["case"] == case
        && samples.len() == 120
        && (case != "pressure" || report["passes"].as_u64().is_some_and(|n| n > 0))
        && samples.iter().enumerate().all(|(i, s)| {
            let n = if case == "repeat" { 0 } else { (i + 3) / 5 };
            s["status"] == format!("Thread {} / {} unread / 200", i + 1, 100 + n)
                && s["covered"] == true
                && s["applied_ms"].as_f64().is_some_and(|v| v >= 0.)
        })
}

#[test]
fn rejects_missed_input_stale_counts_blanks_and_absent_load() {
    let samples: Vec<_> = (0..120)
        .map(|i| {
            serde_json::json!({
                "status":format!("Thread {} / {} unread / 200", i + 1, 100 + (i + 3) / 5),
                "covered":true, "applied_ms":1
            })
        })
        .collect();
    let mut report = serde_json::json!({"case":"pressure","samples":samples,"passes":2});
    assert!(valid_run("pressure", &report));
    for field in ["status", "covered", "applied_ms"] {
        let mut bad = report.clone();
        bad["samples"][30][field] = serde_json::Value::Null;
        assert!(!valid_run("pressure", &bad));
    }
    let mut stale = report.clone();
    stale["samples"][2]["status"] = "Thread 3 / 100 unread / 200".into();
    assert!(!valid_run("pressure", &stale));
    let mut lost = report.clone();
    lost["samples"].as_array_mut().unwrap().remove(20);
    assert!(!valid_run("pressure", &lost));
    report["passes"] = 0.into();
    assert!(!valid_run("pressure", &report));
}

#[test]
#[ignore = "builds an optimized AppKit window and replays four paced input cases"]
fn incoming_mail_during_key_repeat() {
    let ws = workspace_root();
    let out = std::env::var_os("EXACT_MAIL_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| ws.join("target/macos-mail"))
        .join("load");
    let app = ws.join("host/macos/tests/mail/load");
    let source = [include_str!("Load.swift"), include_str!("Window.swift")].join("\n");
    let home = build_window_fixture(&app, &out, "InboxLoad", &source, WindowMode::Offscreen);
    for case in CASES {
        let result = Command::new(home.path().join("InboxLoad.app/Contents/MacOS/InboxLoad"))
            .arg("--exact-background")
            .arg(case)
            .current_dir(home.path())
            .env("HOME", home.path())
            .env("CFFIXED_USER_HOME", home.path())
            .env("TMPDIR", home.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{case} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let path = home.path().join("report.json");
        let bytes = fs::read(&path).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["worker"], true);
        assert!(valid_run(case, &report), "{case}");
        fs::write(out.join(format!("{case}.json")), bytes).unwrap();
        fs::remove_file(path).unwrap();
    }
}
