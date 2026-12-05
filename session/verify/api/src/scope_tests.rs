use super::*;

#[test]
fn seeded_missing_android_host_fails_closed_incomplete() {
    let receipt = Receipt::host_unavailable(
        "apps/notes".into(),
        Scope::Android,
        "no booted Android emulator or attached ADB device",
    );
    assert_eq!(receipt.scope(), Scope::Android);
    assert_eq!(receipt.execution(), ExecutionOutcome::ZeroDefects);
    assert_eq!(receipt.coverage(), CoverageOutcome::Incomplete);
    assert!(!receipt.exit_ok(), "missing requested Android host must NEVER exit 0");
    assert!(receipt.verdict().starts_with("incomplete (android):"));
}

#[test]
fn warm_changed_scope_enumerates_deferred_obligations() {
    let walk = Walked {
        roots: vec!["/".into()],
        depth: 4,
        budget: 100,
        states: 5,
        deepest: 2,
        events: 5,
        cut: 0,
        merge: Merge::Path,
        exact_degraded: vec![],
        varied: vec!["changed-states".into()],
        fixed: vec!["default-prefs".into()],
        elapsed_ms: 120,
    };
    let claims = Fact::ALL
        .into_iter()
        .map(|f| Claim::held(f, Evidence::Exhaustive(walk.clone()), "ok".into(), vec![]))
        .collect();
    let deferred = vec![
        DeferredObligation {
            scope: Scope::Ios,
            check: "simulator-accessibility".into(),
            reason: "deferred to exact verify --mobile".into(),
        },
        DeferredObligation {
            scope: Scope::Android,
            check: "talkback-accessibility".into(),
            reason: "deferred to exact verify --mobile".into(),
        },
    ];
    let receipt = Receipt::with_scope(
        "apps/shop".into(),
        Scope::Web,
        vec!["changed-only".into()],
        claims,
        vec![],
        deferred,
    )
    .unwrap();
    assert!(receipt.exit_ok());
    assert_eq!(receipt.deferred_obligations().len(), 2);
    assert!(receipt.verdict().starts_with("verified (web):"));
}

#[test]
fn game_lane_receipt_enforces_three_arch_digest_equality_and_fails_closed_on_missing_leg() {
    let ok = Receipt::for_game_lane(
        "apps/chronobounce".into(),
        "0xdeadbeef",
        &[
            GameArchLeg {
                arch: "aarch64-apple-darwin".into(),
                digest: Some("0xdeadbeef".into()),
                reason: None,
            },
            GameArchLeg {
                arch: "x86_64-apple-darwin".into(),
                digest: Some("0xdeadbeef".into()),
                reason: None,
            },
            GameArchLeg {
                arch: "wasm32-unknown-unknown".into(),
                digest: Some("0xdeadbeef".into()),
                reason: None,
            },
        ],
        vec![DeferredObligation {
            scope: Scope::Game,
            check: "physical-device-frame-pacing".into(),
            reason: "async hourly device lane".into(),
        }],
    );
    assert!(ok.exit_ok());
    assert_eq!(ok.scope(), Scope::Game);

    // Seeded missing wasm32 leg fails closed (Incomplete).
    let missing_leg = Receipt::for_game_lane(
        "apps/plant-life".into(),
        "0xdeadbeef",
        &[
            GameArchLeg {
                arch: "aarch64-apple-darwin".into(),
                digest: Some("0xdeadbeef".into()),
                reason: None,
            },
            GameArchLeg {
                arch: "wasm32-unknown-unknown".into(),
                digest: None,
                reason: Some("wasm target not built".into()),
            },
        ],
        vec![],
    );
    assert_eq!(missing_leg.coverage(), CoverageOutcome::Incomplete);
    assert!(!missing_leg.exit_ok());

    // Seeded cross-architecture digest divergence fails execution (Failed).
    let diverged = Receipt::for_game_lane(
        "apps/plant-life".into(),
        "0xdeadbeef",
        &[
            GameArchLeg {
                arch: "aarch64-apple-darwin".into(),
                digest: Some("0xdeadbeef".into()),
                reason: None,
            },
            GameArchLeg {
                arch: "x86_64-apple-darwin".into(),
                digest: Some("0xbadc0ffe".into()),
                reason: None,
            },
        ],
        vec![],
    );
    assert_eq!(diverged.execution(), ExecutionOutcome::Failed);
    assert!(!diverged.exit_ok());
}
