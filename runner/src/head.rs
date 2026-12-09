//! The document's head: the active `head` elements' fields.
//!
//! @ref LLP 1048.003 D1
//!
//! A `head` goes anywhere in a view, and the innermost active one wins, field
//! by field: a deeper head wins over a shallower one, and at one depth the
//! later in document order wins. A head inside a route its navigation root
//! has not selected is inactive — the selection the web host's projection
//! hides and makes inert (`navigation.project`), so a covered route's title
//! is never the page's. Every host asks the runner, so the page's `<head>`,
//! a window's title and the agent's `state` agree. The agent's `tree` reads
//! the same selection ([`Runner::inactive`]): a testId on a covered screen
//! is flagged, and resolves only when no active screen carries it.

use crate::{DataSource, Runner};
use exact_kernel::ViewId;
pub use exact_plan_kernel_helpers::head::{
    Children, Head, HeadNode, activity, head_of, hidden_route, inactive, tab_panels,
};

impl<D: DataSource> Runner<D> {
    /// The active head of the current tree: one walk from the roots, which
    /// skips the routes a navigation root has not selected.
    pub fn head(&self) -> Head {
        exact_plan_kernel_helpers::head::head_of_kernel(self.kernel(), self.roots())
    }

    /// Whether `id` lies under a route its navigation root has not selected:
    /// a screen a stack keeps mounted under its top, or any screen of a tab
    /// that is not the selected one (LLP 1075.003 §3.7; shop F16), which
    /// every host hides and makes inert, so nothing there is pressed or read.
    pub fn inactive(&self, id: ViewId) -> bool {
        inactive(self.kernel(), id)
    }
}
