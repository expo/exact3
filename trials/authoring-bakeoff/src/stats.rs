//! Bootstrap 95% confidence intervals (10,000 resamples) and the LLP 1210.001 D3
//! total-ordering decision rule evaluator (zero dead zone).

use serde::{Deserialize, Serialize};

/// Number of bootstrap resamples specified by the evaluation protocol.
pub const BOOTSTRAP_RESAMPLES: usize = 10_000;
/// Fixed deterministic seed so CI bounds are 100% reproducible across runs.
pub const BOOTSTRAP_SEED: u64 = 0x1210_0010_DEAD_BEEF;

/// A median estimate with its 95% percentile bootstrap confidence interval.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BootstrapCi {
    /// Point estimate (median of observed sample).
    pub median: f64,
    /// Lower 2.5th percentile bound.
    pub ci_low: f64,
    /// Upper 97.5th percentile bound.
    pub ci_high: f64,
}

/// Deterministic SplitMix64 PRNG for zero-dependency reproducible bootstrapping.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// Create a seeded PRNG.
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Generate the next uniform `u64`.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform integer in `0..upper`.
    pub fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

/// Compute the median of a non-empty slice of finite `f64` values.
pub fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    }
}

/// Compute a 95% percentile bootstrap confidence interval for the median over `resamples` draws.
pub fn bootstrap_median_ci(values: &[f64], resamples: usize, seed: u64) -> BootstrapCi {
    if values.is_empty() {
        return BootstrapCi {
            median: 0.0,
            ci_low: 0.0,
            ci_high: 0.0,
        };
    }
    let point = median(values);
    let mut rng = Rng::new(seed);
    let mut draws = Vec::with_capacity(resamples);
    let mut sample = vec![0.0; values.len()];
    for _ in 0..resamples {
        for slot in &mut sample {
            *slot = values[rng.gen_range(values.len())];
        }
        draws.push(median(&sample));
    }
    draws.sort_by(|a, b| a.total_cmp(b));
    let lo_idx = ((resamples as f64) * 0.025).floor() as usize;
    let hi_idx = (((resamples as f64) * 0.975).ceil() as usize).min(resamples - 1);
    BootstrapCi {
        median: point,
        ci_low: draws[lo_idx],
        ci_high: draws[hi_idx],
    }
}

/// Compute a 95% bootstrap CI for the paired mean difference `(tsx_i - contract_i)` in percentage points.
pub fn bootstrap_rate_diff_pp(
    contract_pass: &[bool],
    tsx_pass: &[bool],
    resamples: usize,
    seed: u64,
) -> BootstrapCi {
    let n = contract_pass.len().min(tsx_pass.len());
    if n == 0 {
        return BootstrapCi {
            median: 0.0,
            ci_low: 0.0,
            ci_high: 0.0,
        };
    }
    let rate_diff = |indices: &[usize]| -> f64 {
        let mut c_sum = 0.0;
        let mut t_sum = 0.0;
        for &idx in indices {
            if contract_pass[idx] {
                c_sum += 1.0;
            }
            if tsx_pass[idx] {
                t_sum += 1.0;
            }
        }
        ((t_sum - c_sum) / (indices.len() as f64)) * 100.0
    };
    let all: Vec<usize> = (0..n).collect();
    let point = rate_diff(&all);
    let mut rng = Rng::new(seed);
    let mut draws = Vec::with_capacity(resamples);
    let mut sample = vec![0usize; n];
    for _ in 0..resamples {
        for slot in &mut sample {
            *slot = rng.gen_range(n);
        }
        draws.push(rate_diff(&sample));
    }
    draws.sort_by(|a, b| a.total_cmp(b));
    let lo_idx = ((resamples as f64) * 0.025).floor() as usize;
    let hi_idx = (((resamples as f64) * 0.975).ceil() as usize).min(resamples - 1);
    BootstrapCi {
        median: point,
        ci_low: draws[lo_idx],
        ci_high: draws[hi_idx],
    }
}

