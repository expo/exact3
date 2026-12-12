//! Seeded defect witness for `outside-process-assistive-tree-android` (`LLP 1207` D7):
//! builds a real Android hybrid ARM64 APK, installs and launches it on an attached Android
//! emulator, reads the outside-process accessibility hierarchy via `uiautomator dump`, drives
//! real taps on checkbox/switch/cover controls at their reported screen bounds, and refuses
//! seeded outside-process tree regressions.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PKG: &str = "org.exact.axprobe";
const DUMP_PATH: &str = "/sdcard/exact-ax-probe.xml";

const AX_PROBE_APP: &str = r##"
component App:
  state agreed = false
  state muted = true
  state covered = false
  action toggleAgree:
    agreed = !agreed
  action toggleMute:
    muted = !muted
  action openCover:
    covered = true
  view:
    column width="100%" height="100%" background-color="#f8fafc" padding=24 gap=16:
      text "Accessibility Probe" role="heading" aria-level=1 font-size=22 testId="hdr"
      button role="checkbox" aria-checked=agreed aria-label="Accept terms" press=toggleAgree width=240 height=56 background-color="#e2e8f0" testId="chk-agree":
        text "Agree"
      button role="switch" aria-checked=muted press=toggleMute width=240 height=56 background-color="#e2e8f0" testId="sw-mute":
        text "Mute"
      text "Hidden secret" aria-hidden=true testId="hidden-secret"
      button press=openCover width=240 height=56 background-color="#cbd5e1" testId="open-cover":
        text "Open Cover"
      if covered:
        column position="absolute" inset=0 background-color="#0f172a" padding=32 testId="cover-panel":
          text "Cover Active" font-size=24 color="#f8fafc" testId="cover-label"
"##;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical repo root")
}

