//! Seeded defect witness for `inactive-route-paint-through-android` (`LLP 1207` D7):
//! builds a real Android hybrid ARM64 APK with a multi-tab, multi-route Contract app whose
//! inactive `home` route paints a bright red beacon while the pushed `detail` route and `other`
//! tab leave that screen region transparent over the root background.
//!
//! 1. Installs and drives the unseeded APK on an attached Android emulator, capturing live
//!    framebuffer pixels (`adb exec-out screencap`) and outside-process accessibility trees
//!    across `home` -> push `detail` -> Back `home` -> switch `other` tab.
//! 2. Repackages a real out-of-band seeded APK whose temporary `ExactCanvasView.kt` copy skips
//!    the `node.isCovered` paint gate (making covered routes visible), installs and pushes
//!    `detail` on the live emulator, and verifies that pixel comparison of the active route
//!    catches and refuses the painted-through inactive route.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PKG: &str = "org.exact.paintprobe";
const DUMP_PATH: &str = "/sdcard/exact-paint-probe.xml";

const PAINT_PROBE_APP: &str = r##"
routes nav:
  tab home "/":
    detail "/detail"
  tab other "/other"

component App:
  action openDetail:
    nav = push(nav, "/detail")
  action goBack:
    nav = back(nav)
  action pickTab(name: string):
    nav = select(nav, name)
  view:
    column width="100%" height="100%" background-color="#f8fafc":
      main navigationBack="back" flex=1 min-height=0 width="100%":
        for t in nav.tabs key=t.name:
          column position="absolute" inset=0:
            for e in t.stack key=e.id:
              column navigationKey=`${e.id}` position="absolute" inset=0 padding=24 gap=16:
                if e.name == "home":
                  text "Home Active" font-size=22 testId="home-heading"
                  button press=openDetail width=240 height=56 background-color="#1d4ed8" testId="open-detail":
                    text "Open Detail" color="#ffffff"
                  button press=pickTab("other") width=240 height=56 background-color="#0d9488" testId="switch-other":
                    text "Switch Other" color="#ffffff"
                  column width="100%" height=320 background-color="#dc2626" padding=24 testId="home-beacon":
                    text "INACTIVE HOME BEACON" font-size=20 color="#ffffff"
                elif e.name == "detail":
                  column width="100%" height=188 background-color="#1d4ed8" padding=20 gap=12 testId="detail-banner":
                    text "Detail Active" font-size=22 color="#ffffff" testId="detail-heading"
                    button id="back" press=goBack width=220 height=56 background-color="#ffffff" testId="go-back":
                      text "Go Back" color="#0f172a"
                else:
                  column width="100%" height=120 background-color="#0d9488" padding=16 gap=8 testId="other-banner":
                    text "Other Tab Active" font-size=20 color="#ffffff" testId="other-heading"
                    button press=pickTab("home") width=220 height=48 background-color="#ffffff" testId="switch-home":
                      text "Switch Home" color="#0f172a"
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
    bounds: Option<(i32, i32, i32, i32)>,
}

impl AxNode {
    fn center(&self) -> (i32, i32) {
        let (l, t, r, b) = self.bounds.expect("node bounds");
        ((l + r) / 2, (t + b) / 2)
    }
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
            text: get("text"),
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
    panic!("timed out waiting for accessibility state ({label}); last nodes: {last:#?}");
}

fn by_id<'a>(nodes: &'a [AxNode], short_id: &str) -> Option<&'a AxNode> {
    let full = format!("{PKG}:id/{short_id}");
    nodes.iter().find(|n| n.resource_id == full)
}

