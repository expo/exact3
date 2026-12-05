//! The 12 whole-feature bake-off tasks across 6 real-app classes (LLP 1210.001 D2).

mod class_debug_native;
mod class_forms_async;
mod class_nav_comp;

use serde::{Deserialize, Serialize};

/// The 6 real-app task classes specified in LLP 1210.001 D2 (2 tasks each = 12 tasks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TaskClass {
    /// Class 1: Controlled inputs, inline validation, async submit retry, IME-safe editing.
    FormsAndValidation,
    /// Class 2: Declared data sources, optimistic edits, loading/empty/error/stale-reply handling.
    AsyncDataAndOffline,
    /// Class 3: Tabs, typed params, modal sheet with `backGuarded`, redirects, deep links.
    MultiScreenNavigation,
    /// Class 4: Multi-variant stateful design-system components with slots and themed styling.
    ComponentReuseAndComposition,
    /// Class 5: Diagnosing and repairing seeded Q9/layout/focus/async-race defects.
    DebuggingAndDefectRepair,
    /// Class 6: Native `modules/door` package integration and Exact Studio / Forma visual edits.
    NativeIntegrationAndVisualEdit,
}

impl TaskClass {
    /// Human-readable class label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::FormsAndValidation => "Forms & validation",
            Self::AsyncDataAndOffline => "Async data & offline state",
            Self::MultiScreenNavigation => "Multi-screen navigation",
            Self::ComponentReuseAndComposition => "Component reuse & composition",
            Self::DebuggingAndDefectRepair => "Debugging & defect repair",
            Self::NativeIntegrationAndVisualEdit => "Native integration & visual editing",
        }
    }
}

/// Which runtime verification scenario `grader.rs` executes in `CoreEngine` (and `modules/door`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeCheck {
    /// Boot on `/` and verify clean layout/scene publication.
    BootRoot,
    /// Boot on `initial_url`, edit screen-local state, replace with `replace_url`, and verify
    /// atomic `OwnerLife::Retired` state reset + `OwnerGone` stale-reply rejection.
    EntityReplace {
        /// Initial entity URL (e.g. `"/items/1"`).
        initial_url: &'static str,
        /// Replacement entity URL (e.g. `"/items/2"`).
        replace_url: &'static str,
        /// Expected first route arg value.
        first_id: &'static str,
        /// Expected second route arg value.
        second_id: &'static str,
        /// Component input `testId` for screen-local draft mutation.
        input_test_id: &'static str,
    },
    /// Boot on `/`, verify compiled-once `component_defs`, dispatch `toggle` press on use `1`,
    /// verify O(1) evaluation count delta == 1 and isolated local state mutation.
    CompiledComponentToggle {
        /// Expected number of `component_defs`.
        defs: usize,
        /// Expected number of `component_uses`.
        uses: usize,
        /// Use index to press.
        target_use: u32,
        /// Local state slot flipped from `false` to `true`.
        slot_name: &'static str,
    },
    /// Boot on `/`, verify static `component_slot_fills` mount without closures.
    SlottedComponent {
        /// Expected `component_defs` count.
        defs: usize,
        /// Expected `component_uses` count.
        uses: usize,
        /// Expected `component_slot_fills` count.
        slot_fills: usize,
    },
    /// Boot on `/`, verify multi-tab / deep-link route table opens cleanly on a nested URL.
    DeepLinkRoute {
        /// Deep-link URL to open directly at boot.
        url: &'static str,
        /// Expected minimum route count in the plan.
        min_routes: usize,
    },
    /// Boot app in `CoreEngine` AND execute a `modules/door` `Binding::Double` native call
    /// verifying capability grant enforcement, argument validation, and clean completion.
    NativeDoorDouble,
}

/// One paired whole-feature bake-off task with identical prompt brief and external checks.
#[derive(Debug, Clone)]
pub struct BakeoffTask {
    /// Stable task identifier (`T01_...` through `T12_...`).
    pub id: &'static str,
    /// One of the 6 LLP 1210.001 D2 classes.
    pub class: TaskClass,
    /// Short task title.
    pub title: &'static str,
    /// Identical natural-language specification brief supplied to both arms.
    pub brief: &'static str,
    /// Reference modernized Contract implementation (zero `Id<T>` wrappers).
    pub contract_src: &'static str,
    /// Reference bounded-TSX implementation lowering to identical Plan IR.
    pub tsx_src: &'static str,
    /// Seeded fault in Contract that the compiler must refuse loudly (W1).
    pub seeded_fault_contract: &'static str,
    /// Seeded fault in bounded TSX that the compiler must refuse loudly (W1).
    pub seeded_fault_tsx: &'static str,
    /// Expected diagnostic id prefix for the Contract seeded fault.
    pub expected_contract_fault_id: &'static str,
    /// Expected diagnostic id prefix for the bounded-TSX seeded fault.
    pub expected_tsx_fault_id: &'static str,
    /// Companion `.forma` design source for Studio/Forma AST round-trip verification.
    pub forma_src: &'static str,
    /// Token edited during the Forma visual round-trip check.
    pub forma_token: &'static str,
    /// New CSS value applied during the Forma visual round-trip check.
    pub forma_new_value: &'static str,
    /// Upper bound on encoded Plan IR bytes (P9 bundle bound).
    pub max_plan_bytes: usize,
    /// External `CoreEngine` / `modules/door` acceptance scenario.
    pub runtime_check: RuntimeCheck,
}

/// Return all 12 whole-feature bake-off tasks in canonical order (2 per class × 6 classes).
pub fn all_tasks() -> Vec<BakeoffTask> {
    let mut tasks = Vec::with_capacity(12);
    tasks.extend(class_forms_async::tasks());
    tasks.extend(class_nav_comp::tasks());
    tasks.extend(class_debug_native::tasks());
    tasks
}