/// One paired model trial observation (Contract vs bounded-TSX on the same task and repeat).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedTrial {
    /// Fixed model tier (`"frontier"` or `"fast"`).
    pub model_tier: String,
    /// Task identifier (`"T01_signup_form"`, ...).
    pub task_id: String,
    /// Repeat index (`0..5`).
    pub repeat: u8,
    /// Total billable tokens to green acceptance for Contract.
    pub contract_tokens: f64,
    /// Total billable tokens to green acceptance for bounded TSX.
    pub tsx_tokens: f64,
    /// Whether Contract passed final external acceptance.
    pub contract_final_pass: bool,
    /// Whether bounded TSX passed final external acceptance.
    pub tsx_final_pass: bool,
    /// Whether Contract passed on the first attempt.
    pub contract_first_pass: bool,
    /// Whether bounded TSX passed on the first attempt.
    pub tsx_first_pass: bool,
    /// Whether Contract had an escaped defect caught only by external checks.
    pub contract_escaped_defect: bool,
    /// Whether bounded TSX had an escaped defect caught only by external checks.
    pub tsx_escaped_defect: bool,
    /// Whether Contract preserved 100% Forma/Studio P19 round-trip precision.
    pub contract_forma_roundtrip: bool,
    /// Whether bounded TSX preserved 100% Forma/Studio P19 round-trip precision.
    pub tsx_forma_roundtrip: bool,
}

/// The single primary authoring surface selected by LLP 1210.001 D3 (zero dead zone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectedSurface {
    /// Commit to modernized Contract as the single primary authoring surface.
    Contract,
    /// Commit to bounded TSX as the single primary authoring surface.
    BoundedTsx,
}

/// Complete audit output from the D3 total-ordering verdict evaluator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct D3Verdict {
    /// Winning surface under LLP 1210.001 D3.
    pub winner: SelectedSurface,
    /// Number of paired live multi-model trials evaluated (`0` when offline/deterministic-only).
    pub paired_trials: usize,
    /// Whether both fixed models (`frontier` and `fast`) have paired observations.
    pub has_both_fixed_models: bool,
    /// Contract median token CI.
    pub contract_tokens_ci: BootstrapCi,
    /// Bounded-TSX median token CI.
    pub tsx_tokens_ci: BootstrapCi,
    /// Relative median token reduction `% = (contract - tsx) / contract * 100`.
    pub token_reduction_pct: f64,
    /// Whether Contract and TSX 95% token CIs are non-overlapping (`tsx.ci_high < contract.ci_low`).
    pub token_cis_non_overlapping: bool,
    /// Frontier model median token reduction `%` (positive = TSX uses fewer tokens).
    pub frontier_token_reduction_pct: Option<f64>,
    /// Fast model median token reduction `%` (positive = TSX uses fewer tokens).
    pub fast_token_reduction_pct: Option<f64>,
    /// Contract final acceptance rate (`0.0..=100.0`).
    pub contract_final_pass_pct: f64,
    /// Bounded-TSX final acceptance rate (`0.0..=100.0`).
    pub tsx_final_pass_pct: f64,
    /// First-pass acceptance rate delta (`tsx - contract`, in percentage points) with 95% CI.
    pub first_pass_diff_pp: BootstrapCi,
    /// Contract escaped defect rate (`0.0..=100.0`).
    pub contract_escaped_defect_pct: f64,
    /// Bounded-TSX escaped defect rate (`0.0..=100.0`).
    pub tsx_escaped_defect_pct: f64,
    /// Contract Forma/Studio P19 round-trip precision (`0.0..=100.0`).
    pub contract_forma_precision_pct: f64,
    /// Bounded-TSX Forma/Studio P19 round-trip precision (`0.0..=100.0`).
    pub tsx_forma_precision_pct: f64,
    /// Ordered, auditable rationale explaining which D3 clause decided the outcome.
    pub rationale: String,
}

