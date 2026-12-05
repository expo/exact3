use exact_delivery::{
    symbolicate, validate_telemetry_tag_key, ActiveRelease, FaultKind, FaultRecord, FaultSinkQueue,
    ReleaseId, ReleaseIdentity, RollbackEvent, RollbackReason, SymbolArchive, SymbolLocation,
    SymbolicationError, TelemetryRing, TelemetrySample,
};
use std::collections::BTreeMap;

fn identity(bundle: &str) -> ReleaseIdentity {
    ReleaseIdentity {
        release_id: "notes-2026.12.05".into(),
        binary_digest: "bin-aaa".into(),
        bundle_digest: bundle.into(),
        platform: "ios".into(),
        target_arch: "aarch64-apple-ios".into(),
    }
}

fn archive() -> SymbolArchive {
    let mut plan_sites = BTreeMap::new();
    plan_sites.insert(
        42,
        SymbolLocation {
            file: "apps/notes/app.contract".into(),
            line: 18,
            column: 5,
            symbol: Some("saveNote".into()),
        },
    );
    let mut ibex_offsets = BTreeMap::new();
    ibex_offsets.insert(
        SymbolArchive::ibex_key(1, 128),
        SymbolLocation {
            file: "apps/notes/sync.ts".into(),
            line: 74,
            column: 12,
            symbol: Some("pushOutbox".into()),
        },
    );
    let mut rust_files = BTreeMap::new();
    rust_files.insert(7, "store/collection/src/storage.rs".into());
    let mut game_sites = BTreeMap::new();
    game_sites.insert(
        9,
        SymbolLocation {
            file: "apps/chronobounce/src/lib.rs".into(),
            line: 211,
            column: 9,
            symbol: Some("step_world".into()),
        },
    );
    SymbolArchive {
        bundle_digest: "bun-111".into(),
        binary_digest: "bin-aaa".into(),
        plan_sites,
        ibex_offsets,
        rust_files,
        game_sites,
    }
}

#[test]
fn offline_symbolicate_resolves_contract_ibex_rust_game_and_rollback_records() {
    let sym = archive();
    let cases = [
        FaultKind::ContractPlanSite {
            site_id: 42,
            refusal_code: "E_REFUSED".into(),
        },
        FaultKind::IbexBytecode {
            module_id: 1,
            bytecode_offsets: vec![128],
            error_code: "TypeError".into(),
        },
        FaultKind::RustPanic {
            file_id: 7,
            line: 99,
            column: 4,
        },
        FaultKind::GameFatal {
            frame: 600,
            site_id: 9,
            code: "E0001".into(),
        },
        FaultKind::OtaRollback(RollbackEvent {
            demoted_release: ReleaseId {
                sequence: 5,
                manifest_sha256: [0x11; 32],
            },
            recovered_to: ActiveRelease::Embedded,
            reason: RollbackReason::RepeatedAbnormalExitWithinStabilityWindow,
            abnormal_exit_count: 2,
        }),
    ];
    let mut queue = FaultSinkQueue::new(3);
    for (i, fault) in cases.into_iter().enumerate() {
        let rec = FaultRecord {
            identity: identity("bun-111"),
            timestamp_ms: i as u64,
            fault,
        };
        let resolved = symbolicate(&rec, &sym).expect("symbolicate");
        assert_eq!(resolved.release_id, "notes-2026.12.05");
        queue.push(rec);
    }
    // Bounded queue retains newest 3 entries.
    assert_eq!(queue.len(), 3);
    assert_eq!(queue.drain().len(), 3);
}

#[test]
fn seeded_digest_mismatch_and_pii_telemetry_keys_are_refused() {
    let sym = archive();
    let mismatched = FaultRecord {
        identity: identity("bun-WRONG"),
        timestamp_ms: 1,
        fault: FaultKind::ContractPlanSite {
            site_id: 42,
            refusal_code: "E".into(),
        },
    };
    assert!(matches!(
        symbolicate(&mismatched, &sym),
        Err(SymbolicationError::BundleDigestMismatch { .. })
    ));

    assert!(validate_telemetry_tag_key("route_group").is_ok());
    assert!(validate_telemetry_tag_key("user_email").is_err());
    assert!(validate_telemetry_tag_key("auth_token").is_err());

    let mut ring = TelemetryRing::new(2);
    for cold_start_ms in [100, 120, 140] {
        ring.record(TelemetrySample {
            release_id: "r1".into(),
            cold_start_ms,
            hitch_ratio_ppm: 500,
            memory_pressure_level: 0,
            ota_rollbacks: 0,
            game_late_frame_ppm: Some(250),
            game_thermal_transitions: Some(1),
            game_gpu_stalls: Some(0),
            game_asset_load_p95_ms: Some(45),
        });
    }
    let flushed = ring.flush();
    assert_eq!(flushed.len(), 2);
    assert_eq!(flushed[0].cold_start_ms, 120);
}
