//! 120-trial-per-arm multi-model bake-off schedule generator, deterministic cross-surface
//! verifier, and honest offline-refusing live API runner (LLP 1210.001 D2 & D3).

use crate::grader::{grade_task, PairedTaskGrade};
use crate::stats::{
    bootstrap_median_ci, evaluate_d3_verdict, BootstrapCi, D3Verdict, PairedTrial,
    BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED,
};
use crate::tasks::{all_tasks, BakeoffTask};
use crate::tokenizer::sha256_hex;
use serde::{Deserialize, Serialize};

/// Number of independent repeats per model per task (LLP 1210.001 D2: 12 × 5 × 2 = 120/arm).
pub const REPEATS_PER_MODEL_TASK: u8 = 5;

/// Arm order randomized per paired trial to prevent order bias.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArmOrder {
    /// Run Contract first, then bounded TSX (with zero cross-arm context).
    ContractFirst,
    /// Run bounded TSX first, then Contract (with zero cross-arm context).
    TsxFirst,
}

/// One scheduled paired trial in the 120-trial-per-arm protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledPair {
    /// Sequential pair number (`0..120`).
    pub pair_index: usize,
    /// Model tier (`"frontier"` or `"fast"`).
    pub model_tier: String,
    /// Model identifier.
    pub model_id: String,
    /// Task identifier.
    pub task_id: String,
    /// Repeat index (`0..5`).
    pub repeat: u8,
    /// Randomized arm execution order.
    pub arm_order: ArmOrder,
    /// SHA-256 digest of the shared prompt brief.
    pub brief_sha256: String,
}

/// Complete deterministic cross-surface verification and D3 evaluation report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakeoffReport {
    /// Protocol identifier.
    pub protocol: String,
    /// Total scheduled paired trials per arm for full live protocol (`120`).
    pub scheduled_paired_trials_per_arm: usize,
    /// Actual live external LLM API trials executed (`0` in offline sandbox).
    pub live_api_trials_executed: usize,
    /// Per-task deterministic cross-surface grades across all 12 tasks.
    pub task_grades: Vec<PairedTaskGrade>,
    /// Bootstrap 95% CI of deterministic Contract source tokens across the 12 tasks.
    pub deterministic_contract_source_tokens_ci: BootstrapCi,
    /// Bootstrap 95% CI of deterministic bounded-TSX source tokens across the 12 tasks.
    pub deterministic_tsx_source_tokens_ci: BootstrapCi,
    /// Bootstrap 95% CI of per-task source token reduction `% = (contract - tsx) / contract * 100`.
    pub deterministic_token_reduction_pct_ci: BootstrapCi,
    /// Count of tasks where both arms lowered to byte-for-byte identical semantic Plan IR.
    pub plan_ir_identical_count: usize,
    /// Count of tasks passing all external checks on Contract.
    pub contract_all_pass_count: usize,
    /// Count of tasks passing all external checks on bounded TSX.
    pub tsx_all_pass_count: usize,
    /// LLP 1210.001 D3 total-ordering verdict over recorded live trials (`0` when offline).
    pub d3_verdict: D3Verdict,
}

/// Build the deterministic randomized 120-trial-per-arm schedule (2 fixed models × 12 tasks × 5 repeats).
pub fn build_schedule(frontier_model: &str, fast_model: &str) -> Vec<ScheduledPair> {
    let tasks = all_tasks();
    let models = [("frontier", frontier_model), ("fast", fast_model)];
    let mut rng = crate::stats::Rng::new(BOOTSTRAP_SEED ^ 0x1210_0001);
    let mut schedule = Vec::with_capacity(tasks.len() * (REPEATS_PER_MODEL_TASK as usize) * 2);
    let mut idx = 0usize;
    for (tier, model_id) in models {
        for task in &tasks {
            let brief_sha256 = sha256_hex(task.brief);
            for repeat in 0..REPEATS_PER_MODEL_TASK {
                let arm_order = if rng.next_u64() & 1 == 0 {
                    ArmOrder::ContractFirst
                } else {
                    ArmOrder::TsxFirst
                };
                schedule.push(ScheduledPair {
                    pair_index: idx,
                    model_tier: tier.to_owned(),
                    model_id: model_id.to_owned(),
                    task_id: task.id.to_owned(),
                    repeat,
                    arm_order,
                    brief_sha256: brief_sha256.clone(),
                });
                idx += 1;
            }
        }
    }
    schedule
}

/// Run the full deterministic cross-surface verification suite across all 12 tasks and compute
/// bootstrap 95% CIs (10,000 resamples) plus the LLP 1210.001 D3 verdict.
pub fn run_deterministic_verification(live_trials: &[PairedTrial]) -> BakeoffReport {
    let tasks: Vec<BakeoffTask> = all_tasks();
    let mut task_grades = Vec::with_capacity(tasks.len());
    for (i, task) in tasks.iter().enumerate() {
        task_grades.push(grade_task(task, (i as u64) + 1));
    }

    let c_toks: Vec<f64> = task_grades
        .iter()
        .map(|g| g.contract.source_tokens as f64)
        .collect();
    let t_toks: Vec<f64> = task_grades
        .iter()
        .map(|g| g.tsx.source_tokens as f64)
        .collect();
    let deltas: Vec<f64> = task_grades
        .iter()
        .map(|g| g.source_token_reduction_pct)
        .collect();

    let deterministic_contract_source_tokens_ci =
        bootstrap_median_ci(&c_toks, BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED);
    let deterministic_tsx_source_tokens_ci =
        bootstrap_median_ci(&t_toks, BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED ^ 0x1111_2222);
    let deterministic_token_reduction_pct_ci =
        bootstrap_median_ci(&deltas, BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED ^ 0x3333_4444);

    let plan_ir_identical_count = task_grades
        .iter()
        .filter(|g| g.plan_ir_byte_identical)
        .count();
    let contract_all_pass_count = task_grades
        .iter()
        .filter(|g| g.contract.passed_all())
        .count();
    let tsx_all_pass_count = task_grades.iter().filter(|g| g.tsx.passed_all()).count();

    let d3_verdict = evaluate_d3_verdict(live_trials);

    BakeoffReport {
        protocol:
            "LLP 1210.001 D2/D3 (12 tasks x 5 repeats x 2 fixed models = 120 paired trials/arm)"
                .to_owned(),
        scheduled_paired_trials_per_arm: tasks.len() * (REPEATS_PER_MODEL_TASK as usize) * 2,
        live_api_trials_executed: live_trials.len(),
        task_grades,
        deterministic_contract_source_tokens_ci,
        deterministic_tsx_source_tokens_ci,
        deterministic_token_reduction_pct_ci,
        plan_ir_identical_count,
        contract_all_pass_count,
        tsx_all_pass_count,
        d3_verdict,
    }
}

/// Check live API configuration for running the 120-trial-per-arm multi-model protocol.
/// Refuses loudly when credentials are absent so offline runs never fabricate model output.
pub fn check_live_api_credentials() -> Result<(String, String), String> {
    let endpoint = std::env::var("EXACT_BAKEOFF_ENDPOINT").ok();
    let api_key = std::env::var("EXACT_BAKEOFF_API_KEY").ok();
    match (endpoint, api_key) {
        (Some(ep), Some(key)) if !ep.trim().is_empty() && !key.trim().is_empty() => Ok((ep, key)),
        _ => Err(
            "live multi-model execution requires `EXACT_BAKEOFF_ENDPOINT` and `EXACT_BAKEOFF_API_KEY` in the environment; refusing to fabricate live API trials in an offline sandbox".to_owned(),
        ),
    }
}