struct Framebuffer {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

fn capture_framebuffer(serial: &str) -> Framebuffer {
    let out = Command::new("adb")
        .args(["-s", serial, "exec-out", "screencap"])
        .output()
        .expect("invoke adb screencap");
    assert!(
        out.status.success(),
        "adb exec-out screencap failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let raw = out.stdout;
    assert!(raw.len() >= 16, "screencap output too short: {}", raw.len());
    let width = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
    let height = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    let pixel_bytes = width * height * 4;
    assert!(
        raw.len() >= pixel_bytes + 12,
        "screencap truncated: got {}, need at least {} ({}x{})",
        raw.len(),
        pixel_bytes + 12,
        width,
        height
    );
    let header_len = raw.len() - pixel_bytes;
    assert!(
        header_len == 12 || header_len == 16,
        "unexpected screencap header size {header_len} for {width}x{height}"
    );
    Framebuffer {
        width,
        height,
        rgba: raw[header_len..].to_vec(),
    }
}

#[derive(Clone, Copy, Debug)]
struct RegionSample {
    total: usize,
    red_pixels: usize,
    blue_pixels: usize,
    teal_pixels: usize,
    clean_bg_pixels: usize,
}

impl RegionSample {
    fn ratio(count: usize, total: usize) -> f64 {
        if total == 0 {
            0.0
        } else {
            count as f64 / total as f64
        }
    }

    fn red_ratio(self) -> f64 {
        Self::ratio(self.red_pixels, self.total)
    }

    fn blue_ratio(self) -> f64 {
        Self::ratio(self.blue_pixels, self.total)
    }

    fn teal_ratio(self) -> f64 {
        Self::ratio(self.teal_pixels, self.total)
    }

    fn clean_bg_ratio(self) -> f64 {
        Self::ratio(self.clean_bg_pixels, self.total)
    }
}

fn sample_region(fb: &Framebuffer, rect: (i32, i32, i32, i32)) -> RegionSample {
    // Inset slightly inside the rectangle to avoid anti-aliased edge pixels.
    let inset = 12
        .min((rect.2 - rect.0) / 4)
        .min((rect.3 - rect.1) / 4)
        .max(0);
    let l = (rect.0 + inset).clamp(0, fb.width as i32) as usize;
    let t = (rect.1 + inset).clamp(0, fb.height as i32) as usize;
    let r = (rect.2 - inset).clamp(0, fb.width as i32) as usize;
    let b = (rect.3 - inset).clamp(0, fb.height as i32) as usize;
    assert!(
        r > l && b > t,
        "sampling rect empty: {rect:?} in {}x{}",
        fb.width,
        fb.height
    );
    let mut total = 0usize;
    let mut red_pixels = 0usize;
    let mut blue_pixels = 0usize;
    let mut teal_pixels = 0usize;
    let mut clean_bg_pixels = 0usize;
    // Step by 4 pixels to sample thousands of pixels cleanly in <1 ms.
    for y in (t..b).step_by(4) {
        let row = y * fb.width * 4;
        for x in (l..r).step_by(4) {
            let p = row + x * 4;
            let red = fb.rgba[p];
            let green = fb.rgba[p + 1];
            let blue = fb.rgba[p + 2];
            total += 1;
            // Home beacon is #dc2626 (220, 38, 38).
            if red >= 180 && green <= 80 && blue <= 80 {
                red_pixels += 1;
            }
            // Detail header banner is #1d4ed8 (29, 78, 216).
            if red <= 80 && green <= 130 && blue >= 170 {
                blue_pixels += 1;
            }
            // Other tab header banner is #0d9488 (13, 148, 136).
            if red <= 60 && green >= 110 && blue >= 100 {
                teal_pixels += 1;
            }
            // Root active canvas surface is #f8fafc (248, 250, 252).
            if red >= 230 && green >= 230 && blue >= 230 {
                clean_bg_pixels += 1;
            }
        }
    }
    RegionSample {
        total,
        red_pixels,
        blue_pixels,
        teal_pixels,
        clean_bg_pixels,
    }
}

fn wait_for_framebuffer<F>(serial: &str, timeout: Duration, label: &str, pred: F) -> Framebuffer
where
    F: Fn(&Framebuffer) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last = capture_framebuffer(serial);
    if pred(&last) {
        return last;
    }
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(120));
        last = capture_framebuffer(serial);
        if pred(&last) {
            return last;
        }
    }
    panic!("timed out waiting for presented framebuffer ({label})");
}

