#![cfg(all(windows, target_arch = "x86_64"))]

use exact_toolchain::{
    catalog::{build_signed_catalog, VerifiedCatalog, PAGE_LIMIT},
    cohort::{CatalogReleasePin, CatalogReleaseStatus},
    pack_component_verified,
    release::unix_time,
    Component, Pack, Packed, TARGET,
};
use exact_trust::{
    encode_envelope, key_id, serialize_root, serialize_targets, sha256_bytes, sha256_hex,
    FreshnessPolicy, PublicKeyEntry, RoleKeys, RootMetadata, SignatureEntry, TargetsMetadata,
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

const BOOTSTRAP: &str = env!("CARGO_BIN_EXE_exact-bootstrap");

fn launcher(home: &Path) -> Command {
    let mut cmd = Command::new(home.join("exact-bootstrap.exe"));
    cmd.current_dir(home)
        .env_clear()
        .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
        .env("USERPROFILE", home)
        .env("TEMP", home)
        .env("TMP", home)
        .env("PATH", "");
    cmd
}

fn role(key: &Ed25519KeyPair) -> RoleKeys {
    let public_key = key.public_key().as_ref().try_into().unwrap();
    RoleKeys {
        threshold: 1,
        keys: vec![PublicKeyEntry {
            key_id: key_id(&public_key),
            public_key,
        }],
    }
}

fn signed(payload: String, key: &Ed25519KeyPair) -> String {
    encode_envelope(
        &payload,
        &[SignatureEntry {
            key_id: key_id(key.public_key().as_ref().try_into().unwrap()),
            signature: key.sign(payload.as_bytes()).as_ref().try_into().unwrap(),
        }],
    )
}

fn signed_pin(home: &Path, pack: &Pack, packed: &Packed) -> String {
    let root_key = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
    let targets_key = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap();
    let now = unix_time().unwrap();
    let root = RootMetadata {
        domain: "exact.example".into(),
        channel: "beta".into(),
        version: 1,
        issued_at: now - 60,
        expires_at: now + 7200,
        freshness: FreshnessPolicy::SignedHead { max_age_secs: 3600 },
        max_targets_validity: 3600,
        root: role(&root_key),
        targets: role(&targets_key),
        timestamp: RoleKeys {
            threshold: 0,
            keys: vec![],
        },
    };
    let anchor = home.join("trusted root.txt");
    fs::write(&anchor, signed(serialize_root(&root), &root_key)).unwrap();
    let record = serde_json::to_vec(&serde_json::json!({
        "commit": pack.commit, "target": TARGET, "hash": packed.hash,
        "archive_bytes": packed.archive_bytes, "parts": {}
    }))
    .unwrap();
    let archive = fs::read(pack.origin.join(format!("{}.tar.gz", packed.hash))).unwrap();
    let targets = TargetsMetadata {
        domain: root.domain.clone(),
        channel: root.channel.clone(),
        sequence: 1,
        issued_at: now,
        expires_at: now + 3600,
        target: TARGET.into(),
        commit: pack.commit.clone(),
        manifest_sha256: sha256_bytes(&record),
        manifest_bytes: record.len() as u64,
        core_sha256: Some(sha256_bytes(&archive)),
        qualification_sha256: None,
    };
    let targets = signed(serialize_targets(&targets), &targets_key);
    let row = CatalogReleasePin {
        sequence: 1,
        signed_at: now,
        commit: pack.commit.clone(),
        version: None,
        status: CatalogReleaseStatus::Active,
        record_sha256: sha256_hex(&record),
        core_sha256: packed.hash.clone(),
        core_bytes: packed.archive_bytes,
        parts: BTreeMap::new(),
    };
    let catalog = build_signed_catalog(
        std::slice::from_ref(&row),
        &root,
        targets.as_bytes(),
        &[&targets_key],
    )
    .unwrap();
    let trust = pack.origin.join("trust");
    fs::create_dir(&trust).unwrap();
    fs::write(trust.join("targets.txt"), targets).unwrap();
    let list = || {
        launcher(home)
            .args(["--releases", "--airgapped-origin", "--json"])
            .arg(&pack.origin)
            .arg(&anchor)
            .output()
            .unwrap()
    };
    let path = trust.join("catalog.txt");
    let mut invalid =
        exact_trust::parse_envelope(&catalog.head_bytes, "catalog", PAGE_LIMIT).unwrap();
    invalid.signatures[0].signature[0] ^= 1;
    fs::write(&path, encode_envelope(invalid.payload, &invalid.signatures)).unwrap();
    let refused = list();
    assert_eq!(refused.status.code(), Some(3));
    assert!(refused.stdout.is_empty());
    let reason = String::from_utf8_lossy(&refused.stderr);
    assert!(
        reason.starts_with("toolchain.trust-refused:")
            && reason.contains("catalog signature threshold"),
        "{reason}"
    );
    fs::write(&path, catalog.head_bytes).unwrap();
    let output = list();
    assert!(output.status.success(), "{output:?}");
    let verified: VerifiedCatalog = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verified.target, TARGET);
    assert_eq!(verified.releases, [row]);
    verified.releases[0].core_sha256.clone()
}

