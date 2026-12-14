//! Seeded defect witness for `spurious-history-entries-android` (`LLP 1207` D7):
//! builds a real Android hybrid ARM64 APK (`org.exact.historyprobe`), installs and launches it on
//! an attached Android emulator, verifies cold open lands at `/` (depth 1), traverses `push /step1`
//! -> `replace /step2`, presses `KEYCODE_BACK` once and verifies it returns directly to `/`
//! (never `/step1`), then presses `KEYCODE_BACK` at root `/` and verifies Android exits the
//! Activity cleanly (confirming Predictive Back is unregistered at depth 1 with zero extra root
//! entries).
//!
//! It also verifies exact `ENTR` entry counts in-process via `Session`, then repackages an
//! out-of-band seeded APK whose temporary `ExactActivity.kt` copy adds an extra native history
//! entry on load (`Native.open(h, "/step1", nowMs())`), drives the same live emulator check, and
//! asserts the address and stack-position check refuses the spurious entry.

use exact_android::entries_delta::{
    decode_entries_tail, encode_entries_tail, extract_entries_with, predictive_back_enabled,
};
use exact_android::{FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PKG: &str = "org.exact.historyprobe";
const DUMP_PATH: &str = "/sdcard/exact-history-probe.xml";
const SEED_NAME: &str = "android-spurious-history-entries";

const HISTORY_PROBE_APP: &str = r##"
routes nav:
  home "/" HomePage:
    step1 "/step1" Step1Page
    step2 "/step2" Step2Page
  notfound NotFound

component App:
  view:
    main width="100%" height="100%" navigationBack="back":
      outlet

component HomePage:
  action pushStep1:
    nav = push(nav, "/step1")

  view:
    column position="absolute" inset=0 box-sizing="border-box" background-color="-exact-background" padding=24 gap=16:
      text "Home /" role="heading" aria-level=1 font-size=22 testId="home-hdr"
      text `Route | name=${top(nav).name}` font-size=16 testId="route-state"
      button press=pushStep1 width="14rem" height=52 background-color="AccentColor" testId="btn-push-step1":
        text "Push Step 1" color="-exact-label"

component Step1Page:
  action replaceStep2:
    nav = replace(nav, "/step2")

  view:
    column position="absolute" inset=0 box-sizing="border-box" background-color="-exact-background" padding=24 gap=16:
      text "Step 1 /step1" role="heading" aria-level=1 font-size=22 testId="step1-hdr"
      text `Route | name=${top(nav).name}` font-size=16 testId="route-state"
      button press=replaceStep2 width="14rem" height=52 background-color="AccentColor" testId="btn-replace-step2":
        text "Replace Step 2" color="-exact-label"

component Step2Page:
  view:
    column position="absolute" inset=0 box-sizing="border-box" background-color="-exact-background" padding=24 gap=16:
      text "Step 2 /step2" role="heading" aria-level=1 font-size=22 testId="step2-hdr"
      text `Route | name=${top(nav).name}` font-size=16 testId="route-state"

component NotFound:
  view:
    text "Not Found" testId="not-found"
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
    text: String,
    bounds: (i32, i32, i32, i32),
}

impl AxNode {
    fn center(&self) -> (i32, i32) {
        (
            (self.bounds.0 + self.bounds.2) / 2,
            (self.bounds.1 + self.bounds.3) / 2,
        )
    }
}

fn decode_xml_entities(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn parse_bounds(raw: &str) -> Option<(i32, i32, i32, i32)> {
    let trimmed = raw.strip_prefix('[')?.strip_suffix(']')?;
    let (a, b) = trimmed.split_once("][")?;
    let (x1, y1) = a.split_once(',')?;
    let (x2, y2) = b.split_once(',')?;
    Some((
        x1.parse().ok()?,
        y1.parse().ok()?,
        x2.parse().ok()?,
        y2.parse().ok()?,
    ))
}

fn parse_uiautomator_nodes(xml: &str) -> Vec<AxNode> {
    let mut nodes = Vec::new();
    let mut cursor = xml;
    while let Some(pos) = cursor.find("<node ") {
        let rest = &cursor[pos + 6..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..end];
        cursor = &rest[end + 1..];

        let mut attrs: BTreeMap<String, String> = BTreeMap::new();
        let bytes = tag.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
                i += 1;
            }
            let key_start = i;
            while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() || bytes[i] != b'=' {
                break;
            }
            let key = &tag[key_start..i];
            i += 1;
            if i >= bytes.len() || bytes[i] != b'"' {
                break;
            }
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let val = decode_xml_entities(&tag[val_start..i]);
            if i < bytes.len() {
                i += 1;
            }
            attrs.insert(key.to_owned(), val);
        }

        let bounds = attrs
            .get("bounds")
            .and_then(|b| parse_bounds(b))
            .unwrap_or((0, 0, 0, 0));
        nodes.push(AxNode {
            resource_id: attrs.remove("resource-id").unwrap_or_default(),
            text: attrs.remove("text").unwrap_or_default(),
            bounds,
        });
    }
    nodes
}