fn verify_active_route_paint(
    route_label: &str,
    sample: RegionSample,
    ax_nodes: &[AxNode],
) -> Result<(), String> {
    if sample.red_ratio() > 0.01 {
        return Err(format!(
            "inactive route painted through active {route_label} route: red_ratio={:.3} ({}/{}) clean_bg_ratio={:.3}",
            sample.red_ratio(),
            sample.red_pixels,
            sample.total,
            sample.clean_bg_ratio()
        ));
    }
    if sample.clean_bg_ratio() < 0.85 {
        return Err(format!(
            "active {route_label} route lower region diverged from root canvas background: clean_bg_ratio={:.3}",
            sample.clean_bg_ratio()
        ));
    }
    if by_id(ax_nodes, "home-beacon").is_some()
        || ax_nodes
            .iter()
            .any(|n| n.text.contains("INACTIVE HOME BEACON"))
    {
        return Err(format!(
            "inactive home route remained exposed in accessibility tree on active {route_label} route"
        ));
    }
    Ok(())
}

fn verify_home_beacon_visible(label: &str, sample: RegionSample) {
    assert!(
        sample.red_ratio() > 0.65,
        "{label}: expected vivid red #dc2626 home beacon to paint (red_ratio={:.3}, {}/{})",
        sample.red_ratio(),
        sample.red_pixels,
        sample.total
    );
}

