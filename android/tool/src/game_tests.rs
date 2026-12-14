use crate::game::{
    defines, keep_key, keystore_path, manifest, not_the_package, shader_bundle, signer,
    surface_links, verify_game, GameSizes, Tools,
};
use crate::tests::{elf, manifest_tree, zip};
use crate::{activity, Product, Result};
use sha2::{Digest, Sha256};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::{fs, path::Path, path::PathBuf};

const LIBRARY: &str = "lib/arm64-v8a/libexact_surface.so";
const DRIFT: &str = "assets/drift.shaders";
const GREYBOX: &str = "assets/greybox.shaders";
const ACTIVITY: &str = "dev.exact.shell.ExactSurfaceActivity";
/// Where the manifest begins in `bundle`'s bytes, after its one-row key table.
const MANIFEST: usize = 72;

/// A bundle's framing: a one-row key table, then a Vulkan manifest: its magic, an ABI, one
/// entry and a body.
fn bundle(body: &[u8]) -> Vec<u8> {
    let mut bytes = b"EXGSKEY1".to_vec();
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(4u32.to_le_bytes());
    bytes.extend(b"rect");
    bytes.extend(2u32.to_le_bytes());
    bytes.extend([7u8; 8]);
    bytes.extend([9u8; 40]);
    bytes.extend(b"EXVKMNF1");
    bytes.extend(6u64.to_le_bytes());
    bytes.extend(b"vulkan");
    bytes.extend(1u64.to_le_bytes());
    bytes.extend(body);
    bytes
}

/// A DEX file whose one class definition is `class`.
fn dex(class: &str) -> Vec<u8> {
    let descriptor = format!("L{};", class.replace('.', "/"));
    let mut bytes = b"dex\n035\0".to_vec();
    bytes.resize(0x70, 0);
    // One string, one type and one class, each table after the last.
    for (at, value) in [
        (0x24, 0x70),
        (0x28, 0x1234_5678),
        (0x38, 1),
        (0x3c, 0x70),
        (0x40, 1),
        (0x44, 0x74),
        (0x60, 1),
        (0x64, 0x78),
    ] {
        bytes[at..at + 4].copy_from_slice(&u32::to_le_bytes(value));
    }
    bytes.extend(0x98u32.to_le_bytes());
    bytes.extend(0u32.to_le_bytes());
    bytes.extend([0; 32]);
    bytes.push(descriptor.len() as u8);
    bytes.extend(descriptor.as_bytes());
    bytes.push(0);
    let len = bytes.len() as u32;
    bytes[0x20..0x24].copy_from_slice(&len.to_le_bytes());
    bytes
}

fn package(omit: &str, replace: &[(&str, &[u8])]) -> Vec<u8> {
    stored_package(omit, replace, "")
}

/// The package with `deflated`'s entry compressed.
fn stored_package(omit: &str, replace: &[(&str, &[u8])], deflated: &str) -> Vec<u8> {
    let (library, classes) = (elf(16384), dex(ACTIVITY));
    let (drift, greybox) = (bundle(b"drift"), bundle(b"grey box"));
    let entries: Vec<(&str, &[u8], u16)> = [
        ("AndroidManifest.xml", &b"manifest"[..]),
        ("resources.arsc", b"resource table"),
        ("classes.dex", &classes),
        (LIBRARY, &library),
        (DRIFT, &drift),
        (GREYBOX, &greybox),
    ]
    .into_iter()
    .filter(|(name, _)| *name != omit)
    .map(|(name, bytes)| {
        let bytes = replace
            .iter()
            .find(|(replaced, _)| *replaced == name)
            .map_or(bytes, |(_, bytes)| *bytes);
        (name, bytes, if name == deflated { 8 } else { 0 })
    })
    .collect();
    zip(&entries, true, None)
}

const PLATFORM_LINKS: &str =
    " 0x0000000000000001 (NEEDED)             Shared library: [libandroid.so]\n";

/// The SDK's readings of a package, as the tools print them.
struct Fake {
    badge: String,
    exports: &'static str,
    dynamic: &'static str,
    bundles: Option<&'static str>,
    tree: String,
}

/// The manifest tree the pinned aapt2 prints, its Activity asking `screenOrientation` as
/// the value given, or asking nothing.
fn game_tree(orientation: Option<u32>) -> String {
    let mut tree = manifest_tree("false");
    if let Some(value) = orientation {
        tree.push_str(&format!(
            "            A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)={value}\n"
        ));
    }
    tree
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            badge: "package: name='com.exact.game' versionCode='1'\nminSdkVersion:'33'\n\
                    targetSdkVersion:'35'\nuses-feature: name='android.hardware.vulkan.version'\n\
                    launchable-activity: name='dev.exact.shell.ExactSurfaceActivity' label=''\n"
                .into(),
            exports: "JNI_OnLoad T 1c000 40\n",
            dynamic: PLATFORM_LINKS,
            bundles: None,
            tree: game_tree(Some(5)),
        }
    }
}

