//! Shared build-time Tier-1 vs. Tier-2 inline text promotion predicate (`P11`, `P18`,
//! `LLP 1186.003` D1, `LLP 1236.000` D1/D4). Delegates to `exact_core_plan::tier2` so
//! Apple (`exact-apple-tool`), Android (`android/hybrid/build.sh`), and `exact-core-link`
//! all share one single implementation.
use exact_plan::Plan;
use std::collections::BTreeSet;

pub use exact_core_plan::{format_tier2_promotion_diagnostic, tier2_carried_style, Tier2Promotion};

fn svg_sites(plan: &Plan) -> BTreeSet<u32> {
    let roots: BTreeSet<u32> = plan
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            (n.node_type == exact_kernel_style::generated::NodeType::Svg as u8).then_some(i as u32)
        })
        .collect();
    if roots.is_empty() {
        return roots;
    }
    (0..plan.nodes.len() as u32)
        .filter(|id| {
            let mut at = Some(exact_plan::NodesId(*id));
            while let Some(cur) = at {
                if roots.contains(&cur.0) {
                    return true;
                }
                at = plan.node(cur).parent;
            }
            false
        })
        .collect()
}

/// Evaluates the per-feature Tier-2 build promotion predicate across `plan`, optionally
/// skipping vector subtree nodes in `skip_nodes` (or built-in `Svg` subtrees when `None`).
pub fn promotions_skipping(plan: &Plan, skip_nodes: Option<&BTreeSet<u32>>) -> Vec<Tier2Promotion> {
    match skip_nodes {
        Some(skip) => exact_core_plan::tier2_text_promotions(plan, skip),
        None => exact_core_plan::tier2_text_promotions(plan, &svg_sites(plan)),
    }
}

/// Evaluates the shared Tier-2 build promotion predicate for `plan`.
pub fn plan_tier2_text_promotions(plan: &Plan) -> Vec<Tier2Promotion> {
    promotions_skipping(plan, None)
}

/// Whether `plan` promotes to Tier-2 inline text (`LLP 1186.003` D1).
pub fn plan_needs_tier2_text(plan: &Plan) -> bool {
    !plan_tier2_text_promotions(plan).is_empty()
}
