use super::*;
use exact_trust::sha256_hex;
use std::fs;
use std::path::{Path, PathBuf};

fn release(fixture: &Fixture, signed: &Signed) -> PathBuf {
    fixture
        .dir
        .path()
        .join("releases")
        .join(sha256_hex(&signed.manifest))
}

fn healthy(store: &mut Delivery, id: ReleaseId) {
    let attempt = boot(store, id);
    store.mark_first_pixel(attempt, 0).unwrap();
    store.mark_healthy(attempt, 30_000).unwrap();
}

fn asset(generation: &Generation) -> Vec<u8> {
    let mut bytes = Vec::new();
    generation
        .open_asset("plan")
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

#[cfg(unix)]
#[test]
fn symlinked_store_directories_refuse_publication_and_collection() {
    use std::os::unix::fs::symlink;

    for name in ["blobs", "releases"] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let bytes = b"payload";
        let signed = fixture.signed(1, &fixture.manifest(&[("plan", bytes)]));
        let id = store.stage_update(signed.input(), SCHEMA).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join(sha256_hex(b"outside"));
        if name == "releases" {
            fs::create_dir(&sentinel).unwrap();
            fs::write(sentinel.join("pin"), 0u64.to_le_bytes()).unwrap();
            fs::write(sentinel.join("payload"), b"outside").unwrap();
            fs::rename(
                fixture.dir.path().join(name),
                fixture.dir.path().join("local"),
            )
            .unwrap();
        } else {
            fs::write(&sentinel, b"outside").unwrap();
        }
        symlink(outside.path(), fixture.dir.path().join(name)).unwrap();
        let result = if name == "blobs" {
            store.stage_blob(id, blob(bytes).sha256, &bytes[..])
        } else {
            store
                .stage_update(fixture.signed(2, &fixture.manifest(&[])).input(), SCHEMA)
                .map(|_| ())
        };
        let collected = store.prune_unreferenced();
        let payload = if name == "releases" {
            sentinel.join("payload")
        } else {
            sentinel
        };
        assert_eq!(
            fs::read(payload).ok().as_deref(),
            Some(&b"outside"[..]),
            "collection must preserve external entries"
        );
        assert_eq!(
            fs::read_dir(outside.path()).unwrap().count(),
            1,
            "publication must leave external directories untouched"
        );
        assert!(result.is_err() && collected.is_err());
    }
}

#[test]
fn offline_binary_upgrade_fences_restored_older_trust() {
    use exact_trust::{key_id, PublicKeyEntry};
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let mut fixture = Fixture::new();
    let mut store = fixture.open();
    let active = fixture.install(&mut store, 2, &[("plan", b"active")]);
    let previous = fixture.trust();
    let mut older = fixture.open();
    let old = fixture.signed(3, &fixture.manifest(&[]));
    drop(store);

    fixture.root.version = 2;
    fixture.key = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let public_key = fixture.key.public_key().as_ref().try_into().unwrap();
    let key = PublicKeyEntry {
        key_id: key_id(&public_key),
        public_key,
    };
    fixture.root.root.keys = vec![key.clone()];
    fixture.root.targets.keys = vec![key.clone()];
    fixture.root.timestamp.keys = vec![key];
    let path = fixture.dir.path().join("trust.json");
    fs::remove_file(&path).unwrap();
    assert_eq!(
        fixture.open().begin_launch(SCHEMA).unwrap().active,
        ActiveRelease::Staged(active)
    );
    fs::write(&path, previous).unwrap();

    assert!(
        older.stage_update(old.input(), SCHEMA).is_err(),
        "the old binary must refuse trust below the accepted root"
    );
    let mut current = fixture.open();
    let refused = current.stage_update(old.input(), SCHEMA);
    assert!(matches!(
        refused,
        Err(Error::Trust(TrustError::InsufficientSignatures { .. }))
    ));
    current
        .stage_update(fixture.signed(3, &fixture.manifest(&[])).input(), SCHEMA)
        .unwrap();
    assert_eq!(
        current.select_launch().unwrap(),
        ActiveRelease::Staged(active)
    );
}

#[test]
fn collection_refuses_missing_manifests_for_each_durable_root() {
    for missing in ["active", "fallback", "staged"] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = fixture.signed(1, &fixture.manifest(&[("plan", b"fallback")]));
        let id = fixture.install(&mut store, 1, &[("plan", b"fallback")]);
        healthy(&mut store, id);
        let second = fixture.signed(2, &fixture.manifest(&[("plan", b"active")]));
        let id = fixture.install(&mut store, 2, &[("plan", b"active")]);
        let generation = store.open_generation(ActiveRelease::Staged(id)).unwrap();
        let stage = fixture.signed(3, &fixture.manifest(&[("plan", b"staged")]));
        let id = store.stage_update(stage.input(), SCHEMA).unwrap();
        store
            .stage_blob(id, blob(b"staged").sha256, &b"staged"[..])
            .unwrap();

        let signed = match missing {
            "active" => &second,
            "fallback" => &first,
            _ => &stage,
        };
        let entry = release(&fixture, signed);
        fs::rename(&entry, fixture.dir.path().join("missing-release")).unwrap();
        fs::write(fixture.blob_path(b"unreferenced"), b"unreferenced").unwrap();
        let record = fixture.record();
        let result = store.prune_unreferenced();
        for bytes in [
            b"fallback".as_slice(),
            b"active",
            b"staged",
            b"unreferenced",
        ] {
            assert_eq!(
                fs::read(fixture.blob_path(bytes)).ok().as_deref(),
                Some(bytes),
                "collection must preserve all blobs when a durable manifest is missing"
            );
        }
        assert!(result.is_err());
        assert_eq!(fixture.record(), record);
        assert_eq!(asset(&generation), b"active");
    }
}