impl Tools for Fake {
    fn inspect(&self) -> Result<(String, String)> {
        Ok((self.badge.clone(), self.tree.clone()))
    }

    fn links(&self, library: &[u8]) -> Result<(String, String)> {
        assert_eq!(library, elf(16384), "the stored library is read");
        Ok((self.exports.into(), self.dynamic.into()))
    }

    fn bundles(&self, shaders: [(&str, &[u8]); 2]) -> Result<()> {
        assert_eq!(
            shaders,
            [
                (DRIFT, &bundle(b"drift")[..]),
                (GREYBOX, &bundle(b"grey box"))
            ]
        );
        self.bundles.map_or(Ok(()), |refusal| Err(refusal.into()))
    }
}

fn refused_by(bytes: &[u8], tools: &Fake, reason: &str) {
    let error = verify_game(bytes, tools).unwrap_err();
    assert!(error.contains(reason), "{error}");
    println!("{error}");
}

fn refused(bytes: &[u8], reason: &str) {
    refused_by(bytes, &Fake::default(), reason);
}

#[test]
fn the_game_manifest_launches_the_surface_activity_and_hello_keeps_its_own() {
    let game = manifest();
    for part in [
        r#"package="com.exact.game""#,
        r#"<activity android:name="dev.exact.shell.ExactSurfaceActivity" android:exported="true""#,
        "android.intent.category.LAUNCHER",
        r#"android:name="android.hardware.vulkan.version" android:version="0x401000""#,
        r#"android:extractNativeLibs="false""#,
        r#"android:minSdkVersion="33""#,
        r#"android:targetSdkVersion="35""#,
        r#"android:screenOrientation="nosensor""#,
    ] {
        assert!(game.contains(part), "{part}");
    }
    assert!(!game.contains("uses-permission") && !game.contains("debuggable"));
    let hello = activity::manifest(Product::Hello, &[]).unwrap();
    assert!(!hello.contains("ExactSurfaceActivity") && !hello.contains("vulkan"));
    assert_eq!(
        format!("{:x}", Sha256::digest(hello)),
        "4400687d1333de75495bb8a3605a7196ab8edcfc0c71ca736e9a88eac22e8529",
        "Hello's manifest bytes changed"
    );
}

/// A sensor turns the phone, so the surface's transform is not the identity and the
/// executor presents nothing (LLP 1183.014 N7): an Activity that asks no orientation, or
/// any but the natural one, is refused by name.
#[test]
fn seeded_an_activity_the_sensor_turns_is_refused_by_name() {
    // aapt2's values: unspecified -1, landscape 0, portrait 1, user 2, sensor 4, fullSensor 10.
    let mut trees: Vec<_> = [None, Some(0), Some(1), Some(2), Some(4), Some(10)]
        .into_iter()
        .map(game_tree)
        .collect();
    // The orientation on the application, not on its Activity.
    trees.push(manifest_tree("false").replace(
        "          E: activity (line=4)\n",
        "        A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)=5\n          E: activity (line=4)\n",
    ));
    // A second Activity alongside the launcher: an earlier non-launcher with nosensor cannot
    // hide a rotating launcher, and a second Activity with sensor cannot slip past a nosensor launcher.
    trees.push(manifest_tree("false").replace(
        "          E: activity (line=4)\n",
        "          E: activity (line=3)\n            A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)=5\n          E: activity (line=4)\n            A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)=4\n",
    ));
    trees.push(game_tree(Some(5)).replace(
        "          E: activity (line=4)\n",
        "          E: activity (line=3)\n            A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)=4\n          E: activity (line=4)\n",
    ));
    trees.push(game_tree(Some(5)).replace(
        "          E: activity (line=4)\n",
        "          E: activity (line=3)\n            A: http://schemas.android.com/apk/res/android:screenOrientation(0x0101001e)=5\n          E: activity (line=4)\n",
    ));
    assert_ne!(
        trees[6],
        manifest_tree("false"),
        "the seed's anchor matched"
    );
    for tree in trees {
        let tools = Fake {
            tree,
            ..Fake::default()
        };
        refused_by(
            &package("", &[]),
            &tools,
            r#"the game's Activity must ask android:screenOrientation="nosensor""#,
        );
    }
}