fn dump_tree(serial: &str) -> Vec<AxNode> {
    let (ok, out, err) = adb(serial, &["shell", "uiautomator", "dump", DUMP_PATH]);
    assert!(
        ok && (out.contains("UI hierchary dumped") || out.contains("dumped to")),
        "uiautomator dump failed on {serial}: stdout={out:?} stderr={err:?}"
    );
    let (ok, xml, err) = adb(serial, &["shell", "cat", DUMP_PATH]);
    assert!(ok, "cat {DUMP_PATH} failed: {err}");
    parse_uiautomator_nodes(&xml)
}

fn wait_for_tree(
    serial: &str,
    timeout: Duration,
    pred: impl Fn(&[AxNode]) -> bool,
) -> Result<Vec<AxNode>, Vec<AxNode>> {
    let deadline = Instant::now() + timeout;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        let nodes = dump_tree(serial);
        if pred(&nodes) {
            return Ok(nodes);
        }
        last = nodes;
        thread::sleep(Duration::from_millis(200));
    }
    Err(last)
}

fn find_by_id<'a>(nodes: &'a [AxNode], id: &str) -> Option<&'a AxNode> {
    let full = format!("{PKG}:id/{id}");
    nodes.iter().find(|n| n.resource_id == full)
}

fn tap(serial: &str, x: i32, y: i32) {
    let xs = x.to_string();
    let ys = y.to_string();
    let (ok, out, err) = adb(serial, &["shell", "input", "tap", &xs, &ys]);
    assert!(ok, "adb input tap {x} {y} failed: {out} {err}");
}

fn press_back(serial: &str) {
    let (ok, out, err) = adb(serial, &["shell", "input", "keyevent", "4"]);
    assert!(ok, "adb KEYCODE_BACK failed: {out} {err}");
}

fn is_app_in_foreground(serial: &str) -> bool {
    let (ok, out, _) = adb(serial, &["shell", "dumpsys", "window", "windows"]);
    if !ok {
        return false;
    }
    out.lines().any(|line| {
        (line.contains("mCurrentFocus=") || line.contains("mFocusedApp=")) && line.contains(PKG)
    })
}

fn install_and_launch(serial: &str, apk: &Path) {
    let _ = adb(serial, &["shell", "am", "force-stop", PKG]);
    let (ok, out, err) = adb(serial, &["install", "-r", apk.to_str().unwrap()]);
    assert!(ok, "adb install failed on {serial}: {out} {err}");
    let (ok, out, err) = adb(
        serial,
        &[
            "shell",
            "am",
            "start",
            "-W",
            "-n",
            &format!("{PKG}/exact.android.ExactActivity"),
        ],
    );
    assert!(ok, "am start failed on {serial}: {out} {err}");
}

