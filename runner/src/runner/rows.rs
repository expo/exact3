//! The rows on the path to each view, for a reader that holds a view to one row of a
//! repeated key.
use super::{DataSource, Runner};
use exact_kernel::ViewId;
use exact_plan::{NodesId, Value};

impl<D: DataSource> Runner<D> {
    /// [`Self::sites_all`] with each row's key beside which repeat of it the row is
    /// (`Tree::rows_all`). Generic in its reader, so only a caller's build holds it.
    pub fn rows_all<F: FnMut(ViewId, NodesId, &[(Value, u32)])>(&self, each: F) {
        if let Some(tree) = &self.tree {
            tree.rows_all(each);
        }
    }

    /// Each row holder and spacer owned by a windowed collection (`Tree::windowed_children_all`).
    /// Generic in its reader, so only a caller's build holds it.
    pub fn windowed_children_all<F: FnMut(ViewId, ViewId, Result<(&Value, u32), usize>)>(
        &self,
        each: F,
    ) {
        if let Some(tree) = &self.tree {
            tree.windowed_children_all(each);
        }
    }
}
