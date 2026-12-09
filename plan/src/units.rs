//! Plans and their executable code units (LLP 1172.026.006, LLP 1230 D1).

use crate::collection::CollectionPlan;
use crate::{Code, Plan};

/// A plan and every code unit it can run: what a scan of its calls and commands walks
/// whole. An ordinary plan's units are the ranges its tables name; a
/// [`CollectionPlan`]'s are those, then each write site's argument, which no table
/// names.
pub trait Units {
    /// The plan whose tables the scan reads.
    fn plan(&self) -> &Plan;
    /// Call `f` with every code unit, each a validated body.
    fn each_unit(&self, f: &mut dyn FnMut(Code));
    /// Whether the plan's resources need account classification: an admitted
    /// collection plan's is computed once, at its first check.
    #[inline]
    fn needs_account_classification(&self) -> bool {
        self.plan().needs_account_classification()
    }
}

impl Units for Plan {
    #[inline]
    fn plan(&self) -> &Plan {
        self
    }
    #[inline]
    fn each_unit(&self, f: &mut dyn FnMut(Code)) {
        self.each_code(f)
    }
}

impl Units for CollectionPlan {
    #[inline]
    fn plan(&self) -> &Plan {
        CollectionPlan::plan(self)
    }
    /// The ranges the inner plan's tables name, then each site's argument.
    #[inline]
    fn each_unit(&self, f: &mut dyn FnMut(Code)) {
        CollectionPlan::plan(self).each_code(f);
        for site in &self.declaration().sites {
            f(site.argument);
        }
    }
    #[inline]
    fn needs_account_classification(&self) -> bool {
        CollectionPlan::needs_account_classification(self)
    }
}

impl<T: Units + ?Sized> Units for &T {
    #[inline]
    fn plan(&self) -> &Plan {
        (**self).plan()
    }
    #[inline]
    fn each_unit(&self, f: &mut dyn FnMut(Code)) {
        (**self).each_unit(f)
    }
    #[inline]
    fn needs_account_classification(&self) -> bool {
        (**self).needs_account_classification()
    }
}