fn build_probe_apk(root: &Path, stage: &Path) -> PathBuf {
    let app_dir = stage.join("paint-probe-app");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(app_dir.join("app.contract"), PAINT_PROBE_APP).unwrap();
    fs::write(
        app_dir.join("app.json"),
        format!(r#"{{"name":"PaintProbe","app":{{"name":"PaintProbe","id":"{PKG}"}}}}"#),
    )
    .unwrap();
    let apk_path = stage.join("paint-probe.apk");
    let status = Command::new(root.join("android/hybrid/build.sh"))
        .arg(&app_dir)
        .args(["--out"])
        .arg(&apk_path)
        .args(["--pkg", PKG, "--name", "PaintProbe", "--profile", "release"])
        .current_dir(root)
        .status()
        .expect("run android/hybrid/build.sh");
    assert!(status.success(), "android/hybrid/build.sh failed: {status}");
    apk_path
}

fn install_and_launch(serial: &str, apk_path: &Path) {
    let _ = adb(serial, &["shell", "am", "force-stop", PKG]);
    let (ok, out, err) = adb(serial, &["install", "-r", apk_path.to_str().unwrap()]);
    assert!(ok, "adb install failed: stdout={out} stderr={err}");
    let _ = adb(serial, &["shell", "input", "keyevent", "KEYCODE_WAKEUP"]);
    let _ = adb(serial, &["shell", "wm", "dismiss-keyguard"]);
    let component = format!("{PKG}/exact.android.ExactActivity");
    let (start_ok, start_out, start_err) =
        adb(serial, &["shell", "am", "start", "-W", "-n", &component]);
    assert!(
        start_ok,
        "am start failed: stdout={start_out} stderr={start_err}"
    );
}

fn tap(serial: &str, node: &AxNode, label: &str) {
    let (x, y) = node.center();
    let (ok, _, err) = adb(
        serial,
        &["shell", "input", "tap", &x.to_string(), &y.to_string()],
    );
    assert!(ok, "tap {label} failed: {err}");
}

#[test]
#[ignore = "builds and drives unseeded and seeded Android hybrid APKs on an attached Android emulator to verify inactive routes never paint through active routes"]
fn android_inactive_route_never_paints_through_and_refuses_seeded_visibility() {
    let serial = pick_available_device();
    let root = repo_root();
    let stage = TempStage::new("exact-paint-probe");
    let unseeded_apk = build_probe_apk(&root, stage.path());
    let seeded_apk = build_seeded_paint_through_apk(&root, stage.path(), &unseeded_apk);

    let _cleanup = InstalledApk {
        serial: serial.clone(),
        pkg: PKG.to_owned(),
    };

    // 1. Live unseeded APK journey: home -> push detail -> Back home -> switch other tab.
    install_and_launch(&serial, &unseeded_apk);
    let home_initial = wait_for_tree(&serial, Duration::from_secs(20), "home initial", |nodes| {
        by_id(nodes, "open-detail").is_some()
            && by_id(nodes, "switch-other").is_some()
            && by_id(nodes, "home-beacon").is_some()
    });
    let beacon_rect = by_id(&home_initial, "home-beacon")
        .unwrap()
        .bounds
        .expect("home-beacon screen bounds");

    let fb_home_initial = wait_for_framebuffer(
        &serial,
        Duration::from_secs(5),
        "initial home red beacon",
        |fb| sample_region(fb, beacon_rect).red_ratio() > 0.65,
    );
    verify_home_beacon_visible("initial home", sample_region(&fb_home_initial, beacon_rect));

    // Push detail route over home: detail leaves beacon_rect transparent over root #f8fafc.
    tap(
        &serial,
        by_id(&home_initial, "open-detail").unwrap(),
        "open-detail",
    );
    let detail_ax = wait_for_tree(&serial, Duration::from_secs(10), "detail active", |nodes| {
        by_id(nodes, "detail-banner").is_some()
            && by_id(nodes, "detail-heading").is_some()
            && by_id(nodes, "go-back").is_some()
    });
    let detail_banner_rect = by_id(&detail_ax, "detail-banner")
        .unwrap()
        .bounds
        .expect("detail-banner bounds");
    let detail_lower_strip = (
        detail_banner_rect.0,
        detail_banner_rect.3 - 80,
        detail_banner_rect.2,
        detail_banner_rect.3,
    );
    let fb_detail = wait_for_framebuffer(
        &serial,
        Duration::from_secs(5),
        "detail blue header",
        |fb| sample_region(fb, detail_lower_strip).blue_ratio() > 0.25,
    );
    verify_active_route_paint("detail", sample_region(&fb_detail, beacon_rect), &detail_ax)
        .expect("covered home route must not paint through active pushed detail route");

    // Pop Back to home: vivid red home beacon must paint again (FLAG_COVERED cleared).
    tap(&serial, by_id(&detail_ax, "go-back").unwrap(), "go-back");
    let home_restored = wait_for_tree(&serial, Duration::from_secs(10), "home restored", |nodes| {
        by_id(nodes, "home-beacon").is_some() && by_id(nodes, "switch-other").is_some()
    });
    let fb_home_restored = wait_for_framebuffer(
        &serial,
        Duration::from_secs(5),
        "restored home red beacon",
        |fb| sample_region(fb, beacon_rect).red_ratio() > 0.65,
    );
    verify_home_beacon_visible(
        "restored home",
        sample_region(&fb_home_restored, beacon_rect),
    );

    // Switch to other tab: other tab leaves beacon_rect transparent over root #f8fafc.
    tap(
        &serial,
        by_id(&home_restored, "switch-other").unwrap(),
        "switch-other",
    );
    let other_ax = wait_for_tree(
        &serial,
        Duration::from_secs(10),
        "other tab active",
        |nodes| {
            by_id(nodes, "other-banner").is_some()
                && by_id(nodes, "other-heading").is_some()
                && by_id(nodes, "switch-home").is_some()
        },
    );
    let other_banner_rect = by_id(&other_ax, "other-banner")
        .unwrap()
        .bounds
        .expect("other-banner bounds");
    let fb_other =
        wait_for_framebuffer(&serial, Duration::from_secs(5), "other teal header", |fb| {
            sample_region(fb, other_banner_rect).teal_ratio() > 0.25
        });
    verify_active_route_paint("other", sample_region(&fb_other, beacon_rect), &other_ax)
        .expect("inactive home tab must not paint through active other tab");

    // 2. Live out-of-band seeded APK: ExactCanvasView ignores node.isCovered so covered home
    //    paints through active detail on the real Android GPU framebuffer.
    install_and_launch(&serial, &seeded_apk);
    let seeded_home = wait_for_tree(&serial, Duration::from_secs(20), "seeded home", |nodes| {
        by_id(nodes, "open-detail").is_some() && by_id(nodes, "home-beacon").is_some()
    });
    tap(
        &serial,
        by_id(&seeded_home, "open-detail").unwrap(),
        "seeded open-detail",
    );
    let seeded_detail_ax = wait_for_tree(
        &serial,
        Duration::from_secs(10),
        "seeded detail active",
        |nodes| {
            by_id(nodes, "detail-banner").is_some()
                && by_id(nodes, "detail-heading").is_some()
                && by_id(nodes, "go-back").is_some()
        },
    );
    let seeded_banner_rect = by_id(&seeded_detail_ax, "detail-banner")
        .unwrap()
        .bounds
        .expect("seeded detail-banner bounds");
    let seeded_lower_strip = (
        seeded_banner_rect.0,
        seeded_banner_rect.3 - 80,
        seeded_banner_rect.2,
        seeded_banner_rect.3,
    );
    let fb_seeded_detail = wait_for_framebuffer(
        &serial,
        Duration::from_secs(5),
        "seeded detail blue header",
        |fb| sample_region(fb, seeded_lower_strip).blue_ratio() > 0.25,
    );
    let diagnostic = verify_active_route_paint(
        "detail",
        sample_region(&fb_seeded_detail, beacon_rect),
        &seeded_detail_ax,
    )
    .expect_err("seeded APK ignoring node.isCovered must fail active-route paint comparison");
    assert!(
        diagnostic.contains("inactive route painted through active detail route"),
        "unexpected seeded diagnostic: {diagnostic}"
    );
    eprintln!("seed refused: android-inactive-route-paint-through :: {diagnostic}");
}

/// Repackages the already-built APK with a single out-of-band Kotlin mutation in a temporary
/// copy of `ExactCanvasView.kt` that ignores `node.isCovered`, reusing the verified native `.so`.
fn build_seeded_paint_through_apk(root: &Path, stage: &Path, unseeded_apk: &Path) -> PathBuf {
    let canvas_src_path =
        root.join("android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt");
    let canvas_src = fs::read_to_string(&canvas_src_path).expect("read ExactCanvasView.kt");
    let anchor = "if (node.isCovered || (node.isDialogRoot && !allowDialogRoot)";
    assert_eq!(
        canvas_src.matches(anchor).count(),
        1,
        "ExactCanvasView.kt paint gate anchor must match once"
    );
    let seeded_canvas = canvas_src.replacen(
        anchor,
        "if (false || (node.isDialogRoot && !allowDialogRoot)",
        1,
    );

    let seed_dir = stage.join("seeded-apk");
    let seed_kt = seed_dir.join("ExactCanvasView.kt");
    let classes_dir = seed_dir.join("classes");
    let dex_dir = seed_dir.join("dex");
    fs::create_dir_all(&classes_dir).unwrap();
    fs::create_dir_all(&dex_dir).unwrap();
    fs::write(&seed_kt, seeded_canvas).unwrap();

    let unsigned = seed_dir.join("unsigned.apk");
    let aligned = seed_dir.join("aligned.apk");
    let signed = seed_dir.join("paint-probe-seeded.apk");
    fs::copy(unseeded_apk, &unsigned).unwrap();

    let script = r#"
set -euo pipefail
root="$1"
seed_kt="$2"
classes_dir="$3"
dex_dir="$4"
unsigned_apk="$5"
aligned_apk="$6"
signed_apk="$7"

case "$(uname -s)" in
    Linux) default_sdk="$HOME/Android/Sdk" ;;
    Darwin) default_sdk="$HOME/Library/Android/sdk" ;;
    *) echo "unsupported OS" >&2; exit 2 ;;