fn drive_history_journey(serial: &str, apk: &Path) -> Result<(), String> {
    install_and_launch(serial, apk);

    // 1. Wait for any route header to settle on cold open.
    let initial = wait_for_tree(serial, Duration::from_secs(15), |nodes| {
        find_by_id(nodes, "route-state").is_some()
    })
    .map_err(|last| format!("initial route did not mount: {last:#?}"))?;

    // Wait briefly so any spurious on-open navigation has settled before inspecting address.
    thread::sleep(Duration::from_millis(300));
    let settled_open = dump_tree(serial);
    let open_state = find_by_id(&settled_open, "route-state")
        .or_else(|| find_by_id(&initial, "route-state"))
        .map(|n| n.text.clone())
        .unwrap_or_default();
    if open_state != "Route | name=home" || find_by_id(&settled_open, "home-hdr").is_none() {
        return Err(format!(
            "opening / added an extra native history entry: landed at {open_state:?} instead of home (/)"
        ));
    }

    // 2. Push /step1, then replace with /step2 (stack must remain [/, /step2], depth 2).
    let (px, py) = find_by_id(&settled_open, "btn-push-step1")
        .expect("btn-push-step1")
        .center();
    tap(serial, px, py);
    let step1_tree = wait_for_tree(serial, Duration::from_secs(10), |nodes| {
        find_by_id(nodes, "step1-hdr").is_some()
            && find_by_id(nodes, "route-state").is_some_and(|n| n.text == "Route | name=step1")
    })
    .map_err(|last| format!("push /step1 did not mount: {last:#?}"))?;

    let (rx, ry) = find_by_id(&step1_tree, "btn-replace-step2")
        .expect("btn-replace-step2")
        .center();
    tap(serial, rx, ry);
    wait_for_tree(serial, Duration::from_secs(10), |nodes| {
        find_by_id(nodes, "step2-hdr").is_some()
            && find_by_id(nodes, "step1-hdr").is_none()
            && find_by_id(nodes, "route-state").is_some_and(|n| n.text == "Route | name=step2")
    })
    .map_err(|last| format!("replace /step2 did not mount: {last:#?}"))?;

    // 3. Single Back from /step2 MUST jump straight back to / (never stopping at /step1).
    press_back(serial);
    let after_back = wait_for_tree(serial, Duration::from_secs(10), |nodes| {
        find_by_id(nodes, "step2-hdr").is_none() && find_by_id(nodes, "route-state").is_some()
    })
    .map_err(|last| format!("Back from /step2 did not leave /step2: {last:#?}"))?;
    let back_state = find_by_id(&after_back, "route-state")
        .map(|n| n.text.clone())
        .unwrap_or_default();
    if back_state != "Route | name=home" || find_by_id(&after_back, "home-hdr").is_none() {
        return Err(format!(
            "spurious history entry after replace: single Back landed at {back_state:?} instead of home (/)"
        ));
    }

    // 4. Pressing Back at root / (depth 1) MUST exit the Activity rather than consuming a spurious
    //    extra root history entry.
    press_back(serial);
    let exit_deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < exit_deadline && is_app_in_foreground(serial) {
        thread::sleep(Duration::from_millis(200));
    }
    if is_app_in_foreground(serial) {
        return Err(
            "spurious root history entry intercepted Back at / instead of exiting the Activity"
                .to_owned(),
        );
    }

    Ok(())
}

