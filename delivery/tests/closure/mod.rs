use super::*;
use std::fs;
use std::path::PathBuf;

fn release(fixture: &Fixture, signed: &Signed) -> PathBuf {
    fixture
        .dir
        .path()
        .join("releases")
        .join(exact_trust::sha256_hex(&signed.manifest))
}

#[cfg(unix)]
#[test]
fn gc_refuses_a_symlinked_transfer_directory() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let outside = tempfile::tempdir().unwrap();
    let sentinel = outside.path().join("sentinel");
    fs::write(&sentinel, b"outside the store").unwrap();
    std::os::unix::fs::symlink(outside.path(), fixture.dir.path().join("tmp")).unwrap();
    let result = store.prune_unreferenced();
    assert_eq!(
        fs::read(&sentinel).ok().as_deref(),
        Some(&b"outside the store"[..]),
        "collection must preserve the external sentinel"
    );
    assert!(matches!(result, Err(Error::Io(_))));
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
}

#[test]
fn partial_loss_cannot_reinitialize_trust() {
    for lost in [&["record.json", "trust.json"][..], &["record.json"][..]] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        fixture.install(&mut store, 12, &[("plan", b"new")]);
        drop(store);
        for name in lost {
            fs::remove_file(fixture.dir.path().join(name)).unwrap();
        }
        let mut store = fixture.open();
        let older = fixture.signed(1, &fixture.manifest(&[]));
        assert!(
            matches!(
                store.stage_update(older.input(), SCHEMA),
                Err(Error::LaunchRecord)
            ),
            "staging must refuse a missing initialized boot record"
        );
        assert_eq!(
            store.begin_launch(SCHEMA).unwrap().active,
            ActiveRelease::Embedded
        );
        for name in lost {
            assert!(!fixture.dir.path().join(name).exists());
        }
    }
}

#[test]
fn gc_uses_signed_manifests_when_blob_index_entries_disappear() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let pinned_bytes = b"pinned";
    let active_bytes = b"active";
    let select = |store: &mut Delivery, sequence, bytes: &[u8]| {
        let signed = fixture.signed(sequence, &fixture.manifest(&[("plan", bytes)]));
        let id = fixture.install(store, sequence, &[("plan", bytes)]);
        fs::remove_file(release(&fixture, &signed).join(exact_trust::sha256_hex(bytes))).unwrap();
        store.open_generation(ActiveRelease::Staged(id)).unwrap()
    };
    let pinned = select(&mut store, 1, pinned_bytes);
    let active = select(&mut store, 2, active_bytes);
    fs::write(fixture.blob_path(b"unreferenced"), b"unreferenced").unwrap();
    assert_eq!(
        store.prune_unreferenced().unwrap(),
        1,
        "collection must keep manifest blobs"
    );
    for (generation, expected) in [(pinned, &pinned_bytes[..]), (active, &active_bytes[..])] {
        let mut bytes = Vec::new();
        generation
            .open_asset("plan")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, expected);
    }
    assert_eq!(store.prune_unreferenced().unwrap(), 1);
    assert!(!fixture.blob_path(pinned_bytes).exists());
    assert_eq!(
        fs::read(fixture.blob_path(active_bytes)).unwrap(),
        active_bytes
    );
}

#[test]
fn a_new_activation_gets_a_lease_while_an_old_process_is_alive() {
    let fixture = Fixture::new();
    let mut old = fixture.open();
    let first = fixture.install(&mut old, 1, &[]);
    let old_id = boot(&mut old, first);
    let mut updater = fixture.open();
    let second = fixture.install(&mut updater, 2, &[("plan", b"second")]);
    for _ in 0..2 {
        let mut process = fixture.open();
        let launch = process.begin_launch(SCHEMA).unwrap();
        assert_eq!(launch.active, ActiveRelease::Staged(second));
        assert!(launch.boot_id.is_some(), "new activation must own its boot");
        let before = fixture.record();
        assert!(matches!(
            old.mark_first_pixel(launch.boot_id.unwrap(), 0),
            Err(Error::StaleBoot)
        ));
        assert_eq!(fixture.record(), before);
    }
    assert_demoted(&fixture, &mut updater, second, "abnormal-exits");
    assert!(matches!(
        old.mark_first_pixel(old_id, 0),
        Err(Error::StaleBoot)
    ));
}