#[test]
fn pinned_launch_reuses_and_restamps_the_installed_windows_tree() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("sample app");
    let cache = temp.path().join("local cache");
    let pack = Pack {
        directory: temp.path().join("bundle"),
        origin: temp.path().join("origin"),
        commit: "b".repeat(40),
        target: TARGET.into(),
    };
    fs::create_dir(&app).unwrap();
    fs::create_dir_all(pack.directory.join("bin")).unwrap();
    // Use a real PE payload whose target command identifies the child.
    fs::copy(BOOTSTRAP, pack.directory.join("bin/exact.exe")).unwrap();
    fs::write(pack.directory.join("data"), b"payload").unwrap();
    let packed = pack_component_verified(&pack, Component::Core, BTreeMap::new()).unwrap();
    fs::copy(BOOTSTRAP, temp.path().join("exact-bootstrap.exe")).unwrap();
    let hash = signed_pin(temp.path(), &pack, &packed);
    assert!(!cache.exists());
    let pin = serde_json::json!({"toolchain":format!("sha256:{hash}")});
    fs::write(app.join("app.json"), pin.to_string()).unwrap();
    let bootstrap = || {
        let mut command = launcher(temp.path());
        command
            .arg(&app)
            .arg(&pack.origin)
            .arg(&cache)
            .arg("--airgapped-origin");
        command
    };
    let launch = |verify| {
        let mut command = bootstrap();
        if verify {
            command.arg("--verify");
        }
        let output = command
            .args(["--", "target"])
            .env("EXACT_TOOLCHAIN_WORK_COUNTS", "1")
            .output()
            .unwrap();
        let log = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{log}");
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), TARGET);
        log
    };
    let archive = pack.origin.join(format!("{hash}.tar.gz"));
    let original = fs::read(&archive).unwrap();
    fs::write(&archive, b"wrong archive").unwrap();
    let refused = bootstrap().args(["--", "target"]).output().unwrap();
    assert_eq!(refused.status.code(), Some(3));
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).starts_with("toolchain.hash-mismatch:"));
    assert!(!cache.join(&hash).exists());
    fs::write(archive, original).unwrap();

    let cold = launch(false);
    assert!(
        cold.contains(&format!("fetched_bytes={}", packed.archive_bytes)),
        "{cold}"
    );
    let warm = launch(false);
    assert!(warm.contains("fetched_bytes=0"), "{warm}");
    assert!(!warm.contains("toolchain-hash installed"), "{warm}");
    let entry = cache.join(&packed.hash);
    let marker = || fs::read(entry.join(".complete.json")).unwrap();
    let before = marker();
    let data = entry.join("data");
    let replacement = temp.path().join("restored");
    fs::copy(&data, &replacement).unwrap();
    fs::rename(replacement, &data).unwrap();
    let restored = launch(false);
    assert!(restored.contains("fetched_bytes=0"), "{restored}");
    assert_ne!(before, marker());
    let after = marker();
    assert!(!launch(false).contains("toolchain-hash installed"));
    assert!(launch(true).contains("fetched_bytes=0"));
    assert_eq!(after, marker());

    let child = bootstrap().args(["--", "unknown"]).output().unwrap();
    assert_eq!(child.status.code(), Some(3));
    let stderr = String::from_utf8(child.stderr).unwrap();
    assert!(
        stderr.contains("fetched_bytes=0") && stderr.contains("toolchain.usage"),
        "{stderr}"
    );
}

#[test]
fn unsupported_update_leaves_the_pin_and_cache_alone() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    let cache = root.path().join("cache");
    fs::create_dir(&app).unwrap();
    let pin = app.join("app.json");
    fs::write(&pin, b"{}").unwrap();
    let output = Command::new(BOOTSTRAP)
        .arg(&app)
        .arg(root.path().join("origin"))
        .arg(&cache)
        .args(["--airgapped-origin", "--", "update"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("toolchain.unsupported-host"), "{stderr}");
    assert_eq!(fs::read(pin).unwrap(), b"{}");
    assert!(!cache.exists());
}
