//! Named multi-slot `native.library` declaration and artifact validation
//! (LLP 1203 D2, Slice S1).

use contract::native::{
    library_filename, native_lifecycle_required, native_slot, native_slots, stage_native_libraries,
    validate_library_for_target, verify_library_sha256,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const SHA_ALPHA_IOS: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHA_ALPHA_MAC: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHA_BETA_IOS: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

struct TempApp {
    dir: PathBuf,
}

impl TempApp {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "exact3-native-slots-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp app root");
        Self { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }

    fn write_package_json(&self, deps: &[&str]) {
        let mut map = serde_json::Map::new();
        for dep in deps {
            map.insert((*dep).to_owned(), Value::String("1.0.0".to_owned()));
        }
        let manifest = json!({
            "name": "fixture-app",
            "private": true,
            "dependencies": map,
        });
        std::fs::write(
            self.dir.join("package.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .expect("write app package.json");
    }

    fn add_package(&self, name: &str, exact_json: Value, rust_source: Option<&str>) {
        let pkg_dir = self.dir.join("node_modules").join(name);
        std::fs::create_dir_all(&pkg_dir).expect("create package dir");
        let pkg_manifest = json!({
            "name": name,
            "version": "1.0.0",
        });
        std::fs::write(
            pkg_dir.join("package.json"),
            serde_json::to_string_pretty(&pkg_manifest).unwrap(),
        )
        .expect("write dep package.json");
        std::fs::write(
            pkg_dir.join("exact.json"),
            serde_json::to_string_pretty(&exact_json).unwrap(),
        )
        .expect("write dep exact.json");
        if let Some(src) = rust_source {
            std::fs::create_dir_all(pkg_dir.join("src")).expect("create shim src dir");
            std::fs::write(pkg_dir.join("src/lib.rs"), src).expect("write shim source");
        }
    }
}

impl Drop for TempApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn two_native_packages_coexist_with_distinct_links_and_targets() {
    let app = TempApp::new("coexist");
    // Declare dependencies out of alphabetical order to verify deterministic sorting.
    app.write_package_json(&["@fixture/beta-store", "@fixture/alpha-store"]);

    app.add_package(
        "@fixture/alpha-store",
        json!({
            "native": {
                "rust": "src/lib.rs",
                "class": "AlphaStoreShim",
                "link": "alpha_store",
                "prewarmSafe": true,
                "library": {
                    "aarch64-apple-ios": {
                        "url": "https://artifacts.example.test/alpha-ios.xcframework.tar.gz",
                        "sha256": SHA_ALPHA_IOS
                    },
                    "aarch64-apple-darwin": {
                        "url": "https://artifacts.example.test/alpha-macos.tar.gz",
                        "sha256": SHA_ALPHA_MAC
                    }
                }
            }
        }),
        Some("pub struct AlphaStoreShim;"),
    );

    app.add_package(
        "@fixture/beta-store",
        json!({
            "native": {
                "rust": "src/lib.rs",
                "class": "BetaStoreShim",
                "link": "beta_store",
                "library": {
                    "aarch64-apple-ios": {
                        "url": "https://artifacts.example.test/beta-ios.xcframework.tar.gz",
                        "sha256": SHA_BETA_IOS
                    }
                }
            }
        }),
        Some("pub struct BetaStoreShim;"),
    );

    let selection = native_slots(app.path()).expect("two native packages should coexist");
    assert_eq!(selection.slots.len(), 2);
    assert_eq!(selection.slots[0].package, "@fixture/alpha-store");
    assert_eq!(selection.slots[0].class, "AlphaStoreShim");
    assert!(selection.slots[0].prewarm_safe);
    let alpha_spec = selection.slots[0]
        .library
        .as_ref()
        .expect("alpha library spec");
    assert_eq!(alpha_spec.link, "alpha_store");
    assert!(alpha_spec.prewarm_safe);
    assert_eq!(alpha_spec.library.len(), 2);

    assert_eq!(selection.slots[1].package, "@fixture/beta-store");
    assert_eq!(selection.slots[1].class, "BetaStoreShim");
    assert!(!selection.slots[1].prewarm_safe);
    let beta_spec = selection.slots[1]
        .library
        .as_ref()
        .expect("beta library spec");
    assert_eq!(beta_spec.link, "beta_store");
    assert!(!beta_spec.prewarm_safe);

    let ios = validate_library_for_target(&selection.slots[0], "aarch64-apple-ios")
        .expect("covered iOS target");
    assert_eq!(ios.sha256, SHA_ALPHA_IOS);

    // Legacy single-slot API continues to refuse two slots with bake-native-twice.
    let err = native_slot(app.path()).expect_err("single-slot API refuses two slots");
    assert!(err.contains("bake-native-twice"), "unexpected error: {err}");
}

#[test]
fn seeded_duplicate_link_stem_across_packages_is_refused() {
    let app = TempApp::new("link-collision");
    app.write_package_json(&["@fixture/one", "@fixture/two"]);
    for pkg in ["@fixture/one", "@fixture/two"] {
        app.add_package(
            pkg,
            json!({
                "native": {
                    "rust": "src/lib.rs",
                    "class": "SharedShim",
                    "link": "colliding_stem",
                    "library": {
                        "aarch64-apple-ios": {
                            "url": "https://artifacts.example.test/lib.tar.gz",
                            "sha256": SHA_ALPHA_IOS
                        }
                    }
                }
            }),
            Some("pub struct SharedShim;"),
        );
    }

    let err = native_slots(app.path()).expect_err("duplicate link stem must be refused");
    assert!(
        err.contains("bake-native-link-collision"),
        "expected bake-native-link-collision, got: {err}"
    );
    assert!(
        err.contains("colliding_stem"),
        "error should name stem: {err}"
    );
}

#[test]
fn seeded_uncovered_target_triple_is_refused() {
    let app = TempApp::new("target-missing");
    app.write_package_json(&["@fixture/only-ios"]);
    app.add_package(
        "@fixture/only-ios",
        json!({
            "native": {
                "rust": "src/lib.rs",
                "class": "OnlyIos",
                "link": "only_ios",
                "library": {
                    "aarch64-apple-ios": {
                        "url": "https://artifacts.example.test/ios.tar.gz",
                        "sha256": SHA_ALPHA_IOS
                    }
                }
            }
        }),
        Some("pub struct OnlyIos;"),
    );

    let selection = native_slots(app.path()).expect("declaration itself is valid");
    let err = validate_library_for_target(&selection.slots[0], "x86_64-unknown-linux-gnu")
        .expect_err("uncovered target must be refused");
    assert!(
        err.contains("bake-native-target-missing"),
        "expected bake-native-target-missing, got: {err}"
    );
    assert!(err.contains("x86_64-unknown-linux-gnu"), "{err}");
}

#[test]
fn seeded_sha256_mismatch_and_malformed_hex_are_refused() {
    // SHA-256 of b"exact-native-library-payload"
    let payload = b"exact-native-library-payload";
    let expected = "e5f2bc1b51f33c3b96ecba11e614e4a12412c38f8299c3831489e64c4362cc80";
    // Compute via mismatch check if needed; verify exact match first using a known NIST vector.
    let abc_sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    verify_library_sha256(b"abc", abc_sha256).expect("known SHA-256 vector must pass");

    let mismatch =
        verify_library_sha256(b"abd", abc_sha256).expect_err("mutated byte must fail digest check");
    assert!(
        mismatch.contains("bake-native-sha256-mismatch"),
        "expected bake-native-sha256-mismatch, got: {mismatch}"
    );

    let malformed_upper = verify_library_sha256(payload, &expected.to_ascii_uppercase())
        .expect_err("uppercase hex must be refused");
    assert!(
        malformed_upper.contains("bake-native-sha256-malformed"),
        "expected bake-native-sha256-malformed, got: {malformed_upper}"
    );

    let malformed_short =
        verify_library_sha256(payload, "deadbeef").expect_err("short hex must be refused");
    assert!(
        malformed_short.contains("bake-native-sha256-malformed"),
        "expected bake-native-sha256-malformed, got: {malformed_short}"
    );
}

#[test]
fn seeded_malformed_manifest_fields_are_refused() {
    let cases = [
        (
            "bad-sha",
            json!({
                "native": {
                    "rust": "src/lib.rs",
                    "class": "BadSha",
                    "link": "bad_sha",
                    "library": {
                        "aarch64-apple-ios": {
                            "url": "https://artifacts.example.test/lib.tar.gz",
                            "sha256": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                        }
                    }
                }
            }),
            "bake-native-sha256-malformed",
        ),
        (
            "empty-url",
            json!({
                "native": {
                    "rust": "src/lib.rs",
                    "class": "EmptyUrl",
                    "link": "empty_url",
                    "library": {
                        "aarch64-apple-ios": {
                            "url": "",
                            "sha256": SHA_ALPHA_IOS
                        }
                    }
                }
            }),
            "bake-native-library-url",
        ),
        (
            "bad-link",
            json!({
                "native": {
                    "rust": "src/lib.rs",
                    "class": "BadLink",
                    "link": "../escape",
                    "library": {
                        "aarch64-apple-ios": {
                            "url": "https://artifacts.example.test/lib.tar.gz",
                            "sha256": SHA_ALPHA_IOS
                        }
                    }
                }
            }),
            "bake-native-link",
        ),
        (
            "bad-prewarm",
            json!({
                "native": {
                    "rust": "src/lib.rs",
                    "class": "BadPrewarm",
                    "prewarmSafe": "yes"
                }
            }),
            "bake-native-prewarm-safe",
        ),
    ];

    for (label, exact_json, expected_code) in cases {
        let app = TempApp::new(label);
        app.write_package_json(&["@fixture/bad"]);
        app.add_package("@fixture/bad", exact_json, Some("pub struct Bad;"));
        let err = native_slots(app.path()).expect_err("malformed declaration must be refused");
        assert!(
            err.contains(expected_code),
            "case {label}: expected {expected_code}, got: {err}"
        );
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn host_triple() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        "x86_64-unknown-linux-gnu"
    }
}

#[test]
fn real_prebuilt_cdylib_fixture_stages_verifies_links_and_executes() {
    let app = TempApp::new("real-cdylib");
    let triple = host_triple();
    let pkg_dir = app.path().join("node_modules/@fixture/probe-store");
    let prebuilt_dir = pkg_dir.join("prebuilt");
    std::fs::create_dir_all(&prebuilt_dir).expect("create prebuilt dir");

    let lib_c = app.path().join("probe_store.c");
    std::fs::write(
        &lib_c,
        "#include <stdint.h>\nint32_t probe_store_ping(void) { return 42; }\n",
    )
    .expect("write C library source");
    let lib_filename = library_filename("probe_store", triple);
    let built_lib = prebuilt_dir.join(&lib_filename);

    let mut cc = Command::new("cc");
    #[cfg(target_os = "macos")]
    {
        cc.args(["-dynamiclib", "-install_name"])
            .arg(format!("@rpath/{lib_filename}"));
    }
    #[cfg(not(target_os = "macos"))]
    {
        cc.args(["-shared", "-fPIC"]);
    }
    let cc_out = cc
        .arg(&lib_c)
        .arg("-o")
        .arg(&built_lib)
        .output()
        .expect("invoke system C compiler for cdylib fixture");
    assert!(
        cc_out.status.success(),
        "failed to compile fixture cdylib: {}",
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let lib_bytes = std::fs::read(&built_lib).expect("read compiled fixture cdylib");
    let lib_sha = sha256_hex(&lib_bytes);

    app.write_package_json(&["@fixture/probe-store"]);
    app.add_package(
        "@fixture/probe-store",
        json!({
            "native": {
                "rust": "src/lib.rs",
                "class": "ProbeStore",
                "link": "probe_store",
                "prewarmSafe": false,
                "library": {
                    triple: {
                        "url": format!("file://{}", built_lib.display()),
                        "sha256": lib_sha,
                    }
                }
            }
        }),
        Some("pub struct ProbeStore;"),
    );

    assert!(native_lifecycle_required(app.path()).expect("lifecycle check"));
    let stage_dir = app.path().join("staged-libs");
    let staged = stage_native_libraries(app.path(), triple, &stage_dir, None)
        .expect("verified fixture cdylib should stage");
    assert!(staged.requires_lifecycle());
    assert_eq!(staged.libraries.len(), 1);
    assert_eq!(staged.libraries[0].path, stage_dir.join(&lib_filename));

    // Link and run a tiny driver binary against the staged dynamic library.
    let main_c = app.path().join("driver.c");
    std::fs::write(
        &main_c,
        "#include <stdint.h>\nextern int32_t probe_store_ping(void);\nint main(void) { return probe_store_ping() == 42 ? 0 : 1; }\n",
    )
    .expect("write driver source");
    let driver_bin = app.path().join("driver");
    let link_args = staged.cc_link_args(Some(stage_dir.to_str().expect("utf8 stage dir")));
    let link_out = Command::new("cc")
        .arg(&main_c)
        .args(&link_args)
        .arg("-o")
        .arg(&driver_bin)
        .output()
        .expect("link driver binary");
    assert!(
        link_out.status.success(),
        "failed to link driver against staged cdylib: {}",
        String::from_utf8_lossy(&link_out.stderr)
    );
    let run_out = Command::new(&driver_bin)
        .output()
        .expect("execute driver binary");
    assert!(
        run_out.status.success(),
        "linked driver did not receive probe_store_ping() == 42"
    );

    // Flipping one byte refuses with bake-native-sha256-mismatch.
    let mut tampered = lib_bytes.clone();
    tampered[0] ^= 0xff;
    std::fs::write(&built_lib, &tampered).expect("write tampered dylib");
    let mismatch = stage_native_libraries(app.path(), triple, &stage_dir, None)
        .expect_err("tampered dylib must be refused");
    assert!(
        mismatch.contains("bake-native-sha256-mismatch"),
        "expected bake-native-sha256-mismatch, got: {mismatch}"
    );
}

#[test]
fn staging_enforces_cache_miss_refusal_cache_hit_and_path_confinement() {
    let app = TempApp::new("stage-policy");
    let payload = b"cached-prebuilt-library-bytes";
    let sha = sha256_hex(payload);
    let triple = "aarch64-apple-ios";
    app.write_package_json(&["@fixture/remote"]);
    app.add_package(
        "@fixture/remote",
        json!({
            "native": {
                "rust": "src/lib.rs",
                "class": "RemoteStore",
                "link": "remote_store",
                "library": {
                    triple: {
                        "url": "https://artifacts.example.test/libremote_store.dylib",
                        "sha256": sha,
                    }
                }
            }
        }),
        Some("pub struct RemoteStore;"),
    );
    let stage_dir = app.path().join("stage");
    let cache_dir = app.path().join("cache");

    // Uncached remote URL refuses visibly instead of silently fetching.
    let miss = stage_native_libraries(app.path(), triple, &stage_dir, Some(&cache_dir))
        .expect_err("uncached remote artifact must refuse");
    assert!(
        miss.contains("bake-native-library-fetch"),
        "expected bake-native-library-fetch, got: {miss}"
    );

    // Populating the SHA-256 keyed cache succeeds and stages the file.
    let cached_file = cache_dir.join(&sha).join("libremote_store.dylib");
    std::fs::create_dir_all(cached_file.parent().unwrap()).expect("create cache entry");
    std::fs::write(&cached_file, payload).expect("write cached payload");
    let staged = stage_native_libraries(app.path(), triple, &stage_dir, Some(&cache_dir))
        .expect("cached artifact with matching sha256 should stage");
    assert_eq!(staged.libraries.len(), 1);
    assert_eq!(
        std::fs::read(&staged.libraries[0].path).expect("read staged"),
        payload
    );

    // Relative path traversal outside package root is refused.
    let escape_app = TempApp::new("stage-escape");
    escape_app.write_package_json(&["@fixture/escape"]);
    escape_app.add_package(
        "@fixture/escape",
        json!({
            "native": {
                "rust": "src/lib.rs",
                "class": "EscapeStore",
                "link": "escape_store",
                "library": {
                    triple: {
                        "url": "../../outside.dylib",
                        "sha256": sha,
                    }
                }
            }
        }),
        Some("pub struct EscapeStore;"),
    );
    let err = stage_native_libraries(
        escape_app.path(),
        triple,
        &escape_app.path().join("s"),
        None,
    )
    .expect_err("relative parent traversal must be refused");
    assert!(
        err.contains("bake-native-library-path"),
        "expected bake-native-library-path, got: {err}"
    );
}
