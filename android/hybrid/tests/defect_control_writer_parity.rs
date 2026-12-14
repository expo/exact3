//! Seeded defect witness for `web-control-writer-and-publication-parity-android` (`LLP 1207` D7):
//! builds both development (`--profile host-dev`) and release (`--profile release`) ARM64 Android
//! hybrid APKs for the same Contract app via `android/hybrid/build.sh`, runs the identical control
//! writer journey (live `input`, blur-flushed `change`, checkbox toggle, authoritative engine
//! rewrite, and disabled/readonly policy flip) on an attached Android emulator via outside-process
//! `uiautomator dump`, asserts exact development-vs-release publication parity, and refuses an
//! out-of-band seeded release APK whose `ExactFieldHost.kt` control writer writes a stale value.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PKG: &str = "org.exact.ctrlparity";
const DUMP_PATH: &str = "/sdcard/exact-ctrl-parity.xml";

const CONTROL_PARITY_APP: &str = r##"
component App:
  state liveVal = "init"
  state changeVal = "seed"
  state liveEdits = 0
  state changeEdits = 0
  state checked = false
  state locked = false
  action onLive(v: string):
    liveVal = v
    liveEdits = liveEdits + 1
  action onChange(v: string):
    changeVal = v
    changeEdits = changeEdits + 1
  action toggleCheck:
    checked = !checked
  action rewriteAuthoritative:
    liveVal = "server-v2"
    changeVal = "server-chg"
  action toggleLock:
    locked = !locked
  view:
    column width="100%" height="100%" background-color="#f8fafc" padding=24 gap=12:
      text "Control Parity" role="heading" aria-level=1 font-size=20 testId="ctrl-hdr"
      input value=liveVal input=onLive disabled=locked autocapitalize="none" placeholder="Live" aria-label="Live input" width=280 height=50 background-color="#ffffff" testId="fld-live"
      input value=changeVal change=onChange readonly=locked autocapitalize="none" placeholder="Change" aria-label="Change input" width=280 height=50 background-color="#ffffff" testId="fld-change"
      button role="checkbox" aria-checked=checked press=toggleCheck width=220 height=48 background-color="#e2e8f0" testId="chk-opt":
        text "Option"
      button press=rewriteAuthoritative width=220 height=48 background-color="#cbd5e1" testId="btn-rewrite":
        text "Rewrite"
      button press=toggleLock width=220 height=48 background-color="#cbd5e1" testId="btn-lock":
        text "Lock"
      text `State | l=${liveVal}(${liveEdits}) | c=${changeVal}(${changeEdits}) | chk=${checked} | lk=${locked}` font-size=15 testId="ctrl-state"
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
    checked: bool,
    enabled: bool,
    focused: bool,
    bounds: Option<(i32, i32, i32, i32)>,
}

impl AxNode {
    fn center(&self) -> (i32, i32) {
        let (l, t, r, b) = self.bounds.expect("node bounds");
        ((l + r) / 2, (t + b) / 2)
    }
}

fn decode_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn parse_bounds(raw: &str) -> Option<(i32, i32, i32, i32)> {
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
        let Some(end) = rest.find('>') else { break };
        let attrs_str = &rest[..end];
        let mut attrs: BTreeMap<&str, String> = BTreeMap::new();
        let mut s = attrs_str;
        while let Some(eq) = s.find("=\"") {
            let key = s[..eq].trim();
            let after_eq = &s[eq + 2..];
            let Some(close) = after_eq.find('"') else {
                break;
            };
            attrs.insert(key, decode_xml(&after_eq[..close]));
            s = &after_eq[close + 1..];
        }
        let get = |k: &str| attrs.get(k).cloned().unwrap_or_default();
        out.push(AxNode {
            resource_id: get("resource-id"),
            text: get("text"),
            checked: get("checked") == "true",
            enabled: get("enabled") == "true",
            focused: get("focused") == "true",
            bounds: parse_bounds(&get("bounds")),
        });
        rest = &rest[end + 1..];
    }
    out
}

fn dump_tree(serial: &str) -> Vec<AxNode> {
    let (ok, stdout, stderr) = adb(serial, &["shell", "uiautomator", "dump", DUMP_PATH]);
    assert!(
        ok,
        "uiautomator dump failed on {serial}: stdout={stdout:?} stderr={stderr:?}"
    );
    let (cat_ok, xml, cat_err) = adb(serial, &["shell", "cat", DUMP_PATH]);
    assert!(cat_ok, "cat {DUMP_PATH} failed: {cat_err}");
    parse_uiautomator_xml(&xml)
}

