use exact_delivery::{
    check_beta_ota_evolution, check_ga_ota_evolution, CollectionEvolutionEntry, EvolutionManifest,
    EvolutionRefusal, OtaEvolutionVerdict, SafeModeRefusal, VersionRange,
};
use std::collections::BTreeMap;

fn notes_manifest(
    shape_digest: u64,
    shape_ver: u32,
    op_ver: u32,
    store_ver: u32,
) -> EvolutionManifest {
    let mut collections = BTreeMap::new();
    collections.insert(
        "notes".into(),
        CollectionEvolutionEntry {
            sourced: true,
            shape_digest,
            shape: VersionRange::new(1, shape_ver),
            outbox_ops: Some(VersionRange::new(1, op_ver)),
        },
    );
    EvolutionManifest {
        collections,
        byte_store: VersionRange::new(2, store_ver),
        game_save: Some(VersionRange::new(3, 3)),
    }
}

#[test]
fn beta_ota_accepts_unchanged_sourced_collection_shape_and_ops() {
    let base = notes_manifest(0x1111, 1, 1, 2);
    let cand = notes_manifest(0x1111, 1, 1, 2);
    assert_eq!(
        check_beta_ota_evolution(&base, &cand),
        Ok(OtaEvolutionVerdict::RollbackSafe)
    );
}

#[test]
fn seeded_beta_ota_refuses_sourced_collection_shape_or_op_change() {
    let base = notes_manifest(0x1111, 1, 1, 2);
    let changed_digest = notes_manifest(0x2222, 1, 1, 2);
    assert_eq!(
        check_beta_ota_evolution(&base, &changed_digest),
        Err(EvolutionRefusal::BetaSourcedCollectionChange {
            collection: "notes".into()
        })
    );
    let changed_ops = notes_manifest(0x1111, 1, 2, 2);
    assert_eq!(
        check_beta_ota_evolution(&base, &changed_ops),
        Err(EvolutionRefusal::BetaSourcedCollectionChange {
            collection: "notes".into()
        })
    );
}

#[test]
fn ga_ota_requires_pre_staged_compatible_recovery_for_irreversible_migration() {
    let v1 = notes_manifest(0x1111, 1, 1, 2);
    let v2 = notes_manifest(0x2222, 2, 2, 2);
    assert_eq!(
        check_ga_ota_evolution(None, &v1, &v2),
        Err(EvolutionRefusal::RequiresStagedRecovery {
            surface: "collection.notes.shape".into(),
            recovery_max_reader: 1,
            candidate_written: 2,
        })
    );
    // Bridge generation staged on disk reads both v1 and v2.
    let mut bridge = notes_manifest(0x2222, 2, 2, 2);
    bridge.collections.get_mut("notes").unwrap().shape = VersionRange::new(1, 2);
    bridge.collections.get_mut("notes").unwrap().outbox_ops = Some(VersionRange::new(1, 2));
    assert_eq!(
        check_ga_ota_evolution(Some(&bridge), &v1, &v2),
        Ok(OtaEvolutionVerdict::AdmittedWithStagedRecovery)
    );
}

#[test]
fn safe_mode_refusal_triggers_only_on_e4_invariant_violation() {
    assert!(SafeModeRefusal::check_embedded(2, 1, 2).is_none());
    let refusal = SafeModeRefusal::check_embedded(3, 1, 2).expect("must fail closed");
    assert_eq!(refusal.on_disk_schema, 3);
    assert!(refusal
        .remediation
        .contains("without fetching an online hotfix"));
}