esac
sdk="${ANDROID_HOME:-$default_sdk}"
build_tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
platform=$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)
android_jar="$platform/android.jar"

kotlinc="${KOTLINC:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc}"
if [ ! -x "$kotlinc" ] && [ -x "$HOME/.local/kotlinc/bin/kotlinc" ]; then
    kotlinc="$HOME/.local/kotlinc/bin/kotlinc"
fi
if [ ! -x "$kotlinc" ] && command -v kotlinc >/dev/null 2>&1; then
    kotlinc=$(command -v kotlinc)
fi
kotlin_compiler_jar=""
if [ ! -x "$kotlinc" ] && [ -d "$HOME/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-compiler-embeddable" ]; then
    kotlin_compiler_jar=$(ls -1 "$HOME"/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-compiler-embeddable/*/*/kotlin-compiler-embeddable-*.jar 2>/dev/null | sort -V | tail -1)
fi
kotlin_stdlib="${KOTLIN_STDLIB:-/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/lib/kotlin-stdlib.jar}"
if [ ! -f "$kotlin_stdlib" ] && [ -x "$kotlinc" ]; then
    kdir=$(CDPATH= cd -- "$(dirname -- "$kotlinc")/.." && pwd)
    [ -f "$kdir/lib/kotlin-stdlib.jar" ] && kotlin_stdlib="$kdir/lib/kotlin-stdlib.jar"
