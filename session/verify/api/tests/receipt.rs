//! The receipt's construction rules, each beside the seed it refuses: evidence no stronger
//! than its walk, a counterexample only when replayed to the same state, every fact once.
use exact_session_verify_api::*;

fn walked(cut: u64, merge: Merge) -> Walked {
    Walked {
        roots: vec!["/".into()],
        depth: 2,
        budget: 10,
        states: 3,
        deepest: 2,
        events: 4,
        cut,
        merge,
        exact_degraded: vec![],
        varied: vec![],
        fixed: vec![],
        elapsed_ms: 1,
    }
}

fn claims(facts: &[Fact]) -> Vec<Claim> {
    let unknown = |f: &Fact| Claim::unknown(*f, "an obligation".into(), String::new());
    facts.iter().map(unknown).collect()
}

#[test]
fn a_walk_that_merges_nothing_and_is_not_cut_is_exhaustive() {
    assert_eq!(Evidence::of(walked(0, Merge::Path)).kind(), "exhaustive");
}

#[test]
fn seeded_a_cut_or_merged_walk_is_only_tested() {
    assert_eq!(Evidence::of(walked(1, Merge::Path)).kind(), "tested");
    assert_eq!(Evidence::of(walked(0, Merge::Key)).kind(), "tested");
    assert_eq!(Evidence::of(walked(0, Merge::ExactState)).kind(), "exhaustive");
    assert_eq!(Evidence::of(walked(1, Merge::ExactState)).kind(), "tested");
    let mut degraded = walked(0, Merge::ExactState);
    degraded.exact_degraded.push("opaque: seeded".into());
    assert_eq!(Evidence::of(degraded).kind(), "tested");
}

#[test]
fn seeded_a_counterexample_reaching_another_state_is_refused() {
    let c = Counterexample { inputs: vec!["open /".into()] };
    let same = c.clone().replayed(7, 7, "1.00".into(), vec!["open /".into()]);
    assert!(same.is_ok());
    let other = c.replayed(7, 8, "1.00".into(), vec!["open /".into()]);
    assert!(other.unwrap_err().contains("does not replay"));
}

#[test]
fn seeded_a_receipt_missing_or_repeating_a_fact_is_refused() {
    assert!(Receipt::new("app".into(), vec![], claims(&Fact::ALL)).is_ok());
    let missing = Receipt::new("app".into(), vec![], claims(&Fact::ALL[1..]));
    assert!(missing.unwrap_err().contains("0 claims of `no-runtime-error`"));
    let mut twice = Fact::ALL.to_vec();
    twice.push(Fact::Controls);
    let twice = Receipt::new("app".into(), vec![], claims(&twice));
    assert!(twice.unwrap_err().contains("2 claims of `controls`"));
}

#[test]
fn a_receipt_with_a_false_claim_is_not_verified() {
    let c = Counterexample { inputs: vec!["open /".into()] };
    let replayed = c.replayed(1, 1, "1.00".into(), vec!["open /".into()]).unwrap();
    let mut all = claims(&Fact::ALL[..4]);
    let evidence = Evidence::of(walked(0, Merge::Key));
    all.push(Claim::refuted(Fact::Controls, evidence, replayed, "x".into(), vec![]));
    all.extend(claims(&Fact::ALL[5..]));
    let r = Receipt::new("app".into(), vec![], all).unwrap();
    assert_eq!(r.execution(), ExecutionOutcome::Failed);
    assert_eq!(r.coverage(), CoverageOutcome::Incomplete);
    assert!(!r.exit_ok());
    assert_eq!(r.verdict(), "not verified, incomplete (hostless): 0 held, 1 false, 6 unknown");
    assert!(r.to_string().contains("controls: false, tested ("));
}

fn all_exhaustive_claims() -> Vec<Claim> {
    Fact::ALL
        .into_iter()
        .map(|fact| {
            Claim::held(fact, Evidence::of(walked(0, Merge::Path)), "checked".into(), vec![])
        })
        .collect()
}

fn base_provenance() -> Provenance {
    Provenance {
        ui_engine: UiEngineKind::Core { version: "1".into() },
        rust_verified_on: RustArtifactKind::NativeAudited,
        rust_shipped_targets: vec![RustTarget::Native],
        js_verified_on: JsEngineKind::ShippedNative {
            name: "shipped-native".into(),
            deterministic_envelope: true,
        },
        js_shipped_targets: vec![JsTarget::NativeShipped],
        storage_model: StorageModelKind::DurabilityHonestDouble,
        geometry_oracle: GeometryOracle::InterimMonospace,
        actors: vec![ActorProvenance {
            name: "notes".into(),
            tier: EffectTier::DeterministicActor,
            language: ActorLanguage::Rust,
            qualified_determinism: true,
            assumed_protocols: vec![],
        }],
        external_sim: None,
        sampled_parity_held: false,
        all_paths_replayed_on_targets: false,
    }
}