#[test]
fn collection_requires_an_existing_exclusive_release_pin() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[("plan", b"pinned")]));
    let id = fixture.install(&mut store, 1, &[("plan", b"pinned")]);
    let generation = store.open_generation(ActiveRelease::Staged(id)).unwrap();
    fixture.install(&mut store, 2, &[("plan", b"active")]);
    let directory = release(&fixture, &signed);
    assert_eq!(store.prune_unreferenced().unwrap(), 0);
    fs::remove_file(directory.join("pin")).unwrap();
    let result = store.prune_unreferenced();
    assert!(
        directory.is_dir(),
        "collection must preserve releases when their pin is missing"
    );
    assert_eq!(asset(&generation), b"pinned");
    assert!(result.is_err());
}

fn sparse(path: &Path) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
}

#[test]
fn oversized_local_checkpoints_refuse_before_json() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[]));
    let id = store.stage_update(signed.input(), SCHEMA).unwrap();
    for name in ["stage.json", "trust.json"] {
        let path = fixture.dir.path().join(name);
        let saved = fs::read(&path).unwrap();
        let record = fixture.record();
        sparse(&path);
        let result = store.missing_blobs(id);
        assert!(
            matches!(result, Err(Error::Io(ref error)) if error.kind() == std::io::ErrorKind::InvalidData),
            "oversized local checkpoint must refuse before decoding JSON: {name}"
        );
        assert_eq!(fixture.record(), record);
        fs::write(path, saved).unwrap();
    }
}

#[test]
fn collection_refuses_forged_pin_lengths_for_roots_and_pinned_releases() {
    for retained in [true, false] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let signed = fixture.signed(1, &fixture.manifest(&[("plan", b"pinned")]));
        let id = fixture.install(&mut store, 1, &[("plan", b"pinned")]);
        let generation = store.open_generation(ActiveRelease::Staged(id)).unwrap();
        if !retained {
            fixture.install(&mut store, 2, &[("plan", b"active")]);
        }
        let directory = release(&fixture, &signed);
        let manifest = directory.join("manifest.json");
        sparse(&manifest);
        let len = fs::metadata(manifest).unwrap().len();
        fs::write(directory.join("pin"), len.to_le_bytes()).unwrap();
        fs::write(fixture.blob_path(b"unreferenced"), b"unreferenced").unwrap();
        assert!(
            matches!(store.prune_unreferenced(), Err(Error::ManifestLength)),
            "collection must refuse a manifest length supplied only by a forged pin"
        );
        assert_eq!(asset(&generation), b"pinned");
        assert!(fixture.blob_path(b"unreferenced").exists());
    }
}

#[cfg(unix)]
#[test]
fn symlinked_fallback_receipt_does_not_block_active_launch() {
    let mut fixture = Fixture::new();
    let mut store = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[]));
    let fallback = fixture.install(&mut store, 1, &[]);
    healthy(&mut store, fallback);
    let active = fixture.install(&mut store, 2, &[("plan", b"active")]);
    let receipt = release(&fixture, &signed).join("envelope.json");
    let outside = fixture.dir.path().join("receipt");
    fs::rename(&receipt, &outside).unwrap();
    std::os::unix::fs::symlink(outside, receipt).unwrap();
    drop(store);
    fixture.envelope.embedded_bundle_id = "next binary".into();
    let mut store = fixture.open();
    let launch = store.begin_launch(SCHEMA);
    assert_eq!(
        launch.as_ref().map(|launch| launch.active).ok(),
        Some(ActiveRelease::Staged(active)),
        "a symlinked fallback must be ineligible without blocking the active release"
    );
    let id = launch.unwrap().boot_id.unwrap();
    store.mark_first_pixel(id, 1).unwrap();
    assert_eq!(
        store.report_unhealthy(id, "rollback", SCHEMA, 2).unwrap(),
        ActiveRelease::Embedded
    );
}

#[test]
fn busy_backgrounding_preserves_the_live_launch_lease() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut other = fixture.open();
    let id = fixture.install(&mut store, 1, &[]);
    let attempt = boot(&mut store, id);
    let before = fixture.record();
    let lock = hold_exclusive(&fixture.dir.path().join("lock"));
    assert!(store.mark_backgrounded(attempt).is_err());
    assert_eq!(fixture.record(), before);
    drop(lock);
    assert_eq!(
        other.begin_launch(SCHEMA).unwrap().boot_id,
        None,
        "a refused background write must preserve the live lease"
    );
    store.mark_backgrounded(attempt).unwrap();
    assert!(other.begin_launch(SCHEMA).unwrap().boot_id.is_some());
}

