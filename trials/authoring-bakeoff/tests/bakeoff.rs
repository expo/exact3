//! End-to-end verification tests for all 12 bake-off tasks, Plan IR identity,
//! CoreEngine / modules/door execution, Forma P19 round-trip, bootstrap 95% CIs,
//! and every branch of the LLP 1210.001 D3 total-ordering verdict calculator.

use authoring_bakeoff::runner::{
    build_schedule, check_live_api_credentials, run_deterministic_verification, ArmOrder,
};
use authoring_bakeoff::stats::{
    bootstrap_median_ci, evaluate_d3_verdict, PairedTrial, SelectedSurface, BOOTSTRAP_RESAMPLES,
    BOOTSTRAP_SEED,
};
use authoring_bakeoff::tasks::{all_tasks, TaskClass};

#[test]
fn twelve_tasks_cover_all_six_classes_with_two_tasks_each() {
    let tasks = all_tasks();
    assert_eq!(tasks.len(), 12);
    for class in [
        TaskClass::FormsAndValidation,
        TaskClass::AsyncDataAndOffline,
        TaskClass::MultiScreenNavigation,
        TaskClass::ComponentReuseAndComposition,
        TaskClass::DebuggingAndDefectRepair,
        TaskClass::NativeIntegrationAndVisualEdit,
    ] {
        let count = tasks.iter().filter(|t| t.class == class).count();
        assert_eq!(count, 2, "class {:?} must have exactly 2 tasks", class);
    }
}

#[test]
fn all_twelve_tasks_pass_external_grading_and_lower_to_identical_plan_ir() {
    let report = run_deterministic_verification(&[]);
    assert_eq!(report.scheduled_paired_trials_per_arm, 120);
    assert_eq!(report.live_api_trials_executed, 0);

    for grade in &report.task_grades {
        assert!(
            grade.contract.passed_all(),
            "Contract arm failed on {}: {:?}",
            grade.task_id,
            grade.contract.notes
        );
        assert!(
            grade.tsx.passed_all(),
            "Bounded-TSX arm failed on {}: {:?}",
            grade.task_id,
            grade.tsx.notes
        );
        assert!(
            grade.plan_ir_byte_identical,
            "Plan IR semantic bytes diverged on {}",
            grade.task_id
        );
        assert!(
            grade.launch_set_identical,
            "LaunchSet diverged on {}",
            grade.task_id
        );
    }

    assert_eq!(report.plan_ir_identical_count, 12);
    assert_eq!(report.contract_all_pass_count, 12);
    assert_eq!(report.tsx_all_pass_count, 12);

    // Offline deterministic verification has 0 live API trials, so D3 cleanly selects Contract.
    assert_eq!(report.d3_verdict.winner, SelectedSurface::Contract);
    // Bounded TSX is structurally more verbose than Contract (median token reduction < 0%).
    assert!(
        report.deterministic_token_reduction_pct_ci.median < 0.0,
        "expected bounded TSX to use more structural tokens than Contract, got {:.2}%",
        report.deterministic_token_reduction_pct_ci.median
    );
}

#[test]
fn randomized_schedule_has_120_paired_trials_balanced_across_two_models() {
    let schedule = build_schedule("model-frontier-a", "model-fast-b");
    assert_eq!(schedule.len(), 120);
    assert_eq!(
        schedule
            .iter()
            .filter(|s| s.model_tier == "frontier")
            .count(),
        60
    );
    assert_eq!(
        schedule.iter().filter(|s| s.model_tier == "fast").count(),
        60
    );
    let c_first = schedule
        .iter()
        .filter(|s| s.arm_order == ArmOrder::ContractFirst)
        .count();
    let t_first = schedule
        .iter()
        .filter(|s| s.arm_order == ArmOrder::TsxFirst)
        .count();
    assert!(c_first > 0 && t_first > 0, "arm order must be randomized");
}

#[test]
fn bootstrap_ci_is_deterministic_and_ordered() {
    let data = [100.0, 110.0, 120.0, 130.0, 140.0, 150.0];
    let a = bootstrap_median_ci(&data, BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED);
    let b = bootstrap_median_ci(&data, BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED);
    assert_eq!(a, b);
    assert!(a.ci_low <= a.median && a.median <= a.ci_high);
}