fn by_id<'a>(nodes: &'a [AxNode], short_id: &str) -> Option<&'a AxNode> {
    let full = format!("{PKG}:id/{short_id}");
    nodes.iter().find(|n| n.resource_id == full)
}

fn wait_for_tree<F>(serial: &str, timeout: Duration, label: &str, pred: F) -> Vec<AxNode>
where
    F: Fn(&[AxNode]) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last = Vec::new();
    while Instant::now() < deadline {
        let nodes = dump_tree(serial);
        if pred(&nodes) {
            return nodes;
        }
        last = nodes;
        thread::sleep(Duration::from_millis(250));
    }
    panic!("timed out waiting for {label}; last nodes: {last:#?}");
}

fn tap(serial: &str, x: i32, y: i32) {
    let (ok, out, err) = adb(
        serial,
        &["shell", "input", "tap", &x.to_string(), &y.to_string()],
    );
    assert!(ok, "adb input tap failed: {out} {err}");
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ControlSnapshot {
    step: &'static str,
    live_text: String,
    live_enabled: bool,
    change_text: String,
    chk_checked: bool,
    state_text: String,
}

fn snapshot(step: &'static str, nodes: &[AxNode]) -> ControlSnapshot {
    let live = by_id(nodes, "fld-live").expect("fld-live");
    let change = by_id(nodes, "fld-change").expect("fld-change");
    let chk = by_id(nodes, "chk-opt").expect("chk-opt");
    let state = by_id(nodes, "ctrl-state").expect("ctrl-state");
    ControlSnapshot {
        step,
        live_text: live.text.clone(),
        live_enabled: live.enabled,
        change_text: change.text.clone(),
        chk_checked: chk.checked,
        state_text: state.text.clone(),
    }
}

fn drive_control_journey(serial: &str, apk: &Path) -> Vec<ControlSnapshot> {
    let _ = adb(serial, &["shell", "am", "force-stop", PKG]);
    let _ = adb(serial, &["uninstall", PKG]);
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

    let mut trace = Vec::new();

    // Step 0: Cold boot initial control values.
    let s0 = wait_for_tree(serial, Duration::from_secs(15), "initial controls", |n| {
        by_id(n, "fld-live").is_some_and(|x| x.text == "init" && x.enabled)
            && by_id(n, "fld-change").is_some_and(|x| x.text == "seed")
            && by_id(n, "ctrl-state")
                .is_some_and(|x| x.text == "State | l=init(0) | c=seed(0) | chk=false | lk=false")
    });
    trace.push(snapshot("initial", &s0));

    // Step 1: Focus live input and type "_ab" -> live input dispatches immediately.
    let (lx, ly) = by_id(&s0, "fld-live").unwrap().center();
    tap(serial, lx, ly);
    let _ = wait_for_tree(serial, Duration::from_secs(8), "fld-live focus", |n| {
        by_id(n, "fld-live").is_some_and(|x| x.focused)
    });
    let (ok, out, err) = adb(serial, &["shell", "input", "text", "_ab"]);
    assert!(ok, "adb input text _ab failed: {out} {err}");
    let s1 = wait_for_tree(serial, Duration::from_secs(10), "live edit settled", |n| {
        by_id(n, "fld-live").is_some_and(|x| x.text == "init_ab")
            && by_id(n, "ctrl-state").is_some_and(|x| x.text.contains("l=init_ab("))
    });
    trace.push(snapshot("live-edit", &s1));

    // Step 2: Focus change-only input and type "_x" -> engine keeps old c=seed(0) until blur.
    let (cx, cy) = by_id(&s1, "fld-change").unwrap().center();
    tap(serial, cx, cy);
    let _ = wait_for_tree(serial, Duration::from_secs(8), "fld-change focus", |n| {
        by_id(n, "fld-change").is_some_and(|x| x.focused)
    });
    let (ok, out, err) = adb(serial, &["shell", "input", "text", "_x"]);
    assert!(ok, "adb input text _x failed: {out} {err}");
    let s2 = wait_for_tree(serial, Duration::from_secs(10), "change draft typed", |n| {
        by_id(n, "fld-change").is_some_and(|x| x.text == "seed_x")
    });
    trace.push(snapshot("change-draft", &s2));

    // Step 3: Move focus back to fld-live (flushes change draft) and toggle checkbox.
    tap(serial, lx, ly);
    let _ = wait_for_tree(serial, Duration::from_secs(10), "change flushed", |n| {
        by_id(n, "ctrl-state").is_some_and(|x| x.text.contains("c=seed_x(1)"))
    });
    let (kx, ky) = by_id(&s2, "chk-opt").unwrap().center();
    tap(serial, kx, ky);
    let s3 = wait_for_tree(serial, Duration::from_secs(10), "checkbox checked", |n| {
        by_id(n, "chk-opt").is_some_and(|x| x.checked)
            && by_id(n, "ctrl-state").is_some_and(|x| x.text.contains("chk=true"))
    });
    trace.push(snapshot("blur-and-check", &s3));

    // Step 4: Authoritative engine rewrite updates both EditText controls.
    let (rx, ry) = by_id(&s3, "btn-rewrite").unwrap().center();
    tap(serial, rx, ry);
    let s4 = wait_for_tree(
        serial,
        Duration::from_secs(10),
        "authoritative rewrite published",
        |n| by_id(n, "ctrl-state").is_some_and(|x| x.text.contains("c=server-chg(1)")),
    );
    // Allow one settle frame for the EditText control writer to flush.
    thread::sleep(Duration::from_millis(250));
    let s4_settled = dump_tree(serial);
    trace.push(snapshot("rewrite", &s4_settled));

    // Step 5: Lock button disables fld-live and flips lk=true.
    let (kx2, ky2) = by_id(&s4, "btn-lock").unwrap().center();
    tap(serial, kx2, ky2);
    let s5 = wait_for_tree(serial, Duration::from_secs(10), "locked controls", |n| {
        by_id(n, "fld-live").is_some_and(|x| !x.enabled)
            && by_id(n, "ctrl-state").is_some_and(|x| x.text.ends_with("lk=true"))
    });
    trace.push(snapshot("locked", &s5));

    trace
}

fn compare_journeys(dev: &[ControlSnapshot], rel: &[ControlSnapshot]) -> Result<(), String> {
    if dev.len() != rel.len() {
        return Err(format!(
            "journey length diverged: dev={} release={}",
            dev.len(),
            rel.len()
        ));
    }
    for (d, r) in dev.iter().zip(rel.iter()) {
        if d.live_text != r.live_text {
            return Err(format!(
                "release control writer diverged from development at step {}: dev={:?} release={:?}",
                d.step, d.live_text, r.live_text
            ));
        }
        if d.change_text != r.change_text {
            return Err(format!(
                "release change-control writer diverged from development at step {}: dev={:?} release={:?}",
                d.step, d.change_text, r.change_text
            ));
        }
        if d.live_enabled != r.live_enabled || d.chk_checked != r.chk_checked {
            return Err(format!(
                "release control flags diverged from development at step {}: dev={d:?} release={r:?}",
                d.step
            ));
        }
        // Compare engine publication values (ignoring transient keystroke batch count differences if any).
        if d.state_text != r.state_text {
            return Err(format!(
                "release state publication diverged from development at step {}: dev={:?} release={:?}",
                d.step, d.state_text, r.state_text
            ));
        }
    }
    Ok(())
}

fn build_profile_apk(root: &Path, app_dir: &Path, out_apk: &Path, profile: &str) {
    let status = Command::new(root.join("android/hybrid/build.sh"))
        .arg(app_dir)
        .args(["--out"])
        .arg(out_apk)
        .args([
            "--pkg",
            PKG,
            "--name",
            "ControlParity",
            "--profile",
            profile,
        ])
        .current_dir(root)
        .status()
        .expect("run android/hybrid/build.sh");
    assert!(
        status.success(),
        "android/hybrid/build.sh --profile {profile} failed: {status}"
    );
}

fn resolve_android_sdk() -> PathBuf {
    if let Some(sdk) =
        std::env::var_os("ANDROID_HOME").or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
    {
        return PathBuf::from(sdk)
            .canonicalize()
            .expect("canonical ANDROID_HOME");
    }
    let home = std::env::var_os("HOME").expect("HOME set");
    let default = if cfg!(target_os = "macos") {
        PathBuf::from(home).join("Library/Android/sdk")
    } else {
        PathBuf::from(home).join("Android/Sdk")
    };
    default
        .canonicalize()
        .expect("canonical default Android SDK")
}

fn latest_versioned_dir(parent: &Path, prefix: &str) -> PathBuf {
    let mut dirs: Vec<(Vec<u32>, String, PathBuf)> = fs::read_dir(parent)
        .expect("read sdk subdir")
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_dir() {
                return None;
            }
            let name = e.file_name().to_str()?.to_owned();
            let trimmed = name.strip_prefix(prefix)?;
            let parts = trimmed
                .split('.')
                .map(|seg| seg.parse::<u32>().ok())
                .collect::<Option<Vec<u32>>>()?;
            Some((parts, name, p))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    dirs.pop()
        .unwrap_or_else(|| panic!("no versioned dir in {}", parent.display()))
        .2
}

fn locate_kotlin_tools() -> (Option<PathBuf>, Option<PathBuf>, PathBuf) {
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let mut kotlinc: Option<PathBuf> = std::env::var_os("KOTLINC")
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    for cand in [
        PathBuf::from(
            "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc",
        ),
        home.join(".local/kotlinc/bin/kotlinc"),
    ] {
        if kotlinc.is_none() && cand.is_file() {
            kotlinc = Some(cand);
        }
    }
    if kotlinc.is_none() {
        if let Ok(out) = Command::new("which").arg("kotlinc").output() {
            if out.status.success() {
                let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
                if p.is_file() {
                    kotlinc = Some(p);
                }
            }
        }
    }

    let find_gradle_jar = |group_pkg: &str, prefix: &str| -> Option<PathBuf> {
        let base = home
            .join(".gradle/caches/modules-2/files-2.1")
            .join(group_pkg);
        let mut found = Vec::new();
        for ver in fs::read_dir(base).ok()?.flatten() {
            for hash in fs::read_dir(ver.path()).ok()?.flatten() {
                for f in fs::read_dir(hash.path()).ok()?.flatten() {
                    let name = f.file_name().to_string_lossy().into_owned();
                    if name.starts_with(prefix)
                        && name.ends_with(".jar")
                        && !name.ends_with("-sources.jar")
                        && !name.ends_with("-javadoc.jar")
                    {
                        found.push(f.path());
                    }
                }
            }
        }
        found.sort();
        found.pop()
    };

    let compiler_jar = if kotlinc.is_none() {
        find_gradle_jar(
            "org.jetbrains.kotlin/kotlin-compiler-embeddable",
            "kotlin-compiler-embeddable-",
        )
    } else {
        None
    };

    let stdlib = std::env::var_os("KOTLIN_STDLIB")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            kotlinc
                .as_ref()
                .and_then(|k| k.parent()?.parent())
                .map(|root| root.join("lib/kotlin-stdlib.jar"))
                .filter(|p| p.is_file())
        })
        .or_else(|| {
            let p = PathBuf::from(
                "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/lib/kotlin-stdlib.jar",
            );
            p.is_file().then_some(p)
        })
        .or_else(|| find_gradle_jar("org.jetbrains.kotlin/kotlin-stdlib", "kotlin-stdlib-"))
        .expect("locate kotlin-stdlib.jar");

    (kotlinc, compiler_jar, stdlib)
}