#[test]
fn older_binary_launch_keeps_the_newer_activation_offline() {
    let mut fixture = Fixture::new();
    fixture.envelope.runtime_abi = 1;
    let mut older = fixture.open();
    fixture.envelope.runtime_abi = 2;
    let mut newer = fixture.open();
    let id = fixture.install(&mut newer, 1, &[("plan", b"newer")]);
    let before = fixture.record();
    let launch = older.begin_launch(SCHEMA).unwrap();
    assert_eq!(
        (launch.active, launch.boot_id),
        (ActiveRelease::Embedded, None)
    );
    assert_eq!(
        fixture.record(),
        before,
        "older ABI fallback must leave the durable activation intact"
    );
    assert_eq!(older.prune_unreferenced().unwrap(), 0);
    assert_eq!(
        newer.begin_launch(SCHEMA).unwrap().active,
        ActiveRelease::Staged(id)
    );
    assert_eq!(
        asset(&newer.open_generation(ActiveRelease::Staged(id)).unwrap()),
        b"newer"
    );
}

#[test]
fn migration_checks_recovery_content_at_commit() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut recovery = fixture.manifest(&[("plan", b"recovery")]);
    recovery.schema.max_read = SCHEMA + 1;
    let id = store
        .stage_update(fixture.signed(1, &recovery).input(), SCHEMA)
        .unwrap();
    store
        .stage_blob(id, blob(b"recovery").sha256, &b"recovery"[..])
        .unwrap();
    store.activate_at(id, SCHEMA, || Some(NOW)).unwrap();
    healthy(&mut store, id);

    let mut candidate = fixture.manifest(&[]);
    candidate.schema.max_read = SCHEMA + 1;
    candidate.schema.writes = SCHEMA + 1;
    let candidate = store
        .stage_update(fixture.signed(2, &candidate).input(), SCHEMA)
        .unwrap();
    let plan = fixture.blob_path(b"recovery");
    fs::remove_file(&plan).unwrap();
    let record = fixture.record();
    assert!(
        matches!(
            store.activate_at(candidate, SCHEMA, || Some(NOW)),
            Err(Error::Schema(_))
        ),
        "migration must refuse recovery whose plan is missing"
    );
    assert_eq!(fixture.record(), record);
    fs::write(plan, b"recovery").unwrap();
    store.activate_at(candidate, SCHEMA, || Some(NOW)).unwrap();
    assert_eq!(
        store.begin_launch(SCHEMA + 1).unwrap().active,
        ActiveRelease::Staged(candidate)
    );
}

#[test]
fn same_schema_activation_keeps_only_verified_recovery() {
    for damaged in ["plan", "manifest", "pin"] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let assets = [("plan", b"recovery".as_slice())];
        let recovery = fixture.install(&mut store, 1, &assets);
        healthy(&mut store, recovery);
        let candidate = store
            .stage_update(fixture.signed(2, &fixture.manifest(&[])).input(), SCHEMA)
            .unwrap();

        let signed = fixture.signed(1, &fixture.manifest(&assets));
        let directory = release(&fixture, &signed);
        match damaged {
            "plan" => fs::remove_file(fixture.blob_path(b"recovery")).unwrap(),
            "pin" => fs::remove_file(directory.join("pin")).unwrap(),
            _ => {
                let changed = fixture.manifest(&[("fake", b"recovery")]);
                let changed = serde_json::to_vec(&changed).unwrap();
                assert_eq!(changed.len(), signed.manifest.len());
                fs::write(directory.join("manifest.json"), changed).unwrap();
            }
        }
        store.activate_at(candidate, SCHEMA, || Some(NOW)).unwrap();
        let activated: serde_json::Value = serde_json::from_slice(&fixture.record()).unwrap();
        assert_eq!(
            activated.get("h"),
            Some(&serde_json::Value::Null),
            "activation must keep only openable recovery ({damaged})"
        );
        boot(&mut store, candidate);
        store = fixture.restart(store);
        boot(&mut store, candidate);
        store = fixture.restart(store);
        assert_demoted(&fixture, &mut store, candidate, "abnormal-exits");
    }
}

#[test]
fn suspend_resume_does_not_erase_a_prior_crash() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = fixture.install(&mut store, 1, &[("plan", b"active")]);
    boot(&mut store, id);
    store = fixture.restart(store);
    let launch = store.begin_launch(SCHEMA).unwrap();
    let generation = store.open_generation(launch.active).unwrap();
    let suspended = store.suspend(&launch, generation).unwrap();
    assert_eq!(asset(&store.resume(&suspended, SCHEMA).unwrap()), b"active");
    store = fixture.restart(store);
    assert_eq!(
        store.begin_launch(SCHEMA).unwrap().active,
        ActiveRelease::Embedded,
        "a resumed second crash must demote the release"
    );
    assert_eq!(store.quarantined().unwrap()[0].release, id);
}