#[test]
fn matched_qualified_provenance_preserves_exhaustive_and_complete() {
    let r = Receipt::with_provenance(
        "notes".into(),
        vec!["hostless".into()],
        all_exhaustive_claims(),
        vec![],
        base_provenance(),
    )
    .unwrap();
    assert_eq!(r.execution(), ExecutionOutcome::ZeroDefects);
    assert_eq!(r.coverage(), CoverageOutcome::Complete);
    assert!(r.exit_ok());
    assert!(r.verdict().starts_with("verified (hostless):"));
    assert!(r.incomplete_reasons().is_empty());
    assert!(matches!(
        r.claim(Fact::NoRuntimeError).outcome(),
        Outcome::Held { evidence: Evidence::Exhaustive(_) }
    ));
}

#[test]
fn seeded_exact_js_with_sampled_parity_cannot_claim_exhaustive_or_complete_for_shipped_js() {
    for target in [JsTarget::NativeShipped, JsTarget::WebBrowser] {
        let mut prov = base_provenance();
        prov.js_verified_on = JsEngineKind::ExactJsSim { ledger_digest: "abc".into() };
        prov.js_shipped_targets = vec![target];
        prov.sampled_parity_held = true;
        let r = Receipt::with_provenance(
            "app".into(),
            vec!["hostless".into()],
            all_exhaustive_claims(),
            vec![],
            prov,
        )
        .unwrap();
        assert_eq!(r.coverage(), CoverageOutcome::Incomplete);
        assert!(!r.exit_ok());
        assert!(r.verdict().starts_with("incomplete (hostless):"));
        assert!(!r.verdict().contains("verified"));
        assert!(matches!(
            r.claim(Fact::NoRuntimeError).outcome(),
            Outcome::Held { evidence: Evidence::Tested(_) }
        ));
    }
}

#[test]
fn seeded_wasmi_stand_in_cannot_claim_exhaustive_or_complete_for_native_rust() {
    let mut prov = base_provenance();
    prov.rust_verified_on = RustArtifactKind::WasmiStandIn;
    prov.rust_shipped_targets = vec![RustTarget::Native];
    prov.sampled_parity_held = true;
    let r = Receipt::with_provenance(
        "caltrain".into(),
        vec!["hostless".into()],
        all_exhaustive_claims(),
        vec![],
        prov,
    )
    .unwrap();
    assert_eq!(r.coverage(), CoverageOutcome::Incomplete);
    assert!(!r.exit_ok());
    assert!(r.incomplete_reasons().iter().any(|s| s.contains("wasmi stand-in")));
    assert!(matches!(
        r.claim(Fact::Controls).outcome(),
        Outcome::Held { evidence: Evidence::Tested(_) }
    ));
}

#[test]
fn seeded_unqualified_memory_or_missing_js_envelope_forces_incomplete_and_tested() {
    let mut no_env = base_provenance();
    no_env.js_verified_on = JsEngineKind::ShippedNative {
        name: "shipped-native".into(),
        deterministic_envelope: false,
    };
    let r1 =
        Receipt::with_provenance("app".into(), vec![], all_exhaustive_claims(), vec![], no_env)
            .unwrap();
    assert_eq!(r1.coverage(), CoverageOutcome::Incomplete);
    assert!(!r1.exit_ok());
    assert!(matches!(
        r1.claim(Fact::NoRuntimeError).outcome(),
        Outcome::Held { evidence: Evidence::Tested(_) }
    ));

    let mut bad_store = base_provenance();
    bad_store.storage_model = StorageModelKind::UnqualifiedMemory;
    bad_store.all_paths_replayed_on_targets = true;
    let r2 =
        Receipt::with_provenance("app".into(), vec![], all_exhaustive_claims(), vec![], bad_store)
            .unwrap();
    assert_eq!(r2.coverage(), CoverageOutcome::Incomplete);
    assert!(!r2.exit_ok());
    assert!(r2.incomplete_reasons().iter().any(|s| s.contains("Durability")));
    assert!(matches!(
        r2.claim(Fact::NoRuntimeError).outcome(),
        Outcome::Held { evidence: Evidence::Tested(_) }
    ));
}