fn synthetic_trials(
    c_tokens: f64,
    t_frontier_tokens: f64,
    t_fast_tokens: f64,
    c_first_pass: bool,
    t_first_pass: bool,
    t_forma_ok: bool,
    t_escaped: bool,
) -> Vec<PairedTrial> {
    let mut out = Vec::with_capacity(120);
    for (tier, t_tok) in [("frontier", t_frontier_tokens), ("fast", t_fast_tokens)] {
        for task in 0..12 {
            for repeat in 0..5 {
                out.push(PairedTrial {
                    model_tier: tier.to_owned(),
                    task_id: format!("T{:02}", task + 1),
                    repeat,
                    contract_tokens: c_tokens + (task as f64) * 5.0,
                    tsx_tokens: t_tok + (task as f64) * 5.0,
                    contract_final_pass: true,
                    tsx_final_pass: true,
                    contract_first_pass: c_first_pass,
                    tsx_first_pass: t_first_pass,
                    contract_escaped_defect: false,
                    tsx_escaped_defect: t_escaped,
                    contract_forma_roundtrip: true,
                    tsx_forma_roundtrip: t_forma_ok,
                });
            }
        }
    }
    out
}

#[test]
fn d3_total_ordering_covers_every_decision_branch_with_zero_dead_zone() {
    // 1. TSX wins via >= 15% median token reduction with non-overlapping 95% CI on both models.
    let tsx_wins_tokens = synthetic_trials(1000.0, 800.0, 810.0, true, true, true, false);
    let v1 = evaluate_d3_verdict(&tsx_wins_tokens);
    assert_eq!(v1.winner, SelectedSurface::BoundedTsx);
    assert!(v1.token_reduction_pct >= 15.0);
    assert!(v1.token_cis_non_overlapping);

    // 2. Contract wins on marginal 10% token reduction (< 15% threshold).
    let marginal = synthetic_trials(1000.0, 900.0, 900.0, true, true, true, false);
    let v2 = evaluate_d3_verdict(&marginal);
    assert_eq!(v2.winner, SelectedSurface::Contract);

    // 3. Contract wins if fast model regresses even when frontier saves >= 25%.
    let fast_regresses = synthetic_trials(1000.0, 650.0, 1020.0, true, true, true, false);
    let v3 = evaluate_d3_verdict(&fast_regresses);
    assert_eq!(v3.winner, SelectedSurface::Contract);

    // 4. TSX wins via >= 10 pp first-pass improvement (CI > 0) within <= 105% token cost.
    let tsx_wins_first_pass = synthetic_trials(1000.0, 1020.0, 1030.0, false, true, true, false);
    let v4 = evaluate_d3_verdict(&tsx_wins_first_pass);
    assert_eq!(v4.winner, SelectedSurface::BoundedTsx);
    assert!(v4.first_pass_diff_pp.median >= 10.0 && v4.first_pass_diff_pp.ci_low > 0.0);

    // 5. Disqualifier gate: Forma P19 < 100% disqualifies TSX even with 25% token reduction.
    let forma_regressed = synthetic_trials(1000.0, 750.0, 750.0, true, true, false, false);
    let v5 = evaluate_d3_verdict(&forma_regressed);
    assert_eq!(v5.winner, SelectedSurface::Contract);

    // 6. Disqualifier gate: escaped defects > +2 pp disqualifies TSX even with 25% token reduction.
    let escaped_regressed = synthetic_trials(1000.0, 750.0, 750.0, true, true, true, true);
    let v6 = evaluate_d3_verdict(&escaped_regressed);
    assert_eq!(v6.winner, SelectedSurface::Contract);
}

#[test]
fn offline_sandbox_refuses_to_fabricate_live_api_runs() {
    if std::env::var("EXACT_BAKEOFF_API_KEY").is_err() {
        let err = check_live_api_credentials().expect_err("offline run must refuse");
        assert!(err.contains("refusing to fabricate"));
    }
}