#[test]
fn secondary_resume_rejects_an_activation_that_left_and_returned() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = fixture.install(&mut store, 1, &[("plan", b"first")]);
    healthy(&mut store, id);
    let mut secondary = fixture.open();
    let launch = secondary.begin_launch(SCHEMA).unwrap();
    assert_eq!(
        (launch.active, launch.boot_id),
        (ActiveRelease::Staged(id), None)
    );
    let generation = secondary.open_generation(launch.active).unwrap();
    let suspended = secondary.suspend(&launch, generation).unwrap();
    let next = fixture.install(&mut store, 2, &[("plan", b"second")]);
    let attempt = boot(&mut store, next);
    store.mark_first_pixel(attempt, 0).unwrap();
    assert_eq!(
        store
            .report_unhealthy(attempt, "rollback", SCHEMA, 1)
            .unwrap(),
        launch.active
    );
    let before = fixture.record();
    assert!(
        matches!(
            secondary.resume(&suspended, SCHEMA),
            Err(Error::StaleRelease)
        ),
        "secondary resume must refuse a superseded epoch even with the same release"
    );
    assert_eq!(fixture.record(), before);
}

#[test]
fn restaging_recovers_absent_and_corrupt_digest_index_entries() {
    for corrupt in [false, true] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let bytes = b"plan";
        let signed = fixture.signed(1, &fixture.manifest(&[("plan", bytes)]));
        let id = fixture.install(&mut store, 1, &[("plan", bytes)]);
        let index = release(&fixture, &signed).join(sha256_hex(bytes));
        fs::remove_file(fixture.blob_path(bytes)).unwrap();
        if corrupt {
            fs::write(&index, 0u64.to_le_bytes()).unwrap();
        } else {
            fs::remove_file(&index).unwrap();
        }
        assert_eq!(store.stage_update(signed.input(), SCHEMA).unwrap(), id);
        assert!(
            store.stage_blob(id, blob(bytes).sha256, &bytes[..]).is_ok(),
            "restaging must repair the digest index from the signed manifest"
        );
        assert_eq!(fs::read(index).unwrap(), (bytes.len() as u64).to_le_bytes());
        store.activate_at(id, SCHEMA, || Some(NOW)).unwrap();
        assert_eq!(
            asset(&store.open_generation(ActiveRelease::Staged(id)).unwrap()),
            bytes
        );
    }
}

#[test]
fn interrupted_bootstrap_can_finish_before_any_update_exists() {
    let fixture = Fixture::new();
    drop(fixture.open());
    let root = fixture.dir.path();
    // The initial trust write reached disk; the first boot record and commit marker did not.
    let trust = fixture.trust();
    fs::remove_file(root.join("initialized")).unwrap();
    fs::remove_file(root.join("record.json")).unwrap();
    let mut recovered = fixture.open();
    assert_eq!(fixture.trust(), trust);
    assert!(
        root.join("initialized").is_file(),
        "opening must finish an interrupted initial commit"
    );
    let id = fixture.install(&mut recovered, 1, &[]);
    assert_eq!(
        recovered.select_launch().unwrap(),
        ActiveRelease::Staged(id)
    );
}

#[test]
fn interrupted_bootstrap_requires_matching_trust_with_a_nonzero_time_floor() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let mut bootstrap = fixture.bootstrap();
    bootstrap.time_floor = fixture.root.issued_at;
    let open = |trust| {
        Delivery::open(
            root,
            fixture.envelope.clone(),
            fixture.embedded.clone(),
            trust,
        )
        .unwrap()
    };
    drop(open(bootstrap.clone()));
    let trust = fixture.trust();
    fs::remove_file(root.join("initialized")).unwrap();
    fs::remove_file(root.join("record.json")).unwrap();

    let mut other_root = fixture.root.clone();
    other_root.expires_at += 1;
    let signed = fixture.signed(1, &fixture.manifest(&[]));
    for different in [
        exact_trust::TrustState {
            time_floor: bootstrap.time_floor + 1,
            ..bootstrap.clone()
        },
        exact_trust::TrustState {
            root_bytes: fixture.sign(&exact_trust::serialize_root(&other_root)),
            ..bootstrap.clone()
        },
    ] {
        let mut refused = open(different);
        assert!(
            matches!(
                refused.stage_update(signed.input(), SCHEMA),
                Err(Error::LaunchRecord)
            ),
            "interrupted initialization must refuse different bootstrap trust"
        );
        assert!(!root.join("record.json").exists() && !root.join("initialized").exists());
        assert_eq!(fixture.trust(), trust);
    }

    let mut recovered = open(bootstrap);
    assert!(
        root.join("record.json").is_file() && root.join("initialized").is_file(),
        "matching bootstrap trust must finish initialization with a nonzero time floor"
    );
    assert_eq!(fixture.trust(), trust);
    assert_eq!(recovered.select_launch().unwrap(), ActiveRelease::Embedded);
    assert!(recovered.stage_update(signed.input(), SCHEMA).is_ok());
}

#[test]
fn store_evidence_prevents_bootstrap_after_partial_loss() {
    for evidence in ["initialized", "releases", "blobs", "stage.json"] {
        let fixture = Fixture::new();
        drop(fixture.open());
        let root = fixture.dir.path();
        if evidence != "initialized" {
            fs::remove_file(root.join("initialized")).unwrap();
            if evidence == "stage.json" {
                fs::write(root.join(evidence), b"{}").unwrap();
            } else {
                fs::create_dir(root.join(evidence)).unwrap();
            }
        }
        for file in ["record.json", "trust.json"] {
            fs::remove_file(root.join(file)).unwrap();
        }
        let mut store = fixture.open();
        let signed = fixture.signed(1, &fixture.manifest(&[]));
        assert!(matches!(
            store.stage_update(signed.input(), SCHEMA),
            Err(Error::LaunchRecord)
        ));
        assert_eq!(
            store.begin_launch(SCHEMA).unwrap().active,
            ActiveRelease::Embedded
        );
        assert!(!root.join("record.json").exists() && !root.join("trust.json").exists());
    }
}

