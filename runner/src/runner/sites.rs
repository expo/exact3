use super::*;

impl<D: DataSource> Runner<D> {
    /// The plan site a view was instantiated from and the instance path to
    /// it — the `for` keys and active arms crossed — for `layout <node>`
    /// (LLP 1035.002 D6). `None` for a view the instance tree does not own.
    pub fn site_of(&self, view: ViewId) -> Option<(NodesId, Vec<InstanceStep>)> {
        self.tree.as_ref().and_then(|t| t.site(view))
    }

    /// [`Self::site_of`] for every view the instance tree owns, in one traversal.
    pub fn sites_all(&self) -> Vec<(ViewId, NodesId, Vec<InstanceStep>)> {
        self.tree.as_ref().map_or(vec![], |t| t.sites_all())
    }

    /// Development scene traversal with each compiled call's use identity.
    pub fn sites_with_uses(&self) -> Vec<crate::instance::MountedSite> {
        self.tree
            .as_ref()
            .map_or_else(Vec::new, |tree| tree.sites_with_uses())
    }

    /// The committed regions' active branches, whether or not they render views.
    pub fn active_regions(
        &self,
    ) -> std::collections::BTreeSet<(
        exact_plan::RegionsId,
        usize,
        Option<exact_plan::ComponentUsesId>,
    )> {
        self.tree
            .as_ref()
            .map_or_else(Default::default, Tree::active_regions)
    }

    /// The plan node that made `view`, read without probing its instance frames.
    pub fn plan_site_of(&self, view: ViewId) -> Option<NodesId> {
        self.ids.site(view)
    }
}
