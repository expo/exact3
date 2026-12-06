//! A plan and the immutable work shared by its runners.
use crate::instance::{SiteData, SiteIndex};
use crate::vm;
use exact_plan::Plan;
use std::sync::{Arc, OnceLock};

/// An immutable plan shared across launches, with one site index and decoded
/// operand pool. A runner keeps its own plan buffers for theme edits. Stores,
/// evaluated bindings, themes and VM stacks belong to each runner. The shared
/// work is released with its last program or runner.
#[derive(Clone)]
pub struct Program(Arc<Inner>);

struct Inner {
    plan: Plan,
    sites: OnceLock<Arc<SiteData>>,
    constants: OnceLock<Arc<vm::Constants>>,
    classification: OnceLock<bool>,
    /// Development only: how many times `classification` was computed.
    #[cfg(debug_assertions)]
    classified: std::sync::atomic::AtomicUsize,
}

impl Program {
    /// Keep `plan` for any number of independent runners, including on other threads.
    pub fn new(plan: Plan) -> Self {
        Self(Arc::new(Inner {
            plan,
            sites: OnceLock::new(),
            constants: OnceLock::new(),
            classification: OnceLock::new(),
            #[cfg(debug_assertions)]
            classified: Default::default(),
        }))
    }

    /// Keep `plan` with its account classification requirement as its
    /// admission computed it ([`Plan::needs_account_classification`] of the
    /// plan admitted, of which `plan` is the decoded run): every boot of it
    /// reads that answer. Development builds check it against `plan`.
    pub fn admitted(plan: Plan, needs_account_classification: bool) -> Self {
        debug_assert_eq!(
            needs_account_classification,
            plan.needs_account_classification(),
            "the admitted classification requirement is this plan's"
        );
        let program = Self::new(plan);
        let _ = program.0.classification.set(needs_account_classification);
        program
    }

    /// Whether the plan's resources need account classification
    /// ([`Plan::needs_account_classification`]), computed once for this
    /// program: every boot of it reads the same answer, and a replacement
    /// plan is another program.
    pub fn needs_account_classification(&self) -> bool {
        *self.0.classification.get_or_init(|| self.classify())
    }

    /// The plan's classification requirement, computed (and counted, in
    /// development builds) now.
    fn classify(&self) -> bool {
        #[cfg(debug_assertions)]
        self.0
            .classified
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.0.plan.needs_account_classification()
    }

    /// The cost law's seed: the requirement computed again, past the cache.
    #[cfg(test)]
    pub(crate) fn classify_again(&self) -> bool {
        self.classify()
    }

    /// Development only: how many times [`Self::needs_account_classification`]
    /// computed its answer.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn classifications(&self) -> usize {
        self.0.classified.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn into_plan(self) -> Plan {
        match Arc::try_unwrap(self.0) {
            Ok(inner) => inner.plan,
            Err(shared) => shared.plan.clone(),
        }
    }

    pub(crate) fn sites(&self, links: crate::RunnerLinks) -> SiteIndex {
        let data = self.0.sites.get_or_init(|| {
            SiteIndex::selected(self, crate::RunnerLinks::ALL.keyframes, links.components).data
        });
        SiteIndex::sharing(self, Arc::clone(data), links.keyframes, links.components)
    }

    pub(crate) fn strings(&self) -> vm::Strings {
        let constants = self
            .0
            .constants
            .get_or_init(|| Arc::new(vm::Constants::new(self)));
        vm::Strings::with_constants(self, Arc::clone(constants))
    }
}

impl std::ops::Deref for Program {
    type Target = Plan;

    fn deref(&self) -> &Plan {
        &self.0.plan
    }
}

impl From<Plan> for Program {
    fn from(plan: Plan) -> Self {
        Self::new(plan)
    }
}

impl From<&Plan> for Program {
    fn from(plan: &Plan) -> Self {
        Self::new(plan.clone())
    }
}

impl From<&Program> for Program {
    fn from(program: &Program) -> Self {
        program.clone()
    }
}