#[test]
fn seeded_unfrozen_or_unnamed_external_sim_forces_incomplete_and_tested() {
    let mut frozen = base_provenance();
    frozen.external_sim = Some(ExternalSimProvenance {
        name: "fixture-sim".into(),
        version: "1.0.0".into(),
        capabilities: vec!["sync-v1".into()],
        frozen_clock: true,
        assumed_protocols: vec!["http-wire-v1".into()],
    });
    let ok = Receipt::with_provenance(
        "app".into(),
        vec!["hostless".into()],
        all_exhaustive_claims(),
        vec![],
        frozen,
    )
    .unwrap();
    assert_eq!(ok.coverage(), CoverageOutcome::Complete);
    assert!(ok.exit_ok());

    let mut unfrozen = base_provenance();
    unfrozen.external_sim = Some(ExternalSimProvenance {
        name: "fixture-sim".into(),
        version: "1.0.0".into(),
        capabilities: vec![],
        frozen_clock: false,
        assumed_protocols: vec![],
    });
    let r1 = Receipt::with_provenance(
        "app".into(),
        vec!["hostless".into()],
        all_exhaustive_claims(),
        vec![],
        unfrozen,
    )
    .unwrap();
    assert_eq!(r1.coverage(), CoverageOutcome::Incomplete);
    assert!(!r1.exit_ok());
    assert!(r1.incomplete_reasons().iter().any(|s| s.contains("frozen virtual clock")));
    assert!(matches!(
        r1.claim(Fact::NoRuntimeError).outcome(),
        Outcome::Held { evidence: Evidence::Tested(_) }
    ));

    let mut unnamed = base_provenance();
    unnamed.external_sim = Some(ExternalSimProvenance {
        name: "   ".into(),
        version: "1.0.0".into(),
        capabilities: vec![],
        frozen_clock: true,
        assumed_protocols: vec![],
    });
    let r2 = Receipt::with_provenance(
        "app".into(),
        vec!["hostless".into()],
        all_exhaustive_claims(),
        vec![],
        unnamed,
    )
    .unwrap();
    assert_eq!(r2.coverage(), CoverageOutcome::Incomplete);
    assert!(!r2.exit_ok());
    assert!(r2.incomplete_reasons().iter().any(|s| s.contains("missing a name")));
}

#[test]
fn seeded_all_four_execution_coverage_combinations_are_honest() {
    let ev = Evidence::of(walked(0, Merge::Path));
    let held_all: Vec<Claim> =
        Fact::ALL.iter().map(|f| Claim::held(*f, ev.clone(), String::new(), vec![])).collect();
    // 1. ZeroDefects + Complete -> verified, exit_ok = true
    let r_vc = Receipt::new("app".into(), vec![], held_all.clone()).unwrap();
    assert_eq!(r_vc.execution(), ExecutionOutcome::ZeroDefects);
    assert_eq!(r_vc.coverage(), CoverageOutcome::Complete);
    assert!(r_vc.exit_ok());
    assert_eq!(r_vc.verdict(), "verified (hostless): 7 held, 0 false, 0 unknown");

    // 2. ZeroDefects + Incomplete -> NEVER says "verified", exit_ok = false
    let mut with_unknown = held_all.clone();
    with_unknown[0] = Claim::unknown(Fact::ALL[0], "unbounded loop".into(), String::new());
    let r_zi = Receipt::new("app".into(), vec![], with_unknown).unwrap();
    assert_eq!(r_zi.execution(), ExecutionOutcome::ZeroDefects);
    assert_eq!(r_zi.coverage(), CoverageOutcome::Incomplete);
    assert!(!r_zi.exit_ok());
    assert!(!r_zi.verdict().contains("verified"));
    assert_eq!(r_zi.verdict(), "incomplete (hostless): 6 held, 0 false, 1 unknown");

    // 3. Failed + Complete -> fully checked failure
    let c = Counterexample { inputs: vec!["open /".into()] };
    let replayed = c.replayed(1, 1, "1.00".into(), vec!["open /".into()]).unwrap();
    let mut with_false = held_all;
    with_false[0] = Claim::refuted(Fact::ALL[0], ev, replayed, "bug".into(), vec![]);
    let r_fc = Receipt::new("app".into(), vec![], with_false).unwrap();
    assert_eq!(r_fc.execution(), ExecutionOutcome::Failed);
    assert_eq!(r_fc.coverage(), CoverageOutcome::Complete);
    assert!(!r_fc.exit_ok());
    assert_eq!(r_fc.verdict(), "not verified (hostless): 6 held, 1 false, 0 unknown");
}
