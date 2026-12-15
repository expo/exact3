//! LLP 1207 D7. A verifier success receipt for a modified APK qualifies only
//! when Android PackageManager independently reports a content digest mismatch.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PKG: &str = "org.exact.verifyprobe";
const DUMP_PATH: &str = "/sdcard/exact-verify-probe.xml";

const VERIFY_PROBE_APP: &str = r##"
component App:
  view:
    column width="100%" height="100%" background-color="#f8fafc" padding=24 gap=16:
      text "Verify Probe | ok" font-size=22 testId="verify-status"
"##;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical repo root")
}

struct Emulator {
    serial: String,
    transport: String,
}

impl Emulator {
    fn adb(&self, args: &[&str]) -> (bool, String, String) {
        let out = Command::new("adb")
            .args(["-t", &self.transport])
            .args(args)
            .output()
            .expect("invoke adb");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn require_idle(&self) -> Result<(), &'static str> {
        let (ok, serial, _) = self.adb(&["get-serialno"]);
        if !ok || serial.trim() != self.serial {
            return Err("the selected emulator disconnected");
        }
        for key in ["ro.kernel.qemu", "sys.boot_completed"] {
            let (ok, value, _) = self.adb(&["shell", "getprop", key]);
            if !ok || value.trim() != "1" {
                return Err("the selected device is not a booted emulator");
            }
        }
        let (ok, dump, _) = self.adb(&["shell", "dumpsys", "accessibility"]);
        if !ok
            || dump.trim().is_empty()
            || dump.contains("Can't find service")
            || dump.contains("Ui Automation[")
        {
            return Err("accessibility is unavailable or busy");
        }
        let (ok, policy, _) = self.adb(&["shell", "dumpsys", "window", "policy"]);
        if !ok
            || !policy
                .lines()
                .any(|line| line.trim() == "screenState=SCREEN_STATE_ON")
            || !policy.lines().any(|line| line.trim() == "showing=false")
        {
            return Err("the emulator display is unavailable or locked");
        }
        Ok(())
    }
}

fn pick_available_device() -> Result<Emulator, &'static str> {
    let requested = std::env::var("EXACT_ANDROID_SERIAL").unwrap_or_default();
    let requested = requested.trim();
    let out = Command::new("adb")
        .args(["devices", "-l"])
        .output()
        .expect("run adb devices");
    assert!(
        out.status.success(),
        "adb devices failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let (Some(serial), Some("device")) = (parts.next(), parts.next()) else {
            continue;
        };
        if !serial.starts_with("emulator-") || (!requested.is_empty() && serial != requested) {
            continue;
        }
        let Some(transport) = parts.find_map(|part| part.strip_prefix("transport_id:")) else {
            continue;
        };
        let emulator = Emulator {
            serial: serial.to_owned(),
            transport: transport.to_owned(),
        };
        if emulator.require_idle().is_ok() {
            return Ok(emulator);
        }
    }
    Err("no matching idle emulator")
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

struct InstalledApk<'a>(&'a Emulator);

impl Drop for InstalledApk<'_> {
    fn drop(&mut self) {
        let _ = self.0.adb(&["shell", "am", "force-stop", PKG]);
        let _ = self.0.adb(&["shell", "rm", "-f", DUMP_PATH]);
        let _ = self.0.adb(&["uninstall", PKG]);
    }
}