fn verify_hostless_history_entries() {
    let plan = contract::compile(HISTORY_PROBE_APP)
        .expect("compile history probe")
        .encode();
    let mut session = Session::boot(
        &plan,
        1,
        Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .expect("boot history probe");
    let _ = session.take_and_acknowledge_delta();

    let entries0 = extract_entries_with(session.snapshot(), &[], None, session.back_top_visit());
    assert_eq!(entries0.len(), 1, "cold open / must emit exactly 1 entry");
    assert!(
        !predictive_back_enabled(&entries0),
        "root depth 1 must keep Predictive Back disabled"
    );

    let mut tail = Vec::new();
    encode_entries_tail(&mut tail, &entries0);
    assert_eq!(decode_entries_tail(&tail), Some(entries0));

    // Push /step1 via button press -> depth 2, Predictive Back enabled.
    let push_id = session
        .snapshot()
        .all_reading_order()
        .into_iter()
        .find(|&id| {
            session
                .snapshot()
                .item(id)
                .is_some_and(|i| i.node.flags & exact_scene::flag::PRESSABLE != 0)
        })
        .expect("push button");
    let push_gen = session.snapshot().item(push_id).unwrap().node.generation;
    let rev = session.snapshot().header.revision;
    assert!(session.press(rev, push_id, push_gen, 10));
    let _ = session.take_and_acknowledge_delta();

    let entries1 = extract_entries_with(session.snapshot(), &[], None, session.back_top_visit());
    assert_eq!(entries1.len(), 2, "push /step1 must yield depth 2");
    assert!(
        predictive_back_enabled(&entries1),
        "depth 2 must enable Predictive Back"
    );

    // Back returns to depth 1 and disables Predictive Back.
    assert!(session.back(20));
    let _ = session.take_and_acknowledge_delta();
    let entries2 = extract_entries_with(session.snapshot(), &[], None, session.back_top_visit());
    assert_eq!(entries2.len(), 1, "Back must return to depth 1");
    assert!(
        !predictive_back_enabled(&entries2),
        "returned root depth 1 must disable Predictive Back"
    );
}

#[test]
#[ignore = "builds and drives unseeded and seeded Android hybrid APKs on an attached Android emulator to verify exact history depth and refuse spurious native history entries"]
fn android_spurious_history_entries_and_seeded_regression() {
    let root = repo_root();
    verify_hostless_history_entries();

    let serial = pick_available_device();
    let stage = TempStage::new("exact-android-history-probe");
    let app_dir = stage.path().join("history-probe-app");
    fs::create_dir_all(&app_dir).expect("create probe app dir");
    fs::write(
        app_dir.join("app.json"),
        format!(
            "{{\n  \"app\": {{\n    \"id\": \"{PKG}\",\n    \"name\": \"History Probe\"\n  }}\n}}\n"
        ),
    )
    .expect("write app.json");
    fs::write(app_dir.join("app.contract"), HISTORY_PROBE_APP).expect("write app.contract");

    // 1. Build the real unseeded ARM64 release APK outside the repository tree.
    let unseeded_apk = stage.path().join("history-probe-unseeded.apk");
    let build_out = Command::new(root.join("android/hybrid/build.sh"))
        .current_dir(&root)
        .arg(&app_dir)
        .args([
            "--out",
            unseeded_apk.to_str().unwrap(),
            "--profile",
            "release",
            "--core",
        ])
        .output()
        .expect("run android/hybrid/build.sh");
    assert!(
        build_out.status.success(),
        "android/hybrid/build.sh failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr),
    );
    assert!(
        unseeded_apk.is_file(),
        "expected unseeded APK at {}",
        unseeded_apk.display()
    );

    let _installed = InstalledApk {
        serial: serial.clone(),
        pkg: PKG.to_owned(),
    };

    // 2. Drive the unseeded APK live on the emulator.
    drive_history_journey(&serial, &unseeded_apk).expect(
        "unseeded Android APK must preserve exact history depth on open, replace, and Back",
    );

    // 3. Repackage an out-of-band seeded APK whose temporary ExactActivity.kt copy appends an
    //    extra native history entry on load (`Native.open(h, "/step1", nowMs())`).
    let seeded_apk = stage.path().join("history-probe-seeded.apk");
    build_seeded_spurious_history_apk(&root, stage.path(), &unseeded_apk, &seeded_apk);

    // 4. Drive the seeded APK live on the emulator and assert the address/position check refuses it.
    let seed_err = drive_history_journey(&serial, &seeded_apk)
        .expect_err("seeded APK adding an extra native history entry on load must be refused");
    assert!(
        seed_err.contains("opening / added an extra native history entry"),
        "unexpected seeded refusal diagnostic: {seed_err}"
    );
    eprintln!("seed refused: android-spurious-history-entries :: {seed_err}");
    assert_eq!(SEED_NAME, "android-spurious-history-entries");
}

fn latest_child_dir(parent: &Path, prefix: Option<&str>) -> PathBuf {
    let mut dirs: Vec<PathBuf> = fs::read_dir(parent)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", parent.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_dir()
                && prefix.is_none_or(|pfx| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(pfx))
                })
        })
        .collect();
    dirs.sort_by(|a, b| {
        let an = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        an.len().cmp(&bn.len()).then_with(|| an.cmp(bn))
    });
    dirs.pop()
        .unwrap_or_else(|| panic!("no matching subdirectory under {}", parent.display()))
}

fn find_android_sdk() -> PathBuf {
    if let Ok(home) = std::env::var("ANDROID_HOME") {
        let p = PathBuf::from(home);
        if p.is_dir() {
            return p;
        }
    }
    let home = std::env::var("HOME").expect("HOME env");
    let mac = PathBuf::from(&home).join("Library/Android/sdk");
    if mac.is_dir() {
        return mac;
    }
    PathBuf::from(&home).join("Android/Sdk")
}