#[test]
fn a_damaged_fallback_does_not_block_binary_upgrade() {
    for corrupt in [false, true] {
        let mut fixture = Fixture::new();
        let mut store = fixture.open();
        let signed = fixture.signed(1, &fixture.manifest(&[]));
        let first = fixture.install(&mut store, 1, &[]);
        let attempt = boot(&mut store, first);
        store.mark_first_pixel(attempt, 0).unwrap();
        store.mark_healthy(attempt, 30_000).unwrap();
        let active = fixture.install(&mut store, 2, &[("plan", b"active")]);
        drop(store);
        let receipt = release(&fixture, &signed).join("envelope.json");
        if corrupt {
            let mut bytes = fs::read(&receipt).unwrap();
            bytes[0] = b'[';
            fs::write(&receipt, bytes).unwrap();
        } else {
            fs::remove_file(&receipt).unwrap();
        }
        fixture.envelope.embedded_bundle_id = "next binary".into();
        let mut store = fixture.open();
        let launch = store.begin_launch(SCHEMA);
        assert_eq!(
            launch.as_ref().map(|launch| launch.active).ok(),
            Some(ActiveRelease::Staged(active)),
            "damaged fallback must not block active selection"
        );
        let attempt = launch.unwrap().boot_id.unwrap();
        store.mark_first_pixel(attempt, 20).unwrap();
        assert_eq!(
            store
                .report_unhealthy(attempt, "rollback", SCHEMA, 21)
                .unwrap(),
            ActiveRelease::Embedded,
            "damaged fallback must be ineligible for rollback"
        );
    }
}

#[test]
fn restaging_the_active_head_repairs_blobs_without_a_new_boot() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let bytes = b"good";
    let signed = fixture.signed(1, &fixture.manifest(&[("plan", bytes)]));
    let id = fixture.install(&mut store, 1, &[("plan", bytes)]);
    let attempt = boot(&mut store, id);
    let generation = store.open_generation(ActiveRelease::Staged(id)).unwrap();
    fs::write(fixture.blob_path(bytes), b"evil").unwrap();
    let before = fixture.record();
    assert_eq!(store.stage_update(signed.input(), SCHEMA).unwrap(), id);
    assert_eq!(
        store.missing_blobs(id).ok(),
        Some(vec![blob(bytes)]),
        "active head must admit a repair stage"
    );
    assert!(matches!(
        store.activate_at(id, SCHEMA, || Some(NOW)),
        Err(Error::MissingBlobs)
    ));
    assert_eq!(fixture.record(), before);
    assert!(matches!(
        store.stage_blob(id, blob(bytes).sha256, Broken),
        Err(Error::Io(_))
    ));
    assert_eq!(fixture.record(), before);
    store
        .stage_blob(id, blob(bytes).sha256, &bytes[..])
        .unwrap();
    assert!(store.missing_blobs(id).unwrap().is_empty());
    store.activate_at(id, SCHEMA, || Some(NOW)).unwrap();
    assert!(matches!(store.missing_blobs(id), Err(Error::StaleRelease)));
    assert_eq!(boot(&mut store, id), attempt);
    let mut resolved = Vec::new();
    generation
        .open_asset("plan")
        .unwrap()
        .read_to_end(&mut resolved)
        .unwrap();
    assert_eq!(resolved, bytes);
}