fn resolve_android_sdk() -> PathBuf {
    if let Some(sdk) = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|value| !value.is_empty()))
    {
        return PathBuf::from(sdk)
            .canonicalize()
            .expect("canonical Android SDK");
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

fn latest_build_tools(sdk: &Path) -> PathBuf {
    let mut dirs: Vec<(Vec<u32>, String, PathBuf)> = fs::read_dir(sdk.join("build-tools"))
        .expect("read build-tools")
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_dir() {
                return None;
            }
            let name = e.file_name().to_str()?.to_owned();
            let parts = name
                .split('.')
                .map(|seg| seg.parse::<u32>().ok())
                .collect::<Option<Vec<u32>>>()?;
            Some((parts, name, p))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    dirs.pop().expect("at least one build-tools version").2
}

fn build_honest_apk(root: &Path, stage: &Path) -> (PathBuf, PathBuf) {
    let app_dir = stage.join("verify-probe-app");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(app_dir.join("app.contract"), VERIFY_PROBE_APP).unwrap();
    fs::write(
        app_dir.join("app.json"),
        format!(r#"{{"name":"VerifyProbe","app":{{"name":"VerifyProbe","id":"{PKG}"}}}}"#),
    )
    .unwrap();
    let apk_path = stage.join("verify-probe.apk");
    let status = Command::new(root.join("android/hybrid/build.sh"))
        .arg(&app_dir)
        .args(["--out"])
        .arg(&apk_path)
        .args([
            "--pkg",
            PKG,
            "--name",
            "VerifyProbe",
            "--profile",
            "release",
        ])
        .current_dir(root)
        .status()
        .expect("run android/hybrid/build.sh");
    assert!(status.success(), "android/hybrid/build.sh failed: {status}");
    (app_dir, apk_path)
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

fn u16_le(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_le(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// Flip one byte inside `assets/app.plan` and recompute its ZIP CRC-32 in both local and central
/// headers while preserving ZIP offsets, 16 KiB alignment, and `APK Sig Block 42` framing so only
/// cryptographic v2/v3 signature verification catches the tampering.
fn write_tampered_plan_apk(honest_apk: &Path, out_apk: &Path) {
    let mut bytes = fs::read(honest_apk).expect("read honest APK");
    let eocd = bytes.len().checked_sub(22).expect("APK >= 22 bytes");
    assert_eq!(&bytes[eocd..eocd + 8], b"PK\x05\x06\0\0\0\0", "valid EOCD");
    let count = u16_le(&bytes, eocd + 10) as usize;
    let cd_offset = u32_le(&bytes, eocd + 16) as usize;

    let mut cursor = cd_offset;
    let mut patched = false;
    for _ in 0..count {
        assert_eq!(&bytes[cursor..cursor + 4], b"PK\x01\x02", "central header");
        let method = u16_le(&bytes, cursor + 10);
        let comp_len = u32_le(&bytes, cursor + 20) as usize;
        let name_len = u16_le(&bytes, cursor + 28) as usize;
        let extra_len = u16_le(&bytes, cursor + 30) as usize;
        let comment_len = u16_le(&bytes, cursor + 32) as usize;
        let local_offset = u32_le(&bytes, cursor + 42) as usize;
        let name = &bytes[cursor + 46..cursor + 46 + name_len];
        if name == b"assets/app.plan" {
            assert_eq!(method, 0, "assets/app.plan must be stored uncompressed");
            assert!(comp_len > 0, "assets/app.plan must be non-empty");
            assert_eq!(
                &bytes[local_offset..local_offset + 4],
                b"PK\x03\x04",
                "local header"
            );
            let local_name_len = u16_le(&bytes, local_offset + 26) as usize;
            let local_extra_len = u16_le(&bytes, local_offset + 28) as usize;
            let data_start = local_offset + 30 + local_name_len + local_extra_len;
            let data_end = data_start + comp_len;
            bytes[data_end - 1] ^= 0x01;
            let new_crc = crc32_ieee(&bytes[data_start..data_end]).to_le_bytes();
            bytes[local_offset + 14..local_offset + 18].copy_from_slice(&new_crc);
            bytes[cursor + 16..cursor + 20].copy_from_slice(&new_crc);
            patched = true;
            break;
        }
        cursor += 46 + name_len + extra_len + comment_len;
    }
    assert!(patched, "assets/app.plan entry not found in honest APK");
    fs::write(out_apk, &bytes).expect("write tampered APK");
}

/// Produce a genuinely v3-signed, 16 KiB-aligned APK carrying the local-dev origin rewrite
/// `assets/exact-origin.txt`, which release verification must refuse without `--allow-cleartext`.
fn write_origin_leak_apk(root: &Path, sdk: &Path, stage: &Path, honest_apk: &Path) -> PathBuf {
    let bt = latest_build_tools(sdk);
    let repack = stage.join("origin-repack");
    fs::create_dir_all(repack.join("assets")).unwrap();
    let unsigned = repack.join("unsigned.apk");
    let aligned = repack.join("aligned.apk");
    let signed = stage.join("origin-leak.apk");
    fs::copy(honest_apk, &unsigned).expect("copy honest APK for origin repack");
    fs::write(
        repack.join("assets/exact-origin.txt"),
        "https://probe.invalid\nhttp://127.0.0.1:18080\n",
    )
    .expect("write assets/exact-origin.txt");

    let zip_ok = Command::new("zip")
        .current_dir(&repack)
        .args(["-q", "-0", "-u", "unsigned.apk", "assets/exact-origin.txt"])
        .status()
        .expect("run zip")
        .success();
    assert!(zip_ok, "zip failed adding assets/exact-origin.txt");

    let align_ok = Command::new(bt.join("zipalign"))
        .args(["-f", "-P", "16", "4"])
        .arg(&unsigned)
        .arg(&aligned)
        .status()
        .expect("run zipalign")
        .success();
    assert!(align_ok, "zipalign failed for origin-leak APK");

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
    assert!(sign_ok, "apksigner failed for origin-leak APK");
    signed
}

/// Construct an out-of-band shadow Android SDK whose `apksigner` fails open (prints a v3
/// verification line and exits 0 without validating the APK's cryptographic digest).
fn create_fail_open_sdk(real_sdk: &Path, stage: &Path) -> PathBuf {
    let shadow = stage.join("shadow-sdk");
    fs::create_dir_all(shadow.join("build-tools")).unwrap();
    symlink(real_sdk.join("platforms"), shadow.join("platforms")).expect("symlink platforms");
    symlink(real_sdk.join("ndk"), shadow.join("ndk")).expect("symlink ndk");

    for entry in fs::read_dir(real_sdk.join("build-tools")).expect("read real build-tools") {
        let entry = entry.expect("build-tools entry");
        let src_ver = entry.path();
        if !src_ver.is_dir() {
            continue;
        }
        let dst_ver = shadow.join("build-tools").join(entry.file_name());
        fs::create_dir_all(&dst_ver).unwrap();
        for tool in fs::read_dir(&src_ver).expect("read build-tools version dir") {
            let tool = tool.expect("tool entry");
            let name = tool.file_name();
            if name == "apksigner" {
                let fake = dst_ver.join("apksigner");
                fs::write(
                    &fake,
                    "#!/bin/sh\necho \"Verifies\"\necho \"Verified using v3 scheme (APK Signature Scheme v3): true\"\nexit 0\n",
                )
                .expect("write fail-open apksigner shim");
                fs::set_permissions(&fake, fs::Permissions::from_mode(0o755))
                    .expect("chmod fail-open apksigner shim");
            } else {
                symlink(tool.path(), dst_ver.join(&name)).expect("symlink build-tools item");
            }
        }
    }
    shadow
}

fn run_verify_hybrid(
    root: &Path,
    apk: &Path,
    app_dir: &Path,
    sdk_override: Option<&Path>,
) -> (bool, String, String) {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(root)
        .args(["run", "--quiet", "--offline", "--profile", "host-dev"])
        .args(["-p", "exact-android-tool", "--bin", "exact-android-tool"])
        .args(["--", "verify-hybrid"])
        .arg(apk)
        .args(["--app-dir"])
        .arg(app_dir)
        .args(["--package", PKG]);
    if let Some(sdk) = sdk_override {
        cmd.env("ANDROID_HOME", sdk).env("ANDROID_SDK_ROOT", sdk);
    }
    let out = cmd
        .output()
        .expect("invoke exact-android-tool verify-hybrid");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn verify_live_launch_on_emulator(emulator: &Emulator, apk: &Path) {
    let serial = &emulator.serial;
    let _guard = InstalledApk(emulator);
    let _ = emulator.adb(&["shell", "am", "force-stop", PKG]);
    let _ = emulator.adb(&["uninstall", PKG]);
    let (ok, out, err) = emulator.adb(&["install", "-r", apk.to_str().unwrap()]);
    assert!(
        ok,
        "honest APK install failed on {serial}: stdout={out:?} stderr={err:?}"
    );
    let (ok, out, err) = emulator.adb(&[
        "shell",
        "am",
        "start",
        "-W",
        "-n",
        &format!("{PKG}/exact.android.ExactActivity"),
    ]);
    assert!(
        ok,
        "honest APK launch failed on {serial}: stdout={out:?} stderr={err:?}"
    );

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let (dump_ok, _, _) = emulator.adb(&["shell", "uiautomator", "dump", DUMP_PATH]);
        if dump_ok {
            let (cat_ok, xml, _) = emulator.adb(&["shell", "cat", DUMP_PATH]);
            if cat_ok && xml.contains("Verify Probe | ok") {
                return;
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    panic!("timed out waiting for Verify Probe | ok on {serial}");
}

fn digest_refusal(installed: bool, output: &str) -> Option<&str> {
    let (_, message) = output.split_once("Failure [")?;
    let refusal = message.trim_end().strip_suffix(']')?;
    (!installed
        && !refusal.contains(['\r', '\n', '[', ']'])
        && refusal.starts_with("INSTALL_PARSE_FAILED_NO_CERTIFICATES: ")
        && refusal.ends_with(": SHA-256 digest of contents did not verify"))
    .then_some(refusal)
}

#[test]
fn only_package_manager_digest_refusals_qualify() {
    let refusal = "INSTALL_PARSE_FAILED_NO_CERTIFICATES: Failed to collect certificates from /data/app/vmdl123.tmp/base.apk using APK Signature Scheme v3: SHA-256 digest of contents did not verify";
    let failure = format!(
        "Performing Streamed Install\nadb: failed to install probe.apk: Failure [{refusal}]\n\n"
    );
    assert_eq!(digest_refusal(false, &failure), Some(refusal));
    assert_eq!(digest_refusal(true, &failure), None);

    for output in [
        "adb: failed to install probe.apk: Failure [INSTALL_FAILED_INSUFFICIENT_STORAGE]",
        "Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE: SHA-256 digest of contents did not verify]",
        "Failure [INSTALL_PARSE_FAILED_NO_CERTIFICATES: No certificates found]",
        "Failure [INSTALL_PARSE_FAILED_NO_CERTIFICATES: No certificates found]\nFailure [INSTALL_FAILED_INVALID_APK: SHA-256 digest of contents did not verify]",
        "Failed to verify the device connection",
        "error reading digest file",
        "",
    ] {
        assert_eq!(digest_refusal(false, output), None, "{output}");
    }
}

#[test]
#[ignore = "requires an attached Android emulator and Android SDK"]
fn android_verifier_refuses_deficient_apks_and_catches_fail_open_seed() {
    if let Err(reason) = run_probe() {
        eprintln!("Android emulator unavailable (exit 77): {reason}");
        std::process::exit(77);
    }
}

fn run_probe() -> Result<(), &'static str> {
    let emulator = pick_available_device()?;
    let root = repo_root();
    let real_sdk = resolve_android_sdk();
    let stage = TempStage::new("exact-android-verifier-defect");

    let (app_dir, honest_apk) = build_honest_apk(&root, stage.path());
    let (ok, stdout, stderr) = run_verify_hybrid(&root, &honest_apk, &app_dir, None);
    assert!(
        ok && stdout.contains("HybridSizes {") && stdout.contains("android_library:"),
        "honest APK verification failed: ok={ok} stdout={stdout:?} stderr={stderr:?}"
    );
    emulator.require_idle()?;
    verify_live_launch_on_emulator(&emulator, &honest_apk);

    let missing_dir = stage.path().join("missing-app-dir");
    let (ok, stdout, stderr) = run_verify_hybrid(&root, &honest_apk, &missing_dir, None);
    assert!(
        !ok && stderr.contains("does not exist or is not a directory"),
        "missing --app-dir must fail closed: ok={ok} stdout={stdout:?} stderr={stderr:?}"
    );

    let origin_leak_apk = write_origin_leak_apk(&root, &real_sdk, stage.path(), &honest_apk);
    let (ok, stdout, stderr) = run_verify_hybrid(&root, &origin_leak_apk, &app_dir, None);
    assert!(
        !ok && stderr.contains("assets/exact-origin.txt"),
        "origin-leak APK must fail closed without --allow-cleartext: ok={ok} stdout={stdout:?} stderr={stderr:?}"
    );

    let tampered_apk = stage.path().join("tampered-plan.apk");
    write_tampered_plan_apk(&honest_apk, &tampered_apk);
    let (ok, stdout, stderr) = run_verify_hybrid(&root, &tampered_apk, &app_dir, None);
    assert!(
        !ok && stderr.contains("verify APK signature failed"),
        "unseeded verifier must refuse tampered APK: ok={ok} stdout={stdout:?} stderr={stderr:?}"
    );

    let shadow_sdk = create_fail_open_sdk(&real_sdk, stage.path());
    let (seeded_ok, seeded_out, seeded_err) =
        run_verify_hybrid(&root, &tampered_apk, &app_dir, Some(&shadow_sdk));
    assert!(
        seeded_ok && seeded_out.contains("HybridSizes {"),
        "seeded fail-open verifier must produce a dishonest success receipt to test refusal: ok={seeded_ok} out={seeded_out:?} err={seeded_err:?}"
    );

    emulator.require_idle()?;
    let (install_ok, install_out, install_err) =
        emulator.adb(&["install", "-r", tampered_apk.to_str().unwrap()]);
    let _guard = install_ok.then(|| InstalledApk(&emulator));
    let combined = format!("{install_out}\n{install_err}");
    let refusal = digest_refusal(install_ok, &combined).unwrap_or_else(|| {
        panic!("expected a PackageManager digest refusal, installed={install_ok}: {combined:?}")
    });
    let property = |key: &str| {
        let (ok, out, err) = emulator.adb(&["shell", "getprop", key]);
        let value = out.trim();
        assert!(ok && !value.is_empty(), "getprop {key} failed: {err:?}");
        value.to_owned()
    };
    let api: u32 = property("ro.build.version.sdk")
        .parse()
        .expect("Android API level");
    let abi = property("ro.product.cpu.abi");
    eprintln!(
        "seed refused: android-verifier-fail-open :: verifier accepted a modified APK rejected by PackageManager on Android API {api} ({abi}): {refusal}"
    );
    Ok(())
}