fn find_kotlin_toolchain() -> (Option<PathBuf>, PathBuf, Option<String>) {
    let home = std::env::var("HOME").expect("HOME env");
    let studio_kotlinc = PathBuf::from(
        "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc",
    );
    let local_kotlinc = PathBuf::from(&home).join(".local/kotlinc/bin/kotlinc");
    let kotlinc = std::env::var("KOTLINC")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| studio_kotlinc.is_file().then_some(studio_kotlinc))
        .or_else(|| local_kotlinc.is_file().then_some(local_kotlinc))
        .or_else(|| {
            Command::new("which")
                .arg("kotlinc")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
                .filter(|p| p.is_file())
        });

    let studio_stdlib = PathBuf::from(
        "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/lib/kotlin-stdlib.jar",
    );
    let mut stdlib = std::env::var("KOTLIN_STDLIB")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| studio_stdlib.is_file().then_some(studio_stdlib));

    if stdlib.is_none() {
        if let Some(ref k) = kotlinc {
            if let Some(kroot) = k.parent().and_then(Path::parent) {
                let candidate = kroot.join("lib/kotlin-stdlib.jar");
                if candidate.is_file() {
                    stdlib = Some(candidate);
                }
            }
        }
    }

    let gradle_cache = PathBuf::from(&home).join(".gradle/caches/modules-2/files-2.1");
    let mut compiler_cp: Option<String> = None;
    if stdlib.is_none() {
        stdlib = find_latest_jar(
            &gradle_cache.join("org.jetbrains.kotlin/kotlin-stdlib"),
            "kotlin-stdlib-",
        );
    }
    let stdlib_path = stdlib.expect("locate kotlin-stdlib.jar");
    if kotlinc.is_none() {
        let compiler_jar = find_latest_jar(
            &gradle_cache.join("org.jetbrains.kotlin/kotlin-compiler-embeddable"),
            "kotlin-compiler-embeddable-",
        )
        .expect("locate kotlinc or kotlin-compiler-embeddable jar");
        let mut parts = vec![
            compiler_jar.to_string_lossy().into_owned(),
            stdlib_path.to_string_lossy().into_owned(),
        ];
        for (sub, pfx) in [
            (
                "org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm",
                "kotlinx-coroutines-core-jvm-",
            ),
            (
                "org.jetbrains.kotlin/kotlin-script-runtime",
                "kotlin-script-runtime-",
            ),
            ("org.jetbrains.kotlin/kotlin-reflect", "kotlin-reflect-"),
            ("org.jetbrains/annotations", "annotations-"),
        ] {
            if let Some(jar) = find_latest_jar(&gradle_cache.join(sub), pfx) {
                parts.push(jar.to_string_lossy().into_owned());
            }
        }
        compiler_cp = Some(parts.join(":"));
    }
    (kotlinc, stdlib_path, compiler_cp)
}

fn find_latest_jar(dir: &Path, prefix: &str) -> Option<PathBuf> {
    let mut found = Vec::new();
    collect_jars(dir, prefix, &mut found);
    found.sort();
    found.pop()
}

fn collect_jars(dir: &Path, prefix: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_jars(&p, prefix, out);
        } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.starts_with(prefix)
                && name.ends_with(".jar")
                && !name.ends_with("-sources.jar")
                && !name.ends_with("-javadoc.jar")
            {
                out.push(p);
            }
        }
    }
}