#[test]
fn verifies_the_game_package_and_accounts_for_all_bytes() {
    let bytes = package("", &[]);
    let sizes = verify_game(&bytes, &Fake::default()).unwrap();
    let parts = sizes.library + sizes.dex + sizes.resources + sizes.signature;
    assert_eq!(
        parts + sizes.shaders.iter().sum::<u64>() + sizes.zip_overhead,
        sizes.apk
    );
    assert_eq!(
        sizes.shaders,
        [
            bundle(b"drift").len() as u64,
            bundle(b"grey box").len() as u64
        ]
    );
    assert_ne!(sizes, GameSizes::default());
}

#[test]
fn seeded_missing_shader_bundle_is_refused_by_name() {
    for asset in [DRIFT, GREYBOX] {
        refused(
            &package(asset, &[]),
            &format!("the game APK has no {asset}"),
        );
    }
}

#[test]
fn seeded_corrupt_shader_bundle_is_refused_by_name() {
    let mut magic = bundle(b"drift");
    magic[0] ^= 1;
    let mut manifest = bundle(b"drift");
    manifest[MANIFEST] ^= 1;
    let truncated = bundle(b"")[..40].to_vec();
    let empty = [
        &b"EXGSKEY1"[..],
        &0u32.to_le_bytes(),
        &bundle(b"body")[MANIFEST..],
    ]
    .concat();
    let mut entries = bundle(b"body");
    entries[MANIFEST + 22..MANIFEST + 30].fill(0);
    for corrupt in [magic, manifest, truncated, empty, entries] {
        refused(
            &package("", &[(DRIFT, &corrupt)]),
            &format!("{DRIFT} is not a baked Vulkan bundle"),
        );
    }
    assert!(shader_bundle(GREYBOX, &bundle(b"x")).is_ok());
}

#[test]
fn seeded_missing_or_misaligned_surface_library_is_refused_by_name() {
    refused(
        &package(LIBRARY, &[]),
        &format!("the game APK has no {LIBRARY}"),
    );
    let misaligned = elf(4096);
    refused(
        &package("", &[(LIBRARY, &misaligned)]),
        &format!("{LIBRARY}: PT_LOAD #1 has invalid bounds or 16 KiB alignment"),
    );
}

#[test]
fn seeded_hello_entry_or_permission_in_the_game_package_is_refused() {
    let classes = dex(ACTIVITY);
    let plan = zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"resource table", 0),
            ("classes.dex", &classes, 0),
            ("assets/hello.plan", b"plan", 0),
        ],
        true,
        None,
    );
    refused(&plan, "unexpected game APK entry assets/hello.plan");
    let mut asking = Fake::default();
    asking.badge += "uses-permission: name='android.permission.INTERNET'\n";
    refused_by(&package("", &[]), &asking, "android.permission.INTERNET");
}

#[test]
fn seeded_surface_link_outside_the_platform_is_refused() {
    let exports = "JNI_OnLoad T 1c000 40\n";
    let dynamic = |library: &str| {
        format!(
            " 0x0000000000000001 (NEEDED)             Shared library: [libandroid.so]\n \
             0x0000000000000001 (NEEDED)             Shared library: [{library}]\n"
        )
    };
    surface_links(exports, &dynamic("libvulkan.so")).unwrap();
    let error = surface_links(exports, &dynamic("libc++_shared.so")).unwrap_err();
    assert!(error.contains("needs libc++_shared.so"), "{error}");
    let error = surface_links(
        "JNI_OnLoad T 1c000 40\nrust_eh_personality T 2 2\n",
        &dynamic("libc.so"),
    )
    .unwrap_err();
    assert!(error.contains("expected only JNI_OnLoad"), "{error}");
}

#[test]
fn seeded_manifest_truncated_after_its_magic_is_refused_by_name() {
    for (asset, body) in [(DRIFT, &b"drift"[..]), (GREYBOX, b"grey box")] {
        let truncated = &bundle(body)[..MANIFEST + 9];
        assert!(truncated.ends_with(b"EXVKMNF1\x06"));
        refused(
            &package("", &[(asset, truncated)]),
            &format!("{asset} is not a baked Vulkan bundle"),
        );
    }
}

#[test]
fn seeded_bundle_the_host_refuses_is_refused_by_name() {
    let tools = Fake {
        bundles: Some("drift.shaders: its key table is not the game's; fix: rebake it"),
        ..Fake::default()
    };
    refused_by(&package("", &[]), &tools, "drift.shaders: its key table");
}