fn exclusive(path: &Path) -> bool {
    exclusive_unlocked(path)
}

#[test]
fn refused_suspension_returns_the_pinned_generation_for_retry() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[("plan", b"active")]));
    fixture.install(&mut store, 1, &[("plan", b"active")]);
    let launch = store.begin_launch(SCHEMA).unwrap();
    let generation = store.open_generation(launch.active).unwrap();
    let writer = hold_exclusive(&fixture.dir.path().join("lock"));
    let before = fixture.record();
    let refused = store.suspend(&launch, generation).err().unwrap();
    assert!(matches!(refused.error, Error::Io(_)));
    drop(writer);
    assert_eq!(fixture.record(), before);
    let pin = release(&fixture, &signed).join("pin");
    let lease = fixture.dir.path().join("launch-1.lock");
    assert!(
        !exclusive(&pin) && !exclusive(&lease),
        "a refused suspension must preserve both locks"
    );
    assert_eq!(asset(&refused.generation), b"active");
    let suspended = store.suspend(&launch, refused.generation).unwrap();
    assert!(exclusive(&pin) && exclusive(&lease));
    assert_ne!(fixture.record(), before);
    let generation = store.resume(&suspended, SCHEMA).unwrap();
    let before = fixture.record();
    store.abandon_launch(&launch, generation);
    assert_eq!(fixture.record(), before);
    assert!(exclusive(&pin) && exclusive(&lease));
}

#[test]
fn resume_refuses_unreadable_current_schema_without_rearming() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut secondary = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[("plan", b"active")]));
    fixture.install(&mut store, 1, &[("plan", b"active")]);
    let primary = store.begin_launch(SCHEMA).unwrap();
    let launch = secondary.begin_launch(SCHEMA).unwrap();
    assert!(launch.boot_id.is_none());
    let generation = secondary.open_generation(launch.active).unwrap();
    let secondary_token = secondary.suspend(&launch, generation).unwrap();
    let generation = store.open_generation(primary.active).unwrap();
    let primary_token = store.suspend(&primary, generation).unwrap();
    let before = fixture.record();
    for token in [&primary_token, &secondary_token] {
        assert!(
            matches!(store.resume(token, SCHEMA + 1), Err(Error::Schema(_))),
            "resume must check the current schema before returning a generation"
        );
        assert_eq!(fixture.record(), before);
        assert!(exclusive(&fixture.dir.path().join("launch-1.lock")));
        assert!(exclusive(&release(&fixture, &signed).join("pin")));
    }
    assert_eq!(
        asset(&store.resume(&primary_token, SCHEMA).unwrap()),
        b"active"
    );
}

#[test]
fn restored_targets_floor_refuses_staging_and_activation() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    fixture.install(&mut store, 10, &[("plan", b"old")]);
    let restored = fixture.trust();
    let active = fixture.install(&mut store, 20, &[("plan", b"current")]);
    let next = store
        .stage_update(fixture.signed(21, &fixture.manifest(&[])).input(), SCHEMA)
        .unwrap();
    let root = fixture.dir.path();
    let record = fixture.record();
    let stage = fs::read(root.join("stage.json")).unwrap();
    fs::write(root.join("trust.json"), &restored).unwrap();

    let old = fixture.signed(11, &fixture.manifest(&[]));
    assert!(
        matches!(
            store.stage_update(old.input(), SCHEMA),
            Err(Error::StaleTrust)
        ),
        "restored targets below the active sequence must refuse staging"
    );
    assert!(
        matches!(
            store.activate_at(next, SCHEMA, || Some(NOW)),
            Err(Error::StaleTrust)
        ),
        "restored targets below the active sequence must refuse activation"
    );
    assert_eq!(fixture.trust(), restored);
    assert_eq!(fixture.record(), record);
    assert_eq!(fs::read(root.join("stage.json")).unwrap(), stage);
    assert_eq!(
        asset(
            &store
                .open_generation(ActiveRelease::Staged(active))
                .unwrap()
        ),
        b"current"
    );
}

#[test]
fn binary_upgrade_persists_the_higher_bootstrap_clock_floor() {
    for same_root in [false, true] {
        assert_bootstrap_clock_floor(same_root);
    }
}