fn build_seeded_spurious_history_apk(
    root: &Path,
    stage: &Path,
    unseeded_apk: &Path,
    out_apk: &Path,
) {
    let sdk = find_android_sdk();
    let build_tools = latest_child_dir(&sdk.join("build-tools"), None);
    let platform = latest_child_dir(&sdk.join("platforms"), Some("android-"));
    let android_jar = platform.join("android.jar");
    let (kotlinc, kotlin_stdlib, compiler_cp) = find_kotlin_toolchain();

    let seed_work = stage.join("seed-work");
    let seed_classes = seed_work.join("classes");
    let seed_dex = seed_work.join("dex");
    fs::create_dir_all(&seed_classes).expect("mkdir seed classes");
    fs::create_dir_all(&seed_dex).expect("mkdir seed dex");

    // Mutate only a temporary out-of-band copy of ExactActivity.kt to push an unearned history
    // entry immediately after initial session creation.
    let java_dir = root.join("android/hybrid/app/src/main/java/exact/android");
    let orig_activity =
        fs::read_to_string(java_dir.join("ExactActivity.kt")).expect("read ExactActivity.kt");
    let seeded_activity = orig_activity.replace(
        "sessionHandle = h\n                drainOwner()",
        "sessionHandle = h\n                Native.open(h, \"/step1\", nowMs())\n                drainOwner()",
    );
    assert_ne!(
        orig_activity, seeded_activity,
        "out-of-band seed must mutate ExactActivity.kt initial open path"
    );
    let seeded_kt = seed_work.join("ExactActivity.kt");
    fs::write(&seeded_kt, seeded_activity).expect("write seeded ExactActivity.kt");

    let mut kt_sources: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(&java_dir).expect("read exact/android dir") {
        let p = entry.expect("dir entry").path();
        if p.extension().and_then(|e| e.to_str()) != Some("kt") {
            continue;
        }
        let base = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if matches!(base, "ExactActivity.kt" | "Tier2Shaper.kt") {
            continue;
        }
        kt_sources.push(p);
    }
    kt_sources.push(seeded_kt);

    let compile_cp = format!(
        "{}:{}:{}",
        android_jar.display(),
        kotlin_stdlib.display(),
        seed_classes.display()
    );
    let mut kcmd = if let Some(cp) = compiler_cp {
        let mut c = Command::new("java");
        c.args([
            "-cp",
            &cp,
            "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
            "-jvm-target",
            "17",
            "-no-stdlib",
            "-no-reflect",
            "-classpath",
            &compile_cp,
            "-d",
            seed_classes.to_str().unwrap(),
        ]);
        c
    } else {
        let mut c = Command::new(kotlinc.expect("kotlinc"));
        c.args([
            "-jvm-target",
            "17",
            "-no-reflect",
            "-classpath",
            &compile_cp,
            "-d",
            seed_classes.to_str().unwrap(),
        ]);
        c
    };
    for src in &kt_sources {
        kcmd.arg(src);
    }
    let kout = kcmd.output().expect("compile seeded Kotlin");
    assert!(
        kout.status.success(),
        "seeded Kotlin compile failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&kout.stdout),
        String::from_utf8_lossy(&kout.stderr)
    );

    let classes_jar = seed_work.join("seeded-classes.jar");
    let zjar = Command::new("zip")
        .current_dir(&seed_classes)
        .args(["-q", "-r", classes_jar.to_str().unwrap(), "."])
        .output()
        .expect("zip seeded classes");
    assert!(zjar.status.success(), "zip seeded classes failed");

    let d8_out = Command::new(build_tools.join("d8"))
        .args([
            "--release",
            "--min-api",
            "29",
            "--lib",
            android_jar.to_str().unwrap(),
            "--output",
            seed_dex.to_str().unwrap(),
            classes_jar.to_str().unwrap(),
            kotlin_stdlib.to_str().unwrap(),
        ])
        .output()
        .expect("run d8 on seeded classes");
    assert!(
        d8_out.status.success(),
        "d8 failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&d8_out.stdout),
        String::from_utf8_lossy(&d8_out.stderr)
    );

    let unsigned = seed_work.join("unsigned.apk");
    fs::copy(unseeded_apk, &unsigned).expect("copy unseeded APK");
    let _ = Command::new("zip")
        .args(["-q", "-d", unsigned.to_str().unwrap(), "classes*.dex"])
        .output();
    let dex_files: Vec<String> = fs::read_dir(&seed_dex)
        .expect("read seed dex dir")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.starts_with("classes") && name.ends_with(".dex")).then_some(name)
        })
        .collect();
    assert!(!dex_files.is_empty(), "d8 produced no classes*.dex");
    let mut zadd = Command::new("zip");
    zadd.current_dir(&seed_dex)
        .args(["-q", "-0", "-u", unsigned.to_str().unwrap()]);
    for d in &dex_files {
        zadd.arg(d);
    }
    let zadd_out = zadd.output().expect("update APK with seeded dex");
    assert!(zadd_out.status.success(), "zip -u seeded dex failed");

    let aligned = seed_work.join("aligned.apk");
    let align_out = Command::new(build_tools.join("zipalign"))
        .args([
            "-f",
            "-P",
            "16",
            "4",
            unsigned.to_str().unwrap(),
            aligned.to_str().unwrap(),
        ])
        .output()
        .expect("zipalign seeded APK");
    assert!(align_out.status.success(), "zipalign seeded APK failed");

    let keystore = root.join("target/android/debug.keystore");
    let sign_out = Command::new(build_tools.join("apksigner"))
        .args([
            "sign",
            "--v1-signing-enabled",
            "false",
            "--ks",
            keystore.to_str().unwrap(),
            "--ks-pass",
            "pass:android",
            "--ks-key-alias",
            "exact",
            "--key-pass",
            "pass:android",
            "--out",
            out_apk.to_str().unwrap(),
            aligned.to_str().unwrap(),
        ])
        .output()
        .expect("apksigner seeded APK");
    assert!(
        sign_out.status.success(),
        "apksigner seeded APK failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&sign_out.stdout),
        String::from_utf8_lossy(&sign_out.stderr)
    );
}
