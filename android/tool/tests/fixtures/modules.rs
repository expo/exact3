//! The contributions of a resolved notifications `local` slice: an Android app that reaches
//! `scheduleLocal` links it, and its manifest gains the unexported delivery receiver.

use exact_module_schema::closure::{
    solve_closure, AppModulePlan, ArtifactKind, ArtifactPlan, EmbedMode, SymbolRef,
};
use exact_module_schema::{BundleContribution, DistributionProfile, Target};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RECEIVER: &str =
    "exact.modules.exact_notifications.ExactNotificationDeliveryReceiver";

/// What the closure of an app reaching `scheduleLocal` contributes to its bundle.
pub(crate) fn notifications_local() -> Vec<BundleContribution> {
    let plan = AppModulePlan {
        app_id: "com.exact.android.reference".into(),
        target: Target::Android,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::Standalone,
        selected_providers: BTreeMap::new(),
        config_values: BTreeMap::new(),
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "main".into(),
            reached_symbols: vec![SymbolRef::Operation {
                package_id: exact_pkg_notifications::PACKAGE_ID.into(),
                name: "scheduleLocal".into(),
            }],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![],
        }],
    };
    let schema = exact_pkg_notifications::schema();
    solve_closure(&[&schema], &plan)
        .unwrap()
        .contributions
        .into_iter()
        .collect()
}