fn assert_bootstrap_clock_floor(same_root: bool) {
    let mut fixture = Fixture::new();
    fixture.root.issued_at = 1_000;
    fixture.root.expires_at = 3_000;
    let open = |fixture: &Fixture, floor| {
        let mut trust = fixture.bootstrap();
        trust.time_floor = floor;
        Delivery::open(
            fixture.dir.path(),
            fixture.envelope.clone(),
            fixture.embedded.clone(),
            trust,
        )
        .unwrap()
    };
    let mut original = open(&fixture, 1_000);
    fixture.root.version = 2;
    if same_root {
        let rotated = fixture.bootstrap().root_bytes;
        let chain = [rotated.as_slice()];
        let head = fixture.signed_with(
            1,
            &fixture.manifest(&[]),
            |targets| {
                targets.issued_at = 1_000;
                targets.expires_at = 2_500;
            },
            |timestamp| {
                timestamp.issued_at = 1_000;
                timestamp.expires_at = 2_500;
            },
        );
        let mut input = head.input();
        input.now = Some(1_000);
        input.root_chain = &chain;
        original.stage_update(input, SCHEMA).unwrap();
    }
    drop(original);
    drop(open(&fixture, 2_000));
    let mut store = open(&fixture, 1_000);
    let signed = fixture.signed_with(
        2,
        &fixture.manifest(&[]),
        |targets| {
            targets.issued_at = 1_400;
            targets.expires_at = 2_500;
        },
        |timestamp| {
            timestamp.issued_at = 1_400;
            timestamp.expires_at = 2_500;
        },
    );
    let mut input = signed.input();
    input.now = Some(1_500);
    assert!(
        matches!(
            store.stage_update(input, SCHEMA),
            Err(Error::Trust(TrustError::ClockRollback { .. }))
        ),
        "upgraded trust must refuse the clock below the embedded floor"
    );
    let trust: serde_json::Value = serde_json::from_slice(&fixture.trust()).unwrap();
    assert_eq!(trust[1]["time_floor"], 2_000);
    let mut input = signed.input();
    input.now = Some(2_000);
    store.stage_update(input, SCHEMA).unwrap();
}

#[test]
fn clock_floor_raise_alone_launches_over_restored_older_trust() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let active = fixture.install(&mut store, 1, &[("plan", b"active")]);
    fixture.restore_trust_before_an_online_root(&mut store, 2);
    drop(store);
    let restored = fixture.trust();
    let floors = || {
        let record: serde_json::Value = serde_json::from_slice(&fixture.record()).unwrap();
        (record["rv"].as_u64(), record["tf"].as_u64())
    };
    assert_eq!(floors(), (Some(2), Some(0)));

    let mut bootstrap = fixture.bootstrap();
    bootstrap.time_floor = NOW;
    let (mut store, launch) = Delivery::open_and_begin_launch(
        fixture.dir.path(),
        fixture.envelope.clone(),
        fixture.embedded.clone(),
        bootstrap,
        SCHEMA,
    )
    .expect("a clock floor raise alone must launch over restored older trust");
    assert_eq!(launch.active, ActiveRelease::Staged(active));
    assert_eq!(fixture.trust(), restored);
    assert_eq!(floors(), (Some(2), Some(NOW)));
    let refused = store.stage_update(fixture.signed(3, &fixture.manifest(&[])).input(), SCHEMA);
    assert!(matches!(refused, Err(Error::StaleTrust)));
    assert_eq!(fixture.trust(), restored);
}

#[test]
fn demotion_rechecks_the_installed_recovery_content() {
    let mut fixture = Fixture::new();
    fixture.embedded.assets = std::sync::Arc::new(std::collections::BTreeMap::from([(
        "plan".into(),
        blob(b"embedded"),
    )]));
    fs::write(fixture.embedded.directory.join("plan"), b"embedded").unwrap();
    let mut store = fixture.open();
    let previous = fixture.install(&mut store, 1, &[("plan", b"old")]);
    healthy(&mut store, previous);
    let active = fixture.install(&mut store, 2, &[("plan", b"current")]);
    fs::remove_file(fixture.blob_path(b"old")).unwrap();

    boot(&mut store, active);
    store = fixture.restart(store);
    boot(&mut store, active);
    store = fixture.restart(store);
    let launch = store.begin_launch(SCHEMA).unwrap();
    assert_eq!(
        launch.active,
        ActiveRelease::Embedded,
        "demotion must skip recovery whose plan was lost"
    );
    assert_eq!(
        asset(&store.open_generation(launch.active).unwrap()),
        b"embedded"
    );
    assert_eq!(store.quarantined().unwrap()[0].release, active);
}

fn assert_bootstrap_with_path(fixture: &Fixture, actual: &Path, root: &Path, embedded: PathBuf) {
    let mut bundle = fixture.embedded.clone();
    bundle.directory = embedded;
    let open = || {
        Delivery::open(
            root,
            fixture.envelope.clone(),
            bundle.clone(),
            fixture.bootstrap(),
        )
        .unwrap()
    };
    drop(open());
    let trust = fs::read(actual.join("trust.json")).expect("aliased store paths must bootstrap");
    fs::remove_file(actual.join("record.json")).unwrap();
    fs::remove_file(actual.join("initialized")).unwrap();
    let mut store = open();
    assert!(actual.join("initialized").is_file());
    assert_eq!(fs::read(actual.join("trust.json")).unwrap(), trust);
    assert_eq!(
        store.begin_launch(SCHEMA).unwrap().active,
        ActiveRelease::Embedded
    );
    store
        .stage_update(fixture.signed(1, &fixture.manifest(&[])).input(), SCHEMA)
        .unwrap();
}

#[cfg(unix)]
#[test]
fn symlinked_root_and_embedded_paths_bootstrap_and_resume() {
    let fixture = Fixture::new();
    let parent = tempfile::tempdir().unwrap();
    let alias = parent.path().join("store");
    std::os::unix::fs::symlink(fixture.dir.path(), &alias).unwrap();
    assert_bootstrap_with_path(&fixture, fixture.dir.path(), &alias, alias.join("embedded"));
}

