use exact_module_receipts::{
    validate_wave_ledger, HostVerificationKind, PhysicalDeviceStatus, WaveVerificationLedger,
};
use exact_module_registry::{
    all_roster_packages, build_full_host_support_table, BindingKind, RolloutWave,
};
use exact_module_schema::digest::sha256_hex;
use exact_module_schema::support::DeclaredSupportStatus;
use exact_module_schema::Target;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve repo root")
}

fn pascal_from_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect()
}

fn find_javac_and_javap() -> Option<(PathBuf, PathBuf)> {
    let mut homes = Vec::new();
    if let Some(java_home) = std::env::var_os("JAVA_HOME") {
        homes.push(PathBuf::from(java_home));
    }
    for candidate in [
        "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home",
        "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
        "/usr/local/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home",
    ] {
        homes.push(PathBuf::from(candidate));
    }
    for home in homes {
        let javac = home.join("bin/javac");
        let javap = home.join("bin/javap");
        if javac.is_file() && javap.is_file() {
            if Command::new(&javac)
                .arg("-version")
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return Some((javac, javap));
            }
        }
    }
    if Command::new("javac")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return Some((PathBuf::from("javac"), PathBuf::from("javap")));
    }
    None
}

fn find_android_jar() -> Option<PathBuf> {
    let sdk = std::env::var_os("ANDROID_HOME")
        .or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                PathBuf::from(h).join(if cfg!(target_os = "macos") {
                    "Library/Android/sdk"
                } else {
                    "Android/Sdk"
                })
            })
        })?;
    for api in ["android-36", "android-37.0", "android-37.2", "android-35"] {
        let jar = sdk.join("platforms").join(api).join("android.jar");
        if jar.is_file() {
            return Some(jar);
        }
    }
    None
}