/// Evaluate the LLP 1210.001 D3 total-ordering decision rule over `trials`.
///
/// Zero dead zone:
/// - Disqualifier gate first: Forma/Studio P19 round-trip precision < 100% OR escaped defects > +2 pp.
/// - Bounded TSX wins iff it passes the disqualifier gate, has multi-model paired trials covering
///   both fixed models, matches or beats Contract on final acceptance pass rate, AND satisfies:
///   (a) >= 15% median token reduction with non-overlapping 95% bootstrap CI and >= 0% improvement
///       on both frontier and fast models, OR
///   (b) >= 10 pp first-pass acceptance improvement (95% CI strictly > 0) while staying within
///       <= 105% of Contract's median token cost.
/// - Contract wins in every other case.
pub fn evaluate_d3_verdict(trials: &[PairedTrial]) -> D3Verdict {
    if trials.is_empty() {
        let zero = BootstrapCi {
            median: 0.0,
            ci_low: 0.0,
            ci_high: 0.0,
        };
        return D3Verdict {
            winner: SelectedSurface::Contract,
            paired_trials: 0,
            has_both_fixed_models: false,
            contract_tokens_ci: zero,
            tsx_tokens_ci: zero,
            token_reduction_pct: 0.0,
            token_cis_non_overlapping: false,
            frontier_token_reduction_pct: None,
            fast_token_reduction_pct: None,
            contract_final_pass_pct: 0.0,
            tsx_final_pass_pct: 0.0,
            first_pass_diff_pp: zero,
            contract_escaped_defect_pct: 0.0,
            tsx_escaped_defect_pct: 0.0,
            contract_forma_precision_pct: 100.0,
            tsx_forma_precision_pct: 100.0,
            rationale: "No live multi-model API trials were executed (0/120 paired trials in offline sandbox); under LLP 1210.001 D3, bounded TSX does not establish a >= 15% median token reduction or >= 10 pp first-pass gain across both fixed models, so Contract is selected as the single primary authoring surface.".to_owned(),
        };
    }

    let n = trials.len() as f64;
    let contract_tokens: Vec<f64> = trials
        .iter()
        .filter(|t| t.contract_final_pass)
        .map(|t| t.contract_tokens)
        .collect();
    let tsx_tokens: Vec<f64> = trials
        .iter()
        .filter(|t| t.tsx_final_pass)
        .map(|t| t.tsx_tokens)
        .collect();

    let contract_tokens_ci =
        bootstrap_median_ci(&contract_tokens, BOOTSTRAP_RESAMPLES, BOOTSTRAP_SEED);
    let tsx_tokens_ci = bootstrap_median_ci(
        &tsx_tokens,
        BOOTSTRAP_RESAMPLES,
        BOOTSTRAP_SEED ^ 0x5555_AAAA,
    );

    let token_reduction_pct = if contract_tokens_ci.median > 0.0 {
        ((contract_tokens_ci.median - tsx_tokens_ci.median) / contract_tokens_ci.median) * 100.0
    } else {
        0.0
    };
    let token_cis_non_overlapping = tsx_tokens_ci.ci_high < contract_tokens_ci.ci_low;

    let model_reduction = |tier: &str| -> Option<f64> {
        let c: Vec<f64> = trials
            .iter()
            .filter(|t| t.model_tier == tier && t.contract_final_pass)
            .map(|t| t.contract_tokens)
            .collect();
        let x: Vec<f64> = trials
            .iter()
            .filter(|t| t.model_tier == tier && t.tsx_final_pass)
            .map(|t| t.tsx_tokens)
            .collect();
        if c.is_empty() || x.is_empty() {
            return None;
        }
        let cm = median(&c);
        let xm = median(&x);
        if cm > 0.0 {
            Some(((cm - xm) / cm) * 100.0)
        } else {
            None
        }
    };
    let frontier_token_reduction_pct = model_reduction("frontier");
    let fast_token_reduction_pct = model_reduction("fast");
    let has_both_fixed_models =
        frontier_token_reduction_pct.is_some() && fast_token_reduction_pct.is_some();

    let pct = |count: usize| (count as f64 / n) * 100.0;
    let contract_final_pass_pct = pct(trials.iter().filter(|t| t.contract_final_pass).count());
    let tsx_final_pass_pct = pct(trials.iter().filter(|t| t.tsx_final_pass).count());
    let contract_escaped_defect_pct =
        pct(trials.iter().filter(|t| t.contract_escaped_defect).count());
    let tsx_escaped_defect_pct = pct(trials.iter().filter(|t| t.tsx_escaped_defect).count());
    let contract_forma_precision_pct =
        pct(trials.iter().filter(|t| t.contract_forma_roundtrip).count());
    let tsx_forma_precision_pct = pct(trials.iter().filter(|t| t.tsx_forma_roundtrip).count());

    let c_first: Vec<bool> = trials.iter().map(|t| t.contract_first_pass).collect();
    let t_first: Vec<bool> = trials.iter().map(|t| t.tsx_first_pass).collect();
    let first_pass_diff_pp = bootstrap_rate_diff_pp(
        &c_first,
        &t_first,
        BOOTSTRAP_RESAMPLES,
        BOOTSTRAP_SEED ^ 0xA5A5_5A5A,
    );

    let tsx_forma_ok = (tsx_forma_precision_pct - 100.0).abs() < 1e-9;
    let tsx_escaped_ok = tsx_escaped_defect_pct <= contract_escaped_defect_pct + 2.0;
    let tsx_disqualified = !tsx_forma_ok || !tsx_escaped_ok;

    let tsx_matches_final = tsx_final_pass_pct >= contract_final_pass_pct;
    let both_models_non_negative = frontier_token_reduction_pct.is_some_and(|v| v >= 0.0)
        && fast_token_reduction_pct.is_some_and(|v| v >= 0.0);

    let token_criterion = token_reduction_pct >= 15.0
        && token_cis_non_overlapping
        && has_both_fixed_models
        && both_models_non_negative;

    let within_105_pct =
        contract_tokens_ci.median > 0.0 && tsx_tokens_ci.median <= contract_tokens_ci.median * 1.05;
    let first_pass_criterion = first_pass_diff_pp.median >= 10.0
        && first_pass_diff_pp.ci_low > 0.0
        && within_105_pct
        && has_both_fixed_models;

    let (winner, rationale) = if tsx_disqualified {
        (
            SelectedSurface::Contract,
            format!(
                "Bounded TSX failed D3 disqualifier gate (Forma P19 precision={tsx_forma_precision_pct:.1}%, escaped defects={tsx_escaped_defect_pct:.2}% vs Contract {contract_escaped_defect_pct:.2}%); Contract wins."
            ),
        )
    } else if !tsx_matches_final {
        (
            SelectedSurface::Contract,
            format!(
                "Bounded TSX trailed Contract on final acceptance ({tsx_final_pass_pct:.1}% vs {contract_final_pass_pct:.1}%); Contract wins under D3."
            ),
        )
    } else if token_criterion {
        (
            SelectedSurface::BoundedTsx,
            format!(
                "Bounded TSX passed all D3 gates with {token_reduction_pct:.2}% median token reduction (non-overlapping 95% CI, frontier={:.2}%, fast={:.2}%); Bounded TSX wins.",
                frontier_token_reduction_pct.unwrap_or(0.0),
                fast_token_reduction_pct.unwrap_or(0.0),
            ),
        )
    } else if first_pass_criterion {
        (
            SelectedSurface::BoundedTsx,
            format!(
                "Bounded TSX passed all D3 gates with +{:.2} pp first-pass acceptance (95% CI low={:.2} pp > 0) within <=105% of Contract median tokens; Bounded TSX wins.",
                first_pass_diff_pp.median, first_pass_diff_pp.ci_low
            ),
        )
    } else {
        (
            SelectedSurface::Contract,
            format!(
                "Bounded TSX did not satisfy either D3 switching bar (token reduction={token_reduction_pct:.2}%, non_overlapping={token_cis_non_overlapping}, first_pass_delta={:+.2} pp, both_models={has_both_fixed_models}); Contract wins under D3 total-ordering rule.",
                first_pass_diff_pp.median
            ),
        )
    };

    D3Verdict {
        winner,
        paired_trials: trials.len(),
        has_both_fixed_models,
        contract_tokens_ci,
        tsx_tokens_ci,
        token_reduction_pct,
        token_cis_non_overlapping,
        frontier_token_reduction_pct,
        fast_token_reduction_pct,
        contract_final_pass_pct,
        tsx_final_pass_pct,
        first_pass_diff_pp,
        contract_escaped_defect_pct,
        tsx_escaped_defect_pct,
        contract_forma_precision_pct,
        tsx_forma_precision_pct,
        rationale,
    }
}