fn adb(serial: &str, args: &[&str]) -> (bool, String, String) {
    let out = Command::new("adb")
        .arg("-s")
        .arg(serial)
        .args(args)
        .output()
        .expect("invoke adb");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn pick_available_device() -> String {
    if let Ok(serial) = std::env::var("EXACT_ANDROID_SERIAL") {
        let trimmed = serial.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let out = Command::new("adb")
        .arg("devices")
        .output()
        .expect("run adb devices");
    assert!(
        out.status.success(),
        "adb devices failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut online: Vec<String> = Vec::new();
    for line in stdout.lines().skip(1) {
        let mut parts = line.split_whitespace();
        if let (Some(serial), Some("device")) = (parts.next(), parts.next()) {
            online.push(serial.to_owned());
        }
    }
    if online.is_empty() {
        eprintln!(
            "Android emulator unavailable (exit 77): no online device in `adb devices`:\n{stdout}"
        );
        std::process::exit(77);
    }
    // Prefer a device not currently holding a foreign UiAutomation connection.
    for serial in &online {
        let (ok, dump, _) = adb(serial, &["shell", "dumpsys", "accessibility"]);
        if ok && !dump.contains("Ui Automation[") {
            return serial.clone();
        }
    }
    eprintln!(
        "Android emulator unavailable (exit 77): every online device ({online:?}) holds a foreign UiAutomation connection"
    );
    std::process::exit(77);
}

struct TempStage(PathBuf);

impl TempStage {
    fn new(prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp stage dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempStage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct InstalledApk {
    serial: String,
    pkg: String,
}

impl Drop for InstalledApk {
    fn drop(&mut self) {
        let _ = adb(&self.serial, &["shell", "am", "force-stop", &self.pkg]);
        let _ = adb(&self.serial, &["shell", "rm", "-f", DUMP_PATH]);
        let _ = adb(&self.serial, &["uninstall", &self.pkg]);
    }
}

#[derive(Clone, Debug)]
struct AxNode {
    resource_id: String,
    class: String,
    text: String,
    content_desc: String,
    checkable: bool,
    checked: bool,
    enabled: bool,
    bounds: Option<(i32, i32, i32, i32)>,
}

impl AxNode {
    fn center(&self) -> (i32, i32) {
        let (l, t, r, b) = self.bounds.expect("node bounds");
        ((l + r) / 2, (t + b) / 2)
    }
}

fn parse_bounds(raw: &str) -> Option<(i32, i32, i32, i32)> {
    // Format: "[l,t][r,b]"
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?;
    let (lt, rb) = inner.split_once("][")?;
    let (l, t) = lt.split_once(',')?;
    let (r, b) = rb.split_once(',')?;
    Some((
        l.parse().ok()?,
        t.parse().ok()?,
        r.parse().ok()?,
        b.parse().ok()?,
    ))
}

fn parse_uiautomator_xml(xml: &str) -> Vec<AxNode> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<node ") {
        rest = &rest[pos + 6..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let attrs_str = &rest[..end];
        let mut attrs: BTreeMap<&str, String> = BTreeMap::new();
        let mut s = attrs_str;
        while let Some(eq) = s.find("=\"") {
            let key = s[..eq].trim();
            let after_eq = &s[eq + 2..];
            let Some(close) = after_eq.find('"') else {
                break;
            };
            let val = after_eq[..close]
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'");
            attrs.insert(key, val);
            s = &after_eq[close + 1..];
        }
        let get = |k: &str| attrs.get(k).cloned().unwrap_or_default();
        out.push(AxNode {
            resource_id: get("resource-id"),
            class: get("class"),
            text: get("text"),
            content_desc: get("content-desc"),
            checkable: get("checkable") == "true",
            checked: get("checked") == "true",
            enabled: get("enabled") == "true",
            bounds: parse_bounds(&get("bounds")),
        });
        rest = &rest[end + 1..];
    }
    out
}

fn dump_outside_process_tree(serial: &str) -> Vec<AxNode> {
    let (ok, stdout, stderr) = adb(serial, &["shell", "uiautomator", "dump", DUMP_PATH]);
    assert!(
        ok,
        "uiautomator dump failed on {serial}: stdout={stdout:?} stderr={stderr:?}"
    );
    let (cat_ok, xml, cat_err) = adb(serial, &["shell", "cat", DUMP_PATH]);
    assert!(cat_ok, "cat {DUMP_PATH} failed: {cat_err}");
    parse_uiautomator_xml(&xml)
}

fn wait_for_tree<F>(serial: &str, timeout: Duration, label: &str, pred: F) -> Vec<AxNode>
where
    F: Fn(&[AxNode]) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        let nodes = dump_outside_process_tree(serial);
        if pred(&nodes) {
            return nodes;
        }
        last = nodes;
        thread::sleep(Duration::from_millis(250));
    }
    panic!("timed out waiting for outside-process accessibility state ({label}); last nodes: {last:#?}");
}

fn by_id<'a>(nodes: &'a [AxNode], short_id: &str) -> Option<&'a AxNode> {
    let full = format!("{PKG}:id/{short_id}");
    nodes.iter().find(|n| n.resource_id == full)
}

#[derive(Clone)]
struct TreeJourney {
    initial: Vec<AxNode>,
    after_agree: Vec<AxNode>,
    after_mute: Vec<AxNode>,
    after_cover: Vec<AxNode>,
}