fn find_bun() -> Option<PathBuf> {
    if Command::new("bun")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return Some(PathBuf::from("bun"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join(".bun/bin/bun");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn check_swift_source_hygiene(path: &Path, src: &str) -> Result<(), String> {
    if src.contains("seeded(") {
        return Err(format!(
            "{}: forbidden runtime seeded(...) branch in production Swift",
            path.display()
        ));
    }
    if src.contains("[String: Any]") {
        return Err(format!(
            "{}: forbidden untyped [String: Any] dictionary in Swift module",
            path.display()
        ));
    }
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.contains("static var ") {
            return Err(format!(
                "{}: process-wide mutable static var forbidden (P12): {trimmed}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn verify_swift_object_symbols(
    nm_output: &str,
    expected_link_units: &[String],
) -> Result<(), String> {
    for unit in expected_link_units {
        let symbol = format!("_{unit}_entry");
        if !nm_output.lines().any(|line| line.ends_with(&symbol)) {
            return Err(format!(
                "compiled Swift object missing exported link entry symbol {symbol}"
            ));
        }
    }
    Ok(())
}

fn verify_java_source_hygiene(path: &Path, src: &str) -> Result<(), String> {
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        for stmt in trimmed.split(['{', '}']) {
            let s = stmt.trim();
            if s.contains("static ")
                && !s.contains("static final ")
                && !s.contains("static class ")
                && !s.contains("static interface ")
                && !s.contains('(')
                && s.contains(';')
            {
                return Err(format!(
                    "{}: mutable static field forbidden (P12): {s}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn verify_javap_link_symbol(javap_output: &str, expected_link_unit: &str) -> Result<(), String> {
    if !javap_output.contains("implements dev.exact.modules.ExactModules$ExactModuleAdapter") {
        return Err("Java adapter class does not implement ExactModules$ExactModuleAdapter".into());
    }
    let expected_const = format!("LINK_SYMBOL = \"{expected_link_unit}\"");
    if !javap_output.contains(&expected_const) {
        return Err(format!(
            "Java adapter missing compiled constant {expected_const}"
        ));
    }
    Ok(())
}

fn verify_web_esm_with_bun(
    bun: &Path,
    module_path: &Path,
    package_id: &str,
    link_units: &[String],
    operations: &[String],
    web_refusal: Option<&str>,
) -> Result<(), String> {
    let expected_links = serde_json::to_string(link_units).unwrap();
    let expected_ops = serde_json::to_string(operations).unwrap();
    let refusal_json = serde_json::to_string(&web_refusal).unwrap();
    let script = format!(
        r#"
import * as mod from {module_path:?};
const expectedPkg = {package_id:?};
const expectedLinks = {expected_links};
const expectedOps = {expected_ops};
const webRefusal = {refusal_json};

if (mod.PACKAGE_ID !== expectedPkg) {{
  throw new Error(`PACKAGE_ID mismatch: got ${{mod.PACKAGE_ID}}, expected ${{expectedPkg}}`);
}}
for (const sym of expectedLinks) {{
  if (!Array.isArray(mod.LINK_SYMBOLS) || !mod.LINK_SYMBOLS.includes(sym)) {{
    throw new Error(`missing LINK_SYMBOLS entry ${{sym}}`);
  }}
}}
for (const op of expectedOps) {{
  if (typeof mod[op] !== "function") {{
    throw new Error(`missing exported operation function ${{op}}`);
  }}
}}
const factoryKey = Object.keys(mod).find((k) => k.startsWith("create") && k.endsWith("Adapter"));
if (!factoryKey || typeof mod[factoryKey] !== "function") {{
  throw new Error("missing per-session create*Adapter factory");
}}
const a = mod[factoryKey]({{}});
const b = mod[factoryKey]({{}});
if (a === b) {{
  throw new Error("create*Adapter returned shared singleton (violates P12)");
}}
if (webRefusal !== null) {{
  for (const op of expectedOps) {{
    let threw = false;
    try {{
      await a[op]({{}});
    }} catch (err) {{
      threw = true;
      if (err.code !== "DECLARED_REFUSAL" || err.message !== webRefusal) {{
        throw new Error(`unexpected refusal for ${{op}}: code=${{err.code}} msg=${{err.message}}`);
      }}
    }}
    if (!threw) {{
      throw new Error(`refused web op ${{op}} did not throw`);
    }}
  }}
}} else {{
  const ac = new AbortController();
  ac.abort();
  const firstOp = expectedOps[0];
  let aborted = false;
  try {{
    await a[firstOp]({{}}, {{ signal: ac.signal }});
  }} catch (err) {{
    aborted = true;
    if (err.code !== "Cancelled") {{
      throw new Error(`expected Cancelled on aborted signal for ${{firstOp}}, got ${{err.code}}`);
    }}
  }}
  if (!aborted) {{
    throw new Error(`aborted signal did not cancel ${{firstOp}}`);
  }}
}}
a.destroy();
b.destroy();
"#,
        module_path = module_path.to_str().unwrap(),
    );
    let out = Command::new(bun)
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("failed to run bun: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "bun ESM verification failed for {}:\n{}\n{}",
            module_path.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

#[test]
fn wave_b_compiled_symbols_link_isolation_and_receipts_verify() {
    let root = repo_root();
    let table = build_full_host_support_table().expect("HostSupportTable must build");
    let wave_b: Vec<_> = all_roster_packages()
        .into_iter()
        .filter(|p| p.wave == RolloutWave::WaveB && p.binding == BindingKind::NativeHost)
        .collect();
    assert_eq!(
        wave_b.len(),
        10,
        "Wave B must contain exactly 10 native crates"
    );

    let bun = find_bun();
    let mut swift_files = Vec::new();
    let mut java_files = Vec::new();

    // 1. Verify ExactModules.java hygiene.
    let exact_modules_java = root.join("modules/android-runtime/ExactModules.java");
    let exact_modules_src =
        fs::read_to_string(&exact_modules_java).expect("ExactModules.java must exist");
    verify_java_source_hygiene(&exact_modules_java, &exact_modules_src).unwrap();

    // 2. Verify every Wave B crate's Web ESM, iOS Swift, and Android Java files against HostSupportTable.
    for pkg in &wave_b {
        let slug = pkg
            .schema
            .package_id
            .strip_prefix("@exact/")
            .expect("first-party @exact/* id");
        let pascal = pascal_from_slug(slug);
        let pkg_dir = root.join("modules/packages").join(slug);
        let link_units: Vec<String> = pkg
            .schema
            .slices
            .iter()
            .map(|s| s.link_unit.clone())
            .collect();
        let operations: Vec<String> = pkg
            .schema
            .operations
            .iter()
            .map(|o| o.name.clone())
            .collect();

        // Web ESM check against HostSupportTable.
        let web_path = pkg_dir.join("web/index.mjs");
        assert!(web_path.is_file(), "missing {}", web_path.display());
        let first_slice = &pkg.schema.slices[0].name;
        let web_row = table
            .lookup(&pkg.schema.package_id, "default", first_slice, Target::Web)
            .expect("Web row in HostSupportTable");
        let web_refusal = match &web_row.status {
            DeclaredSupportStatus::DeclaredRefusal { reason } => Some(reason.as_str()),
            DeclaredSupportStatus::Supported { .. } => None,
        };
        if let Some(ref bun_bin) = bun {
            verify_web_esm_with_bun(
                bun_bin,
                &web_path,
                &pkg.schema.package_id,
                &link_units,
                &operations,
                web_refusal,
            )
            .unwrap();
        }

        // iOS Swift check.
        let ios_path = pkg_dir.join(format!("ios/{pascal}Module.swift"));
        assert!(ios_path.is_file(), "missing {}", ios_path.display());
        let ios_src = fs::read_to_string(&ios_path).unwrap();
        check_swift_source_hygiene(&ios_path, &ios_src).unwrap();
        swift_files.push((
            slug.to_string(),
            pascal.clone(),
            ios_path,
            link_units.clone(),
        ));

        // Android Java check.
        let android_path = pkg_dir.join(format!("android/{pascal}Module.java"));
        assert!(android_path.is_file(), "missing {}", android_path.display());
        let android_src = fs::read_to_string(&android_path).unwrap();
        verify_java_source_hygiene(&android_path, &android_src).unwrap();
        java_files.push((slug.to_string(), pascal, android_path, link_units));
    }

    // 3. Compile iOS Swift 6 modules to real arm64 iOS Simulator .o objects and verify nm symbols + P9 isolation.
    #[cfg(target_os = "macos")]
    {
        let sdk_out = Command::new("xcrun")
            .args(["--show-sdk-path", "--sdk", "iphonesimulator"])
            .output();
        if let Ok(sdk_out) = sdk_out {
            if sdk_out.status.success() {
                let sdk = String::from_utf8_lossy(&sdk_out.stdout).trim().to_string();
                let tmp = std::env::temp_dir()
                    .join(format!("exact-wave-b-ios-symbols-{}", std::process::id()));
                let _ = fs::remove_dir_all(&tmp);
                fs::create_dir_all(&tmp).unwrap();

                let runtime_swift = root.join("modules/apple-runtime/ExactModules.swift");
                let iface = tmp.join("ExactModules.swiftinterface");
                let bin_mod = tmp.join("ExactModules.swiftmodule");
                let build_rt = Command::new("swiftc")
                    .args([
                        "-swift-version",
                        "6",
                        "-enable-library-evolution",
                        "-parse-as-library",
                        "-target",
                        "arm64-apple-ios17.0-simulator",
                        "-sdk",
                        &sdk,
                        "-emit-module",
                        "-emit-module-path",
                        bin_mod.to_str().unwrap(),
                        "-emit-module-interface-path",
                        iface.to_str().unwrap(),
                        "-module-name",
                        "ExactModules",
                        runtime_swift.to_str().unwrap(),
                    ])
                    .output()
                    .unwrap();
                assert!(
                    build_rt.status.success(),
                    "ExactModules.swift compile failed:\n{}",
                    String::from_utf8_lossy(&build_rt.stderr)
                );
                fs::remove_file(&bin_mod).unwrap();

                for (slug, pascal, swift_path, link_units) in &swift_files {
                    let obj = tmp.join(format!("{pascal}Module.o"));
                    let compile = Command::new("swiftc")
                        .args([
                            "-swift-version",
                            "6",
                            "-parse-as-library",
                            "-emit-object",
                            "-target",
                            "arm64-apple-ios17.0-simulator",
                            "-sdk",
                            &sdk,
                            "-I",
                            tmp.to_str().unwrap(),
                            "-o",
                            obj.to_str().unwrap(),
                            swift_path.to_str().unwrap(),
                        ])
                        .output()
                        .unwrap();
                    assert!(
                        compile.status.success(),
                        "swiftc failed for {}:\n{}",
                        swift_path.display(),
                        String::from_utf8_lossy(&compile.stderr)
                    );
                    let nm = Command::new("nm")
                        .args(["-gU", obj.to_str().unwrap()])
                        .output()
                        .unwrap();
                    assert!(nm.status.success(), "nm failed on {}", obj.display());
                    let syms = String::from_utf8_lossy(&nm.stdout);
                    verify_swift_object_symbols(&syms, link_units).unwrap_or_else(|e| {
                        panic!("{} symbol check failed: {e}", swift_path.display())
                    });

                    // P9 link-by-use isolation: device object exports zero purchases/webview/location symbols.
                    if slug == "device" {
                        assert!(
                            !syms.contains("purchases")
                                && !syms.contains("webview")
                                && !syms.contains("location"),
                            "device object leaked unrelated module symbols:\n{syms}"
                        );
                    }
                    if slug == "audio" {
                        assert!(
                            !syms.contains("purchases") && !syms.contains("sign_in"),
                            "audio object leaked unrelated module symbols:\n{syms}"
                        );
                    }
                }
                let _ = fs::remove_dir_all(&tmp);
            }
        }
    }

    // 4. Compile ExactModules.java + all 10 Wave B Java adapters + generated MainActivity with javac --release 8.
    if let (Some((javac, javap)), Some(android_jar)) = (find_javac_and_javap(), find_android_jar())
    {
        let tmp =
            std::env::temp_dir().join(format!("exact-wave-b-android-javac-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let generated_activity = tmp.join("MainActivity.java");
        fs::write(
            &generated_activity,
            r#"package com.exact.waveb;
public final class MainActivity extends android.app.Activity {
    private dev.exact.modules.ExactModules.SessionRegistry exactModules;
    @Override public void onCreate(android.os.Bundle state) {
        super.onCreate(state);
        exactModules = new dev.exact.modules.ExactModules.SessionRegistry(1L, dev.exact.modules.ExactModules.HostActivityBridge.fromActivity(this));
        exactModules.register(new dev.exact.modules.device.DeviceModule());
        exactModules.register(new dev.exact.modules.keyboard.KeyboardModule());
        exactModules.register(new dev.exact.modules.inappbrowser.InAppBrowserModule());
        exactModules.register(new dev.exact.modules.webview.WebviewModule());
        exactModules.register(new dev.exact.modules.webview.WebviewModule.PartitionedAdapter());
        exactModules.register(new dev.exact.modules.location.LocationModule());
        exactModules.register(new dev.exact.modules.location.LocationModule.GeofencingAdapter());
        exactModules.register(new dev.exact.modules.audio.AudioModule());
        exactModules.register(new dev.exact.modules.background.BackgroundModule());
        exactModules.register(new dev.exact.modules.background.BackgroundModule.TransferAdapter());
        exactModules.register(new dev.exact.modules.purchases.PurchasesModule());
        exactModules.register(new dev.exact.modules.signin.SignInModule());
        exactModules.register(new dev.exact.modules.signin.SignInModule.GoogleAdapter());
        exactModules.register(new dev.exact.modules.storeupdate.StoreUpdateModule());
    }
    @Override protected void onActivityResult(int requestCode, int resultCode, android.content.Intent data) {
        if (!exactModules.handleActivityResult(requestCode, resultCode, data)) {
            super.onActivityResult(requestCode, resultCode, data);
        }
    }
    @Override public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        if (!exactModules.handleRequestPermissionsResult(requestCode, permissions, grantResults)) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        }
    }
    @Override protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        exactModules.handleNewIntent(intent);
    }
    @Override protected void onResume() {
        super.onResume();
        exactModules.handleResume();
    }
    @Override protected void onPause() {
        exactModules.handlePause();
        super.onPause();
    }
    @Override protected void onDestroy() {
        exactModules.destroy();
        super.onDestroy();
    }
}
"#,
        )
        .unwrap();

        let mut cmd = Command::new(&javac);
        cmd.args(["--release", "8", "-classpath"])
            .arg(&android_jar)
            .arg("-d")
            .arg(&tmp)
            .arg(&exact_modules_java)
            .arg(&generated_activity);
        for (_, _, path, _) in &java_files {
            cmd.arg(path);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "javac compilation of ExactModules + Wave B adapters failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );

        let expected_java_classes = [
            ("dev.exact.modules.device.DeviceModule", "exact_device_core"),
            (
                "dev.exact.modules.keyboard.KeyboardModule",
                "exact_pkg_keyboard_core",
            ),
            (
                "dev.exact.modules.inappbrowser.InAppBrowserModule",
                "exact_pkg_in_app_browser_core",
            ),
            (
                "dev.exact.modules.webview.WebviewModule",
                "exact_pkg_webview_embed",
            ),
            (
                "dev.exact.modules.webview.WebviewModule$PartitionedAdapter",
                "exact_pkg_webview_partitioned",
            ),
            (
                "dev.exact.modules.location.LocationModule",
                "exact_pkg_location_foreground",
            ),
            (
                "dev.exact.modules.location.LocationModule$GeofencingAdapter",
                "exact_pkg_location_geofencing",
            ),
            (
                "dev.exact.modules.audio.AudioModule",
                "exact_pkg_audio_sequencer",
            ),
            (
                "dev.exact.modules.background.BackgroundModule",
                "exact_background_sync",
            ),
            (
                "dev.exact.modules.background.BackgroundModule$TransferAdapter",
                "exact_background_transfer",
            ),
            (
                "dev.exact.modules.purchases.PurchasesModule",
                "exact_pkg_purchases_core",
            ),
            (
                "dev.exact.modules.signin.SignInModule",
                "exact_pkg_sign_in_apple",
            ),
            (
                "dev.exact.modules.signin.SignInModule$GoogleAdapter",
                "exact_pkg_sign_in_google",
            ),
            (
                "dev.exact.modules.storeupdate.StoreUpdateModule",
                "exact_pkg_store_update_core",
            ),
        ];
        for (class_name, link_unit) in expected_java_classes {
            let jp = Command::new(&javap)
                .args(["-constants", "-cp"])
                .arg(format!("{}:{}", tmp.display(), android_jar.display()))
                .arg(class_name)
                .output()
                .unwrap();
            assert!(
                jp.status.success(),
                "javap failed for {class_name}:\n{}",
                String::from_utf8_lossy(&jp.stderr)
            );
            let stdout = String::from_utf8_lossy(&jp.stdout);
            verify_javap_link_symbol(&stdout, link_unit)
                .unwrap_or_else(|e| panic!("{class_name}: {e}\n{stdout}"));
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    // 5. Verify Wave B verification receipt ledger in modules/receipts/wave-b-verification.json.
    let ledger_path = root.join("modules/receipts/wave-b-verification.json");
    let ledger_raw = fs::read_to_string(&ledger_path).expect("wave-b-verification.json must exist");
    let ledger: WaveVerificationLedger =
        serde_json::from_str(&ledger_raw).expect("valid WaveVerificationLedger JSON");
    assert_eq!(ledger.wave, "wave-b");
    validate_wave_ledger(&table, &ledger)
        .unwrap_or_else(|errs| panic!("Wave B ledger validation failed: {errs:#?}"));

    let mut covered_cells = BTreeSet::new();
    for entry in &ledger.entries {
        let host_abs = root.join(&entry.host_file);
        let bytes = fs::read(&host_abs)
            .unwrap_or_else(|e| panic!("failed reading {}: {e}", host_abs.display()));
        assert_eq!(
            sha256_hex(&bytes),
            entry.host_file_sha256,
            "host_file_sha256 drifted for {}",
            entry.host_file
        );
        if matches!(entry.target, Target::Ios | Target::Android) {
            assert_eq!(
                entry.physical_device_status,
                PhysicalDeviceStatus::PendingUsbHardware,
                "mobile Wave B receipt must honestly mark pending-usb-hardware until run on USB hardware"
            );
        }
        if matches!(
            entry.package_id.as_str(),
            "@exact/purchases" | "@exact/store-update"
        ) && entry.target == Target::Web
        {
            assert_eq!(
                entry.host_verification,
                HostVerificationKind::WebDeclaredRefusal
            );
            assert_eq!(
                entry.physical_device_status,
                PhysicalDeviceStatus::NotApplicableDeclaredRefusal
            );
        }
        covered_cells.insert((entry.package_id.clone(), entry.slice.clone(), entry.target));
    }

    // Every Wave B slice must have Web, iOS, and Android entries in wave-b-verification.json.
    for pkg in &wave_b {
        for slice in &pkg.schema.slices {
            for target in [Target::Web, Target::Ios, Target::Android] {
                assert!(
                    covered_cells.contains(&(
                        pkg.schema.package_id.clone(),
                        slice.name.clone(),
                        target
                    )),
                    "missing Wave B receipt entry for {}:{}:{}",
                    pkg.schema.package_id,
                    slice.name,
                    target.as_str()
                );
            }
        }
    }
}

#[test]
fn seeded_wave_b_symbol_and_hygiene_checks_refuse_mutations() {
    // Seed 1: Swift object missing its expected Wave B link entry symbol is refused.
    let err = verify_swift_object_symbols(
        "0000000000000000 T _some_other_symbol\n",
        &["exact_device_core".into()],
    )
    .unwrap_err();
    assert!(err.contains("_exact_device_core_entry"), "{err}");

    // Seed 2: Production Swift with runtime seeded(...) branch, [String: Any], or static var is refused.
    let bad_swift =
        "public final class Bad { static var leaked = 0; func f() { if seeded(\"x\") {} } }";
    assert!(check_swift_source_hygiene(Path::new("Bad.swift"), bad_swift).is_err());
    let untyped_swift = "public final class Bad { func f(_ x: [String: Any]) {} }";
    assert!(check_swift_source_hygiene(Path::new("Bad.swift"), untyped_swift).is_err());

    // Seed 3: Java adapter missing LINK_SYMBOL constant is refused.
    let bad_javap =
        "public final class Foo implements dev.exact.modules.ExactModules$ExactModuleAdapter {}";
    let err = verify_javap_link_symbol(bad_javap, "exact_pkg_purchases_core").unwrap_err();
    assert!(err.contains("LINK_SYMBOL"), "{err}");

    // Seed 4: Java class with mutable static field is refused (P12).
    let bad_java = "public final class Bad { private static int globalCounter = 0; }";
    assert!(verify_java_source_hygiene(Path::new("Bad.java"), bad_java).is_err());

    // Seed 5: Web ESM missing declared operation export or declared refusal is refused when bun is present.
    if let Some(bun) = find_bun() {
        let tmp = std::env::temp_dir().join(format!(
            "exact-seeded-bad-wave-b-web-{}.mjs",
            std::process::id()
        ));
        fs::write(
            &tmp,
            "export const PACKAGE_ID = '@exact/purchases';\nexport const LINK_SYMBOLS = ['exact_pkg_purchases_core'];\nexport function createPurchasesAdapter() { return { async purchase() { return {}; }, destroy() {} }; }\nexport async function purchase() { return {}; }\n",
        )
        .unwrap();
        let res = verify_web_esm_with_bun(
            &bun,
            &tmp,
            "@exact/purchases",
            &["exact_pkg_purchases_core".into()],
            &["purchase".into()],
            Some("Web uses web checkout rather than app-store IAP."),
        );
        let _ = fs::remove_file(&tmp);
        assert!(
            res.is_err(),
            "missing declared Web refusal on @exact/purchases must fail"
        );
    }
}