fi
if [ ! -f "$kotlin_stdlib" ] && [ -d "$HOME/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-stdlib" ]; then
    kotlin_stdlib=$(ls -1 "$HOME"/.gradle/caches/modules-2/files-2.1/org.jetbrains.kotlin/kotlin-stdlib/*/*/kotlin-stdlib-*.jar 2>/dev/null | grep -v -- "-sources\|-javadoc" | sort -V | tail -1)
fi

kt_sources="$seed_kt"
for f in "$root"/android/hybrid/app/src/main/java/exact/android/*.kt; do
    base=$(basename "$f")
    if [ "$base" = "ExactCanvasView.kt" ] || [ "$base" = "Tier2Shaper.kt" ]; then
        continue
    fi
    kt_sources="$kt_sources $f"
done

compile_cp="$android_jar:$kotlin_stdlib:$classes_dir"
if [ -n "$kotlin_compiler_jar" ]; then
    gradle_cache="$HOME/.gradle/caches/modules-2/files-2.1"
    kotlin_compiler_cp="$kotlin_compiler_jar:$kotlin_stdlib"
    for extra in \
        "$gradle_cache"/org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm/*/*/kotlinx-coroutines-core-jvm-*.jar \
        "$gradle_cache"/org.jetbrains.kotlin/kotlin-script-runtime/*/*/kotlin-script-runtime-*.jar \
        "$gradle_cache"/org.jetbrains.kotlin/kotlin-reflect/*/*/kotlin-reflect-*.jar \
        "$gradle_cache"/org.jetbrains/annotations/*/*/annotations-*.jar; do
        [ -f "$extra" ] || continue
        case "$extra" in *-sources.jar|*-javadoc.jar) continue ;; esac
        kotlin_compiler_cp="$kotlin_compiler_cp:$extra"
    done
    # shellcheck disable=SC2086
    java -cp "$kotlin_compiler_cp" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
        -jvm-target 17 -no-stdlib -no-reflect -classpath "$compile_cp" -d "$classes_dir" $kt_sources
else
    # shellcheck disable=SC2086
    "$kotlinc" -jvm-target 17 -no-reflect -classpath "$compile_cp" -d "$classes_dir" $kt_sources
fi

(cd "$classes_dir" && zip -q -r "$dex_dir/app-classes.jar" .)
"$build_tools/d8" --release --min-api 29 --lib "$android_jar" \
    --output "$dex_dir" "$dex_dir/app-classes.jar" "$kotlin_stdlib"

zip -q -d "$unsigned_apk" 'META-INF/*' 'classes*.dex' >/dev/null 2>&1 || true
(cd "$dex_dir" && zip -q -0 -u "$unsigned_apk" classes*.dex)
"$build_tools/zipalign" -f -P 16 4 "$unsigned_apk" "$aligned_apk"
"$build_tools/apksigner" sign --v1-signing-enabled false \
    --ks "$root/target/android/debug.keystore" \
    --ks-pass pass:android --ks-key-alias exact --key-pass pass:android \
    --out "$signed_apk" "$aligned_apk"
"#;

    let out = Command::new("bash")
        .args(["-c", script, "seed-repack"])
        .arg(root)
        .arg(&seed_kt)
        .arg(&classes_dir)
        .arg(&dex_dir)
        .arg(&unsigned)
        .arg(&aligned)
        .arg(&signed)
        .output()
        .expect("repackage seeded APK");
    assert!(
        out.status.success(),
        "seeded APK repackage failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    signed
}