#[test]
fn relative_root_and_embedded_paths_bootstrap_and_resume() {
    let fixture = Fixture::new();
    let parent = tempfile::tempdir_in(".").unwrap();
    let relative = Path::new(parent.path().file_name().unwrap()).join("data");
    let actual = parent.path().canonicalize().unwrap().join("data");
    fs::create_dir_all(actual.join("embedded")).unwrap();
    assert_bootstrap_with_path(&fixture, &actual, &relative, relative.join("embedded"));
}

#[test]
fn bootstrap_refuses_an_embedded_path_named_for_a_reserved_store_entry() {
    for name in ["releases", "Tmp", "bLoBs", "ReLeAsEs"] {
        let mut fixture = Fixture::new();
        let reserved = fixture.dir.path().join(name);
        fs::rename(&fixture.embedded.directory, &reserved).unwrap();
        fixture.embedded.directory = reserved;
        let result = fixture.try_open_at(fixture.dir.path());
        assert!(
            matches!(result, Err(Error::Io(error)) if error.to_string().contains("reserved delivery store path")),
            "reserved store entries must prevent bootstrap"
        );
        assert!(!fixture.dir.path().join("record.json").exists());
    }
}

#[test]
fn confirmed_os_terminations_do_not_quarantine_a_release() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let active = fixture.install(&mut store, 1, &[("plan", b"current")]);
    let mut id = boot(&mut store, active);
    let first = id;
    for _ in 0..2 {
        drop(store);
        let (reopened, launch) = Delivery::open_and_begin_launch_with_termination(
            fixture.dir.path(),
            fixture.envelope.clone(),
            fixture.embedded.clone(),
            fixture.bootstrap(),
            SCHEMA,
            PriorTermination::OsTermination(id),
        )
        .unwrap();
        store = reopened;
        assert_eq!(
            launch.active,
            ActiveRelease::Staged(active),
            "confirmed OS termination must not quarantine"
        );
        id = launch.boot_id.unwrap();
        assert!(store.quarantined().unwrap().is_empty());
    }
    store = fixture.restart(store);
    let launch = store
        .begin_launch_with_termination(SCHEMA, PriorTermination::OsTermination(first))
        .unwrap();
    assert_eq!(launch.active, ActiveRelease::Staged(active));
    let marked = launch.boot_id.unwrap();
    let marker = store.crash_marker(marked).unwrap();
    assert!(marker.mark(0));
    store = fixture.restart(store);
    let demoted = store
        .begin_launch_with_termination(SCHEMA, PriorTermination::OsTermination(marked))
        .unwrap();
    assert_eq!(demoted.active, ActiveRelease::Embedded);
    assert_eq!(store.quarantined().unwrap()[0].release, active);
}

#[test]
fn trust_change_without_a_replacement_stage_aborts_blob_publication() {
    let fixture = Fixture::new();
    let mut download = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[("plan", b"first")]));
    let id = download.stage_update(signed.input(), SCHEMA).unwrap();
    let before = fixture.record();
    let trust = fixture.trust();
    let stage_path = fixture.dir.path().join("stage.json");
    let stage = fs::read(&stage_path).unwrap();

    let mut manifest = fixture.manifest(&[]);
    manifest.grants.insert("unavailable".into());
    let refused = fixture.signed(2, &manifest);
    let mut writer = fixture.open();
    let input = CallbackReader {
        action: Some(|| {
            assert!(matches!(
                writer.stage_update(refused.input(), SCHEMA),
                Err(Error::Envelope(_))
            ))
        }),
        bytes: b"first",
    };
    assert!(
        matches!(
            download.stage_blob(id, blob(b"first").sha256, input),
            Err(Error::StaleTrust)
        ),
        "a transfer must abort if trust changes while its stage stays current"
    );
    let unread = CallbackReader {
        action: Some(|| panic!("obsolete transfer must refuse before reading the input")),
        bytes: b"first",
    };
    assert!(
        matches!(
            download.stage_blob(id, blob(b"first").sha256, unread),
            Err(Error::StaleTrust)
        ),
        "retry must refuse a stage bound to superseded trust"
    );
    assert_ne!(fixture.trust(), trust);
    assert_only_targets_floor_changed(&before, &fixture.record(), 2);
    assert_eq!(fs::read(stage_path).unwrap(), stage);
    assert!(!fixture.blob_path(b"first").exists());
}

#[test]
fn demotion_preserves_the_targets_floor_when_trust_is_restored() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let old = fixture.install(&mut store, 10, &[("plan", b"old")]);
    healthy(&mut store, old);
    let restored = fixture.trust();
    let current = fixture.install(&mut store, 20, &[("plan", b"current")]);
    boot(&mut store, current);
    store = fixture.restart(store);
    boot(&mut store, current);
    store = fixture.restart(store);
    assert_eq!(
        store.begin_launch(SCHEMA).unwrap().active,
        ActiveRelease::Staged(old)
    );

    let root = fixture.dir.path();
    let before = fixture.record();
    let stage = fs::read(root.join("stage.json")).unwrap();
    fs::write(root.join("trust.json"), &restored).unwrap();
    let signed = fixture.signed(11, &fixture.manifest(&[]));
    assert!(
        matches!(
            store.stage_update(signed.input(), SCHEMA),
            Err(Error::StaleTrust)
        ),
        "demotion must retain the accepted targets floor"
    );
    assert_eq!(fixture.record(), before);
    assert_eq!(fixture.trust(), restored);
    assert_eq!(fs::read(root.join("stage.json")).unwrap(), stage);
    assert_eq!(store.select_launch().unwrap(), ActiveRelease::Staged(old));
}