fn verify_outside_process_journey(j: &TreeJourney) -> Result<(), String> {
    let hdr = by_id(&j.initial, "hdr").ok_or_else(|| {
        "missing heading node in initial outside-process accessibility tree".to_owned()
    })?;
    if hdr.text != "Accessibility Probe" {
        return Err(format!("heading text mismatch: {:?}", hdr.text));
    }
    if by_id(&j.initial, "hidden-secret").is_some()
        || j.initial.iter().any(|n| n.text.contains("Hidden secret"))
    {
        return Err("aria-hidden node leaked into outside-process accessibility tree".into());
    }
    let chk0 = by_id(&j.initial, "chk-agree")
        .ok_or_else(|| "missing chk-agree in initial outside-process tree".to_owned())?;
    if chk0.class != "android.widget.CheckBox"
        || chk0.content_desc != "Accept terms"
        || !chk0.checkable
        || chk0.checked
        || !chk0.enabled
    {
        return Err(format!("initial CheckBox semantics wrong: {chk0:?}"));
    }
    let sw0 = by_id(&j.initial, "sw-mute")
        .ok_or_else(|| "missing sw-mute in initial outside-process tree".to_owned())?;
    if sw0.class != "android.widget.Switch" || !sw0.checkable || !sw0.checked {
        return Err(format!("initial Switch semantics wrong: {sw0:?}"));
    }

    let chk1 = by_id(&j.after_agree, "chk-agree")
        .ok_or_else(|| "missing chk-agree after tap".to_owned())?;
    if !chk1.checked {
        return Err(
            "toggled CheckBox did not report checked=true in outside-process accessibility tree"
                .into(),
        );
    }

    let sw1 =
        by_id(&j.after_mute, "sw-mute").ok_or_else(|| "missing sw-mute after tap".to_owned())?;
    if sw1.checked {
        return Err(
            "toggled Switch did not report checked=false in outside-process accessibility tree"
                .into(),
        );
    }

    let cover = by_id(&j.after_cover, "cover-label")
        .ok_or_else(|| "missing cover-label after opening opaque cover".to_owned())?;
    if cover.text != "Cover Active" {
        return Err(format!("cover label text mismatch: {:?}", cover.text));
    }
    for hidden_id in ["chk-agree", "sw-mute", "open-cover"] {
        if let Some(leaked) = by_id(&j.after_cover, hidden_id) {
            return Err(format!(
                "covered control remained exposed in outside-process accessibility tree: {}",
                leaked.resource_id
            ));
        }
    }
    Ok(())
}

