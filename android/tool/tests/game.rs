//! The game package built with the installed SDK (LLP 1183.014 N11, N13): Drift's and Grey
//! Box's Vulkan bundles baked, `libexact_surface.so` linked for Android, the Activity
//! compiled, and the package aligned, signed and verified, then verified again as published.
//! Two builds sign with the one kept development key, so the second installs over the first.

use exact_android_tool::{build_game_with_key, game_signer, verify_bundles, verify_game_apk};
use std::path::Path;
use std::time::Instant;

#[path = "fixtures/probe_schedule.rs"]
mod probe_schedule;

/// The bytes of the stored entry `name`, found by its local header.
fn stored(apk: &[u8], name: &str) -> Vec<u8> {
    let half = |at: usize| u16::from_le_bytes([apk[at], apk[at + 1]]) as usize;
    let mut at = 0;
    while apk[at..].starts_with(b"PK\x03\x04") {
        let size = u32::from_le_bytes(apk[at + 18..at + 22].try_into().unwrap()) as usize;
        let data = at + 30 + half(at + 26) + half(at + 28);
        if &apk[at + 30..at + 30 + half(at + 26)] == name.as_bytes() {
            assert_eq!(half(at + 8), 0, "{name} is stored");
            return apk[data..data + size].to_vec();
        }
        at = data + size;
    }
    panic!("the game APK has no {name}");
}

#[test]
#[ignore = "requires the Android SDK, NDK, JDK, and SPIRV-Tools 2025.1 as EXACT_SPIRV_VAL or spirv-val"]
fn hourly_builds_and_verifies_the_game_apk() {
    let directory = tempfile::tempdir().unwrap();
    let keystore = directory.path().join("keys/game-development.p12");
    let mut signers = vec![];
    for build in ["first", "second"] {
        let output = directory.path().join(build);
        let started = Instant::now();
        let sizes = build_game_with_key(&output, &keystore).unwrap();
        let apk = output.join("game.apk");
        assert_eq!(verify_game_apk(&apk).unwrap(), sizes);
        assert_eq!(std::fs::metadata(&apk).unwrap().len(), sizes.apk);
        assert!(sizes.library > 0 && sizes.dex > 0 && sizes.shaders.iter().all(|&b| b > 0));
        signers.push(game_signer(&apk).unwrap());
        println!("{build} game.apk {sizes:?} in {:.1?}", started.elapsed());
    }
    assert_eq!(signers[0], signers[1], "both builds sign with the kept key");
    println!("signer certificate SHA-256 {}", signers[0]);
    host_refuses_seeded_bundles(&directory.path().join("first/game.apk"));
}

/// The host's decode, run on the published package's own bundles, refuses a seal broken past
/// the manifest's framing and another game's bundle, naming the bundle.
fn host_refuses_seeded_bundles(apk: &Path) {
    let bytes = std::fs::read(apk).unwrap();
    let seeds = tempfile::tempdir().unwrap();
    let drift = stored(&bytes, "assets/drift.shaders");
    let greybox = stored(&bytes, "assets/greybox.shaders");
    let unsealed = seeds.path().join("unsealed/drift.shaders");
    let swapped = seeds.path().join("swapped/greybox.shaders");
    let mut broken = drift.clone();
    *broken.last_mut().unwrap() ^= 1;
    for (path, bytes) in [(&unsealed, &broken), (&swapped, &drift)] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let kept = seeds.path().join("greybox.shaders");
    std::fs::write(&kept, greybox).unwrap();
    verify_bundles(std::slice::from_ref(&kept)).unwrap();
    for (seed, why) in [
        (&unsealed, ""),
        (&swapped, "its key table is not the game's"),
    ] {
        let error = verify_bundles(std::slice::from_ref(seed)).unwrap_err();
        let named = format!("{}: {why}", seed.display());
        assert!(error.contains(&named), "{error}");
        println!(
            "{}",
            error.lines().rev().find(|l| l.contains(&named)).unwrap()
        );
    }
}