#[test]
fn suspension_releases_locks_and_revalidates_the_generation_on_resume() {
    fn exclusive(path: &std::path::Path) -> bool {
        exclusive_unlocked(path)
    }

    let fixture = Fixture::new();
    let mut store = fixture.open();
    let bytes = b"live";
    let signed = fixture.signed(1, &fixture.manifest(&[("plan", bytes)]));
    fixture.install(&mut store, 1, &[("plan", bytes)]);
    let launch = store.begin_launch(SCHEMA).unwrap();
    let id = launch.boot_id.unwrap();
    let pin = release(&fixture, &signed).join("pin");
    let lease = fixture.dir.path().join("launch-1.lock");
    let writer = fixture.dir.path().join("lock");
    let generation = store.open_generation(launch.active).unwrap();
    assert!(!exclusive(&lease));
    assert!(!exclusive(&pin));
    let before = fixture.record();
    let suspended = store.suspend(&launch, generation).unwrap();
    assert_ne!(before, fixture.record());
    assert!(exclusive(&writer));
    assert!(
        exclusive(&lease),
        "suspension must release the launch lease"
    );
    assert!(
        exclusive(&pin),
        "suspension must release the generation pin"
    );

    let manifest = release(&fixture, &signed).join("manifest.json");
    let mut corrupt = signed.manifest.clone();
    corrupt[0] = b'[';
    fs::write(&manifest, corrupt).unwrap();
    let before = fixture.record();
    assert!(matches!(
        store.resume(&suspended, SCHEMA),
        Err(Error::ManifestDigest)
    ));
    assert_eq!(fixture.record(), before);
    assert!(exclusive(&lease) && exclusive(&pin));

    fs::write(manifest, &signed.manifest).unwrap();
    let generation = store.resume(&suspended, SCHEMA).unwrap();
    assert!(!exclusive(&lease) && !exclusive(&pin));
    store.mark_first_pixel(id, 10).unwrap();
    let mut resolved = Vec::new();
    generation
        .open_asset("plan")
        .unwrap()
        .read_to_end(&mut resolved)
        .unwrap();
    assert_eq!(resolved, bytes);
    let suspended = store.suspend(&launch, generation).unwrap();

    let mut other = fixture.open();
    let newer = fixture.install(&mut other, 2, &[("plan", b"new")]);
    let before = fixture.record();
    assert!(matches!(
        store.resume(&suspended, SCHEMA),
        Err(Error::StaleRelease)
    ));
    assert!(exclusive(&writer) && exclusive(&lease) && exclusive(&pin));
    assert_eq!(fixture.record(), before);
    assert_eq!(other.select_launch().unwrap(), ActiveRelease::Staged(newer));
}

#[test]
fn unhealthy_reports_require_first_pixel_and_an_open_monotonic_window() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = fixture.install(&mut store, 1, &[]);
    let attempt = boot(&mut store, id);
    let initial = fixture.record();
    assert!(
        matches!(
            store.report_unhealthy(attempt, "before pixel", SCHEMA, 50),
            Err(Error::BootStage)
        ),
        "unhealthy reports require a post-pixel attempt"
    );
    assert_eq!(initial, fixture.record());
    store.mark_first_pixel(attempt, 100).unwrap();
    let initial = fixture.record();
    for time in [99, 30_100, u64::MAX] {
        assert!(
            matches!(
                store.report_unhealthy(attempt, "outside window", SCHEMA, time),
                Err(Error::BootTime)
            ),
            "unhealthy reports must respect the monotonic window"
        );
        assert_eq!(initial, fixture.record());
        assert!(store.quarantined().unwrap().is_empty());
    }
    assert_eq!(
        store
            .report_unhealthy(attempt, "within window", SCHEMA, 30_099)
            .unwrap(),
        ActiveRelease::Embedded
    );
    assert_eq!(store.quarantined().unwrap()[0].release, id);
}

#[test]
fn stored_receipt_reads_refuse_oversized_files() {
    let mut fixture = Fixture::new();
    let mut store = fixture.open();
    let signed = fixture.signed(1, &fixture.manifest(&[]));
    let id = store.stage_update(signed.input(), SCHEMA).unwrap();
    let release = release(&fixture, &signed);
    let manifest = release.join("manifest.json");
    let oversized = |path| {
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(64 << 20)
            .unwrap()
    };
    oversized(&manifest);
    let before = fixture.record();
    assert!(
        matches!(
            store.activate_at(id, SCHEMA, || Some(NOW)),
            Err(Error::ManifestLength)
        ),
        "a stored manifest must honor the signed length"
    );
    assert_eq!(fixture.record(), before);
    fs::write(&manifest, &signed.manifest).unwrap();
    store.activate_at(id, SCHEMA, || Some(NOW)).unwrap();
    oversized(&manifest);
    assert!(matches!(
        store.open_generation(ActiveRelease::Staged(id)),
        Err(Error::ManifestLength)
    ));
    drop(store);

    oversized(&release.join("envelope.json"));
    let before = fixture.record();
    fixture.envelope.embedded_bundle_id = "next binary".into();
    assert!(matches!(
        fixture.open().begin_launch(SCHEMA),
        Err(Error::CompatibilityReceipt)
    ));
    assert_eq!(fixture.record(), before);
}
