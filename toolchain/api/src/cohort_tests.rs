use super::*;

#[test]
fn per_cohort_ota_pins_each_cohort_to_its_receipt_toolchain_and_refuses_unknown_surface() {
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let cohorts = vec![
        CohortReceipt {
            binary_version: "1.0.0-rc.1".into(),
            toolchain_release: "1.0.0-rc.1".into(),
            toolchain_sha256: sha_a.clone(),
            linked_surfaces: vec!["core".into(), "store.collection".into()],
        },
        CohortReceipt {
            binary_version: "1.0.0-rc.2".into(),
            toolchain_release: "1.0.0-rc.2".into(),
            toolchain_sha256: sha_b.clone(),
            linked_surfaces: vec![
                "core".into(),
                "store.collection".into(),
                "camera.capture".into(),
            ],
        },
    ];
    let plans = plan_per_cohort_ota(&cohorts, &["core", "store.collection"]).unwrap();
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[0].toolchain_sha256, sha_a);
    assert_eq!(plans[1].toolchain_sha256, sha_b);

    // Seeded: candidate requiring a surface absent from rc.1 is refused (P13).
    assert_eq!(
        plan_per_cohort_ota(&cohorts, &["core", "camera.capture"]),
        Err(CohortRefusal::UnsupportedLinkedSurface {
            binary_version: "1.0.0-rc.1".into(),
            surface: "camera.capture".into(),
        })
    );

    // Seeded: invalid/unpinned SHA-256 digest is refused.
    let bad = vec![CohortReceipt {
        binary_version: "1.0.0-rc.1".into(),
        toolchain_release: "1.0.0-rc.1".into(),
        toolchain_sha256: "not-a-sha256".into(),
        linked_surfaces: vec!["core".into()],
    }];
    assert!(matches!(
        plan_per_cohort_ota(&bad, &["core"]),
        Err(CohortRefusal::InvalidToolchainDigest { .. })
    ));
}

#[test]
fn exact_update_plans_rc1_to_rc2_codemods_manual_steps_and_refuses_downgrade() {
    let manifest = r#"{ "name": "shop", "toolchainRelease": "1.0.0-rc.1" }"#;
    let src = "import { x } from \"@exact/legacy-http\";\n// uses storage.sqlite here\n";
    let plan = plan_exact_update("1.0.0-rc.1", "1.0.0-rc.2", manifest, &[("app.ts", src)]).unwrap();
    assert_eq!(plan.edits.len(), 2);
    assert!(plan.edits[0]
        .updated_content
        .contains("\"toolchainRelease\": \"1.0.0-rc.2\""));
    assert!(plan.edits[1].updated_content.contains("\"@exact/http\""));
    assert_eq!(plan.manual_steps.len(), 1);
    assert_eq!(plan.manual_steps[0].file, "app.ts");
    assert_eq!(plan.manual_steps[0].line, 2);

    // Seeded: downgrade rc.2 -> rc.1 is refused.
    assert!(plan_exact_update("1.0.0-rc.2", "1.0.0-rc.1", manifest, &[]).is_err());
    // Upgrading rc.2 -> 1.0.0 final is admitted.
    assert!(plan_exact_update(
        "1.0.0-rc.2",
        "1.0.0",
        r#"{ "toolchainRelease": "1.0.0-rc.2" }"#,
        &[]
    )
    .is_ok());
}

#[test]
fn resolve_cohort_release_finds_historical_pins_and_refuses_withdrawn() {
    let mut parts = BTreeMap::new();
    parts.insert(
        "ios-dev-host".into(),
        CatalogPartPin {
            sha256: "c".repeat(64),
            archive_bytes: 1_800_000,
        },
    );
    let rows = vec![
        CatalogReleasePin {
            sequence: 1,
            signed_at: 1000,
            commit: "1".repeat(40),
            version: Some("1.0.0-rc.1".into()),
            status: CatalogReleaseStatus::Active,
            record_sha256: "a".repeat(64),
            core_sha256: "b".repeat(64),
            core_bytes: 42_000,
            parts: parts.clone(),
        },
        CatalogReleasePin {
            sequence: 2,
            signed_at: 2000,
            commit: "2".repeat(40),
            version: Some("1.0.0-rc.2".into()),
            status: CatalogReleaseStatus::Withdrawn,
            record_sha256: "d".repeat(64),
            core_sha256: "e".repeat(64),
            core_bytes: 43_000,
            parts,
        },
    ];
    let pin = resolve_cohort_release(&rows, "1.0.0-rc.1", false).unwrap();
    assert_eq!(pin.sequence, 1);
    assert_eq!(pin.parts["ios-dev-host"].sha256, "c".repeat(64));
    assert_eq!(
        resolve_cohort_release(&rows, &"1".repeat(40), false)
            .unwrap()
            .sequence,
        1
    );
    assert_eq!(
        resolve_cohort_release(&rows, "1.0.0-rc.2", false),
        Err(CohortRefusal::WithdrawnRelease {
            selector: "1.0.0-rc.2".into(),
            sequence: 2,
        })
    );
    assert_eq!(
        resolve_cohort_release(&rows, "1.0.0-rc.2", true)
            .unwrap()
            .sequence,
        2
    );
    assert_eq!(
        resolve_cohort_release(&rows, "9.9.9", false),
        Err(CohortRefusal::ReleaseNotFound {
            selector: "9.9.9".into(),
        })
    );
}