#[test]
fn activation_refuses_when_the_staged_pin_is_missing() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let a = fixture.install(&mut store, 1, &[("plan", b"old")]);
    healthy(&mut store, a);
    let signed = fixture.signed(2, &fixture.manifest(&[("plan", b"candidate")]));
    let b = store.stage_update(signed.input(), SCHEMA).unwrap();
    store
        .stage_blob(b, blob(b"candidate").sha256, &b"candidate"[..])
        .unwrap();
    let pin = release(&fixture, &signed).join("pin");
    let pin_contents = fs::read(&pin).unwrap();
    fs::remove_file(&pin).unwrap();
    let before = fixture.record();
    assert!(
        matches!(
            store.activate_at(b, SCHEMA, || Some(NOW)),
            Err(Error::StaleRelease)
        ),
        "activation must refuse a candidate without its existing pin"
    );
    assert_eq!(fixture.record(), before);
    assert_eq!(store.select_launch().unwrap(), ActiveRelease::Staged(a));
    fs::write(pin, pin_contents).unwrap();
    store.activate_at(b, SCHEMA, || Some(NOW)).unwrap();
    assert_eq!(
        asset(&store.open_generation(ActiveRelease::Staged(b)).unwrap()),
        b"candidate"
    );
}

#[test]
fn binary_upgrade_promotes_only_a_verified_fallback() {
    for damaged in [None, Some("blob"), Some("manifest.json"), Some("pin")] {
        let mut fixture = Fixture::new();
        let mut store = fixture.open();
        let mut a_manifest = fixture.manifest(&[("plan", b"A")]);
        a_manifest.grants.clear();
        let a_signed = fixture.signed(1, &a_manifest);
        let a = store.stage_update(a_signed.input(), SCHEMA).unwrap();
        store.stage_blob(a, blob(b"A").sha256, &b"A"[..]).unwrap();
        store.activate_at(a, SCHEMA, || Some(NOW)).unwrap();
        healthy(&mut store, a);
        let mut b_manifest = fixture.manifest(&[]);
        b_manifest.grants.insert("camera".into());
        let b = store
            .stage_update(fixture.signed(2, &b_manifest).input(), SCHEMA)
            .unwrap();
        store.activate_at(b, SCHEMA, || Some(NOW)).unwrap();
        drop(store);
        if let Some(file) = damaged {
            let path = if file == "blob" {
                fixture.blob_path(b"A")
            } else {
                release(&fixture, &a_signed).join(file)
            };
            fs::remove_file(path).unwrap();
        }
        fixture.envelope.grants.clear();
        let mut store = fixture.open();
        let expected = if damaged.is_none() {
            ActiveRelease::Staged(a)
        } else {
            ActiveRelease::Embedded
        };
        let launch = store.begin_launch(SCHEMA).unwrap();
        assert_eq!(
            launch.active, expected,
            "binary upgrade must verify the fallback before promoting it"
        );
        assert_eq!(store.select_launch().unwrap(), expected);
        if damaged.is_none() {
            assert_eq!(asset(&store.open_generation(expected).unwrap()), b"A");
        }
    }
}

#[test]
fn explicit_pre_pixel_crashes_survive_backgrounding() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let active = fixture.install(&mut store, 1, &[]);
    for _ in 0..2 {
        let id = boot(&mut store, active);
        store.mark_abnormal_exit(id, 0).unwrap();
        store.mark_backgrounded(id).unwrap();
        store = fixture.restart(store);
    }
    assert_eq!(
        store.begin_launch(SCHEMA).unwrap().active,
        ActiveRelease::Embedded,
        "backgrounding must preserve an explicit pre-pixel crash"
    );
    assert_eq!(store.quarantined().unwrap()[0].release, active);
}

#[test]
fn oversized_quarantine_record_refuses_before_json() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = fixture.install(&mut store, 1, &[]);
    let attempt = boot(&mut store, id);
    store.mark_first_pixel(attempt, 0).unwrap();
    assert_eq!(
        store
            .report_unhealthy(attempt, "broken", SCHEMA, 1)
            .unwrap(),
        ActiveRelease::Embedded
    );
    let path = fixture.dir.path().join("quarantine-1.json");
    let saved = fs::read(&path).unwrap();
    let mut oversized = saved.clone();
    oversized.resize(64 * 1024, b' ');
    fs::write(&path, &oversized).unwrap();
    let result = store.quarantined();
    assert!(
        matches!(result, Err(Error::Io(ref error)) if error.kind() == std::io::ErrorKind::InvalidData),
        "oversized quarantine record must refuse before decoding JSON: {result:?}"
    );
    fs::write(&path, saved).unwrap();
    assert_eq!(store.quarantined().unwrap()[0].release, id);
}