#[test]
fn seeded_empty_or_foreign_classes_dex_is_refused() {
    defines(&dex(ACTIVITY), ACTIVITY).unwrap();
    let reason = format!("classes.dex is not a DEX file that defines {ACTIVITY}");
    let foreign = dex("dev.exact.shell.OtherActivity");
    let mut magic = dex(ACTIVITY);
    magic[0] ^= 1;
    let truncated = &dex(ACTIVITY)[..0x90];
    for classes in [&b""[..], &foreign, &magic, truncated] {
        refused(&package("", &[("classes.dex", classes)]), &reason);
    }
}

#[test]
fn seeded_compressed_library_or_bundle_is_refused_by_name() {
    for name in [LIBRARY, DRIFT, GREYBOX] {
        refused(
            &stored_package("", &[], name),
            &format!("{name} must be stored"),
        );
    }
}

#[test]
fn seeded_stored_library_without_its_loader_entry_or_needs_is_refused() {
    let unexported = Fake {
        exports: "rust_eh_personality T 2 2\n",
        ..Fake::default()
    };
    refused_by(&package("", &[]), &unexported, "expected only JNI_OnLoad");
    let unlinked = Fake {
        dynamic: " 0x000000000000000e (SONAME)             Library soname: [libexact_surface.so]\n",
        ..Fake::default()
    };
    refused_by(&package("", &[]), &unlinked, "names no needed library");
    let error = surface_links("JNI_OnLoad T 1c000 40\n", "").unwrap_err();
    assert!(
        error.contains(&format!("{LIBRARY} names no needed library")),
        "{error}"
    );
}

#[test]
fn seeded_game_target_other_than_api_35_is_refused() {
    let mut hello_target = Fake::default();
    hello_target.badge = hello_target.badge.replace("'35'", "'36'");
    refused_by(&package("", &[]), &hello_target, "targetSdk must be 35");
}

#[test]
fn the_game_key_is_named_once_and_kept_outside_the_checkout() {
    let given = keystore_path(Some("/keys/game.p12".into()), None, None).unwrap();
    assert_eq!(given, PathBuf::from("/keys/game.p12"));
    let kept = keystore_path(None, Some("/srv/build".into()), Some("relative".into())).unwrap();
    assert!(kept.starts_with("/srv/build"), "{}", kept.display());
    assert!(kept.ends_with("exact/android/game-development.p12"));
    assert!(keystore_path(Some("".into()), None, None).is_err());
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_game_key_is_made_owner_only_and_kept_once() {
    let root = tempfile::tempdir().unwrap();
    let keystore = root.path().join("game.p12");
    let kept = keep_key(&keystore, |key| {
        assert_eq!(mode(key.parent().unwrap()), 0o700);
        fs::write(key, b"first").map_err(|error| error.to_string())
    })
    .unwrap();
    assert_eq!(kept, keystore);
    assert_eq!(mode(&keystore), 0o600);
    keep_key(&keystore, |key| {
        fs::write(key, b"second").map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(fs::read(&keystore).unwrap(), b"first");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn seeded_keystore_that_is_the_published_package_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("out");
    fs::create_dir(&out).unwrap();
    symlink(&out, root.path().join("link")).unwrap();
    let apk = out.join("game.apk");
    for spelling in [
        "out/game.apk",
        "out/GAME.APK",
        "out/../out/game.apk",
        "link/game.apk",
        "link/Game.Apk",
        "out/new/../game.apk",
        "out/new/../GAME.APK",
    ] {
        let keystore = root.path().join(spelling);
        let refusal = not_the_package(&keystore, &apk).unwrap_err();
        assert!(
            refusal.contains("is the game APK it signs"),
            "{spelling}: {refusal}"
        );
        assert!(
            !keystore.exists() && !out.join("new").exists(),
            "{spelling}"
        );
    }
    not_the_package(&out.join("game.p12"), &apk).unwrap();
    not_the_package(&root.path().join("game.apk"), &apk).unwrap();
}

#[test]
fn seeded_two_signers_or_none_are_refused() {
    let line = |name: &str, digest: &str| format!("{name} certificate SHA-256 digest: {digest}\n");
    let one = line("V3.0 Signer:", "ab12") + "V3.0 Signer: certificate SHA-1 digest: cd\n";
    assert_eq!(signer(&one).unwrap(), "ab12");
    let ranged = line(
        "Signer (minSdkVersion=33, maxSdkVersion=2147483647)",
        "ab12",
    );
    assert_eq!(signer(&(ranged.clone() + &one)).unwrap(), "ab12");
    for refused in [String::new(), ranged + &line("Signer #2", "ef34")] {
        let error = signer(&refused).unwrap_err();
        assert!(
            error.contains("must name one signer certificate"),
            "{error}"
        );
    }
}