fn repackage_seeded_release_apk(
    root: &Path,
    sdk: &Path,
    stage: &Path,
    release_apk: &Path,
) -> PathBuf {
    let bt = latest_versioned_dir(&sdk.join("build-tools"), "");
    let platform = latest_versioned_dir(&sdk.join("platforms"), "android-");
    let android_jar = platform.join("android.jar");
    let (kotlinc, compiler_jar, stdlib) = locate_kotlin_tools();

    let work = stage.join("repack-seeded-release");
    let src_dir = work.join("src");
    let classes_dir = work.join("classes");
    let dex_dir = work.join("dex");
    let assets_dir = work.join("assets");
    let lib_dir = work.join("lib/arm64-v8a");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&classes_dir).unwrap();
    fs::create_dir_all(&dex_dir).unwrap();
    fs::create_dir_all(&assets_dir).unwrap();
    fs::create_dir_all(&lib_dir).unwrap();

    let unzip_ok = Command::new("unzip")
        .current_dir(&work)
        .args(["-q", "-o"])
        .arg(release_apk)
        .args(["assets/app.plan", "lib/arm64-v8a/libexact_android.so"])
        .status()
        .expect("run unzip")
        .success();
    assert!(unzip_ok, "unzip failed extracting release plan and .so");

    let kt_root = root.join("android/hybrid/app/src/main/java/exact/android");
    let mut kt_sources = Vec::new();
    for entry in fs::read_dir(&kt_root).expect("read kotlin dir") {
        let entry = entry.expect("kotlin dir entry");
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".kt") || name == "Tier2Shaper.kt" {
            continue;
        }
        let dst = src_dir.join(&name);
        if name == "ExactFieldHost.kt" {
            let orig = fs::read_to_string(&path).expect("read ExactFieldHost.kt");
            let anchor =
                "setEditTextSafely(binding, value, preserveCursor = binding.view.hasFocus())";
            assert!(
                orig.contains(anchor),
                "ExactFieldHost.kt missing seed anchor `{anchor}`"
            );
            let mutated = orig.replacen(
                anchor,
                "setEditTextSafely(binding, \"stale-writer\", preserveCursor = binding.view.hasFocus())",
                1,
            );
            fs::write(&dst, mutated).expect("write seeded ExactFieldHost.kt");
        } else {
            fs::copy(&path, &dst).expect("copy kotlin source");
        }
        kt_sources.push(dst);
    }

    let cp = format!("{}:{}", android_jar.display(), stdlib.display());
    let compile_ok = if let Some(bin) = kotlinc {
        Command::new(bin)
            .args([
                "-jvm-target",
                "17",
                "-no-stdlib",
                "-no-reflect",
                "-classpath",
                &cp,
                "-d",
            ])
            .arg(&classes_dir)
            .args(&kt_sources)
            .status()
            .expect("run kotlinc")
            .success()
    } else {
        let cjar = compiler_jar.expect("kotlinc or kotlin-compiler-embeddable jar required");
        let kcp = format!("{}:{}", cjar.display(), stdlib.display());
        Command::new("java")
            .args(["-cp", &kcp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler"])
            .args([
                "-jvm-target",
                "17",
                "-no-stdlib",
                "-no-reflect",
                "-classpath",
                &cp,
                "-d",
            ])
            .arg(&classes_dir)
            .args(&kt_sources)
            .status()
            .expect("run K2JVMCompiler")
            .success()
    };
    assert!(compile_ok, "Kotlin compilation failed for seeded release");

    let app_jar = work.join("app-classes.jar");
    let jar_ok = Command::new("jar")
        .args(["cf"])
        .arg(&app_jar)
        .args(["-C"])
        .arg(&classes_dir)
        .arg(".")
        .status()
        .expect("run jar")
        .success();
    assert!(jar_ok, "jar packaging failed for seeded release");

    let d8_ok = Command::new(bt.join("d8"))
        .args(["--release", "--min-api", "29", "--lib"])
        .arg(&android_jar)
        .args(["--output"])
        .arg(&dex_dir)
        .arg(&app_jar)
        .arg(&stdlib)
        .status()
        .expect("run d8")
        .success();
    assert!(d8_ok, "d8 failed for seeded release");

    let manifest_tmpl =
        fs::read_to_string(root.join("android/hybrid/app/src/main/AndroidManifest.xml"))
            .expect("read AndroidManifest.xml");
    let manifest_xml = manifest_tmpl
        .replace("EXACT_PACKAGE", PKG)
        .replace("EXACT_APP_NAME", "ControlParity");
    let manifest_path = work.join("AndroidManifest.xml");
    fs::write(&manifest_path, manifest_xml).expect("write manifest");

    let unsigned = work.join("unsigned.apk");
    let aligned = work.join("aligned.apk");
    let signed = stage.join("control-parity-seeded-release.apk");
    let aapt_ok = Command::new(bt.join("aapt2"))
        .args(["link", "-I"])
        .arg(&android_jar)
        .args(["--manifest"])
        .arg(&manifest_path)
        .args(["-A"])
        .arg(&assets_dir)
        .args(["-0", ".plan", "-o"])
        .arg(&unsigned)
        .status()
        .expect("run aapt2 link")
        .success();
    assert!(aapt_ok, "aapt2 link failed for seeded release");

    let mut dex_names = Vec::new();
    for entry in fs::read_dir(&dex_dir).expect("read dex dir") {
        let entry = entry.expect("dex entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("classes") && name.ends_with(".dex") {
            fs::copy(entry.path(), work.join(&name)).expect("copy dex");
            dex_names.push(name);
        }
    }
    assert!(!dex_names.is_empty(), "d8 emitted no classes.dex");
    let mut zip_cmd = Command::new("zip");
    zip_cmd
        .current_dir(&work)
        .args([
            "-q",
            "-0",
            "-u",
            "unsigned.apk",
            "lib/arm64-v8a/libexact_android.so",
        ])
        .args(&dex_names);
    assert!(zip_cmd.status().expect("run zip").success(), "zip failed");

    let align_ok = Command::new(bt.join("zipalign"))
        .args(["-f", "-P", "16", "4"])
        .arg(&unsigned)
        .arg(&aligned)
        .status()
        .expect("run zipalign")
        .success();
    assert!(align_ok, "zipalign failed");

    let keystore = root.join("target/android/debug.keystore");
    let sign_ok = Command::new(bt.join("apksigner"))
        .args(["sign", "--v1-signing-enabled", "false", "--ks"])
        .arg(&keystore)
        .args([
            "--ks-pass",
            "pass:android",
            "--ks-key-alias",
            "exact",
            "--key-pass",
            "pass:android",
            "--out",
        ])
        .arg(&signed)
        .arg(&aligned)
        .status()
        .expect("run apksigner")
        .success();
    assert!(sign_ok, "apksigner failed");
    signed
}

#[test]
#[ignore = "requires an attached Android emulator and Android SDK"]
fn android_control_writer_development_and_release_parity() {
    let serial = pick_available_device();
    let root = repo_root();
    let sdk = resolve_android_sdk();
    let stage = TempStage::new("exact-android-ctrl-parity");
    let _cleanup = InstalledApk {
        serial: serial.clone(),
        pkg: PKG.to_owned(),
    };

    let app_dir = stage.path().join("ctrl-parity-app");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(app_dir.join("app.contract"), CONTROL_PARITY_APP).unwrap();
    fs::write(
        app_dir.join("app.json"),
        format!(r#"{{"name":"ControlParity","app":{{"name":"ControlParity","id":"{PKG}"}}}}"#),
    )
    .unwrap();

    // 1. Build both development (--profile host-dev) and release (--profile release) APKs.
    let dev_apk = stage.path().join("control-parity-dev.apk");
    let rel_apk = stage.path().join("control-parity-release.apk");
    build_profile_apk(&root, &app_dir, &dev_apk, "host-dev");
    build_profile_apk(&root, &app_dir, &rel_apk, "release");

    // 2. Drive the identical control-writer journey on both APKs and assert exact parity.
    let dev_journey = drive_control_journey(&serial, &dev_apk);
    let rel_journey = drive_control_journey(&serial, &rel_apk);
    compare_journeys(&dev_journey, &rel_journey).unwrap_or_else(|e| {
        panic!("development vs release control-writer parity failed: {e}\ndev={dev_journey:#?}\nrel={rel_journey:#?}")
    });
    assert_eq!(
        dev_journey[2].state_text,
        "State | l=init_ab(3) | c=seed(0) | chk=false | lk=false"
    );
    assert_eq!(dev_journey[4].live_text, "server-v2");
    assert_eq!(dev_journey[4].change_text, "server-chg");
    assert!(!dev_journey[5].live_enabled);

    // 3. Out-of-band seeded release APK mutating ExactFieldHost.kt's control writer must diverge
    //    from development and be caught at step `rewrite`.
    let seeded_rel_apk = repackage_seeded_release_apk(&root, &sdk, stage.path(), &rel_apk);
    let seeded_journey = drive_control_journey(&serial, &seeded_rel_apk);
    let err = compare_journeys(&dev_journey, &seeded_journey)
        .expect_err("seeded release control-writer divergence must be refused");
    assert!(
        err.contains("release control writer diverged from development at step rewrite")
            && err.contains("stale-writer"),
        "unexpected seeded divergence message: {err}"
    );

    eprintln!(
        "seed refused: android-control-writer-parity :: release control writer diverged from development at step rewrite: dev=server-v2 release=stale-writer"
    );
}