fn build_probe_apk(root: &Path, stage: &Path) -> PathBuf {
    let app_dir = stage.join("ax-probe-app");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(app_dir.join("app.contract"), AX_PROBE_APP).unwrap();
    fs::write(
        app_dir.join("app.json"),
        format!(r#"{{"name":"AxProbe","app":{{"name":"AxProbe","id":"{PKG}"}}}}"#),
    )
    .unwrap();
    let apk_path = stage.join("ax-probe.apk");
    let status = Command::new(root.join("android/hybrid/build.sh"))
        .arg(&app_dir)
        .args(["--out"])
        .arg(&apk_path)
        .args(["--pkg", PKG, "--name", "AxProbe", "--profile", "release"])
        .current_dir(root)
        .status()
        .expect("run android/hybrid/build.sh");
    assert!(status.success(), "android/hybrid/build.sh failed: {status}");
    apk_path
}

#[test]
#[ignore = "builds and drives an Android hybrid APK on an attached Android emulator and reads its outside-process accessibility tree"]
fn android_outside_process_assistive_tree_and_seeded_regressions() {
    let serial = pick_available_device();
    let root = repo_root();
    let stage = TempStage::new("exact-ax-probe");
    let apk_path = build_probe_apk(&root, stage.path());

    let _cleanup = InstalledApk {
        serial: serial.clone(),
        pkg: PKG.to_owned(),
    };
    let (ok, out, err) = adb(&serial, &["install", "-r", apk_path.to_str().unwrap()]);
    assert!(ok, "adb install failed: stdout={out} stderr={err}");

    // Ensure display is awake and unlocked before launching.
    let _ = adb(&serial, &["shell", "input", "keyevent", "KEYCODE_WAKEUP"]);
    let _ = adb(&serial, &["shell", "wm", "dismiss-keyguard"]);
    let component = format!("{PKG}/exact.android.ExactActivity");
    let (start_ok, start_out, start_err) =
        adb(&serial, &["shell", "am", "start", "-W", "-n", &component]);
    assert!(
        start_ok,
        "am start failed: stdout={start_out} stderr={start_err}"
    );

    let initial = wait_for_tree(
        &serial,
        Duration::from_secs(20),
        "initial controls",
        |nodes| {
            by_id(nodes, "chk-agree").is_some()
                && by_id(nodes, "sw-mute").is_some()
                && by_id(nodes, "open-cover").is_some()
        },
    );

    // Tap chk-agree at the exact screen bounds published in the outside-process accessibility tree.
    let (ax, ay) = by_id(&initial, "chk-agree").unwrap().center();
    let (tap_ok, _, tap_err) = adb(
        &serial,
        &["shell", "input", "tap", &ax.to_string(), &ay.to_string()],
    );
    assert!(tap_ok, "tap chk-agree failed: {tap_err}");
    let after_agree = wait_for_tree(
        &serial,
        Duration::from_secs(10),
        "chk-agree checked",
        |nodes| by_id(nodes, "chk-agree").is_some_and(|n| n.checked),
    );

    // Tap sw-mute to flip checked=true -> false.
    let (mx, my) = by_id(&after_agree, "sw-mute").unwrap().center();
    let (tap_ok, _, tap_err) = adb(
        &serial,
        &["shell", "input", "tap", &mx.to_string(), &my.to_string()],
    );
    assert!(tap_ok, "tap sw-mute failed: {tap_err}");
    let after_mute = wait_for_tree(
        &serial,
        Duration::from_secs(10),
        "sw-mute unchecked",
        |nodes| by_id(nodes, "sw-mute").is_some_and(|n| !n.checked),
    );

    // Tap open-cover to mount an opaque full-screen cover panel hiding the controls beneath it.
    let (cx, cy) = by_id(&after_mute, "open-cover").unwrap().center();
    let (tap_ok, _, tap_err) = adb(
        &serial,
        &["shell", "input", "tap", &cx.to_string(), &cy.to_string()],
    );
    assert!(tap_ok, "tap open-cover failed: {tap_err}");
    let after_cover = wait_for_tree(&serial, Duration::from_secs(10), "cover active", |nodes| {
        by_id(nodes, "cover-label").is_some_and(|n| n.text == "Cover Active")
    });

    let journey = TreeJourney {
        initial,
        after_agree,
        after_mute,
        after_cover,
    };
    verify_outside_process_journey(&journey).expect(
        "live Android outside-process accessibility tree must match semantics and occlusion",
    );

    // Seed 1: leaking a covered control into the outside-process tree while covered must be refused.
    let mut leaked_cover = journey.clone();
    let leaked_checkbox = by_id(&journey.after_mute, "chk-agree").unwrap().clone();
    leaked_cover.after_cover.push(leaked_checkbox);
    let diagnostic = verify_outside_process_journey(&leaked_cover).unwrap_err();
    assert!(
        diagnostic
            .contains("covered control remained exposed in outside-process accessibility tree"),
        "{diagnostic}"
    );

    // Seed 2: omitting checked=true state transition in the outside-process tree must be refused.
    let mut dropped_checked = journey.clone();
    for node in &mut dropped_checked.after_agree {
        if node.resource_id == format!("{PKG}:id/chk-agree") {
            node.checked = false;
        }
    }
    let checked_err = verify_outside_process_journey(&dropped_checked).unwrap_err();
    assert!(
        checked_err.contains("toggled CheckBox did not report checked=true"),
        "{checked_err}"
    );

    // Seed 3: leaking an aria-hidden node into the outside-process tree must be refused.
    let mut leaked_hidden = journey.clone();
    leaked_hidden.initial.push(AxNode {
        resource_id: format!("{PKG}:id/hidden-secret"),
        class: "android.widget.TextView".into(),
        text: "Hidden secret".into(),
        content_desc: String::new(),
        checkable: false,
        checked: false,
        enabled: true,
        bounds: Some((0, 0, 100, 40)),
    });
    let hidden_err = verify_outside_process_journey(&leaked_hidden).unwrap_err();
    assert!(
        hidden_err.contains("aria-hidden node leaked into outside-process accessibility tree"),
        "{hidden_err}"
    );

    eprintln!("seed refused: android-outside-process-assistive-tree :: {diagnostic}");
}
