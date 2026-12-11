//! `LayoutTree` implementation for `SimpleTree`.
use super::*;

impl SimpleTree {
    #[cold]
    #[inline(never)]
    fn check_subtree_slow(&self, node: NodeKey) -> Result<(), LayoutRefusal> {
        if let Some(reason) = self.subtree_refusal(node) {
            return Err(reason);
        }
        check_lengths(self.deps(node))
    }

    #[cold]
    #[inline(never)]
    fn anonymous_node_style(n: &TreeNode) -> &BoxStyle {
        n.anonymous.get_or_init(|| anonymous_style(&n.style))
    }
}

impl LayoutTree for SimpleTree {
    fn retire_slot(&mut self) -> bool {
        SimpleTree::retire_slot(self)
    }
    fn has_unread_keywords(&self, root: NodeKey) -> bool {
        !root.is_anonymous_text() && self.node(root).keyword_uses() != KeywordUses::default()
    }
    #[inline]
    fn contains(&self, node: NodeKey) -> bool {
        self.contains(node)
    }
    #[inline]
    fn check_subtree(&self, node: NodeKey) -> Result<(), LayoutRefusal> {
        if !node.is_anonymous_text() {
            let n = self.node(node);
            if n.unsupported_boxes == 0 && n.deps.nan_lengths == 0 {
                return Ok(());
            }
        }
        self.check_subtree_slow(node)
    }
    #[inline]
    fn has_leaf_storage(&self) -> bool {
        self.leaves.is_some()
    }
    #[inline]
    fn leaf_source(&self, node: NodeKey) -> Option<Option<&alloc::rc::Rc<dyn crate::MeasureLeaf>>> {
        if node.is_anonymous_text() || !self.node(node).has_leaf {
            return None;
        }
        self.leaves.as_ref()?.get(node)
    }
    fn mutations(&mut self) -> Option<&mut dyn crate::TreeMutations> {
        Some(self)
    }

    /// Table membership, not source availability: a leaf awaiting a post
    /// for its current font is still a leaf, and its frame refuses.
    #[inline]
    fn has_measured_leaf(&self, node: NodeKey) -> bool {
        !node.is_anonymous_text() && self.node(node).has_leaf
    }
    #[inline]
    fn children(&self, k: NodeKey) -> &[NodeKey] {
        if k.is_anonymous_text() {
            return &[];
        }
        &self.node(k).children
    }
    #[inline]
    fn parent(&self, k: NodeKey) -> Option<NodeKey> {
        if k.is_anonymous_text() {
            return Some(k.owner());
        }
        self.node(k).parent
    }
    #[inline]
    fn style(&self, k: NodeKey) -> &BoxStyle {
        let n = self.node(k);
        if k.is_anonymous_text() {
            Self::anonymous_node_style(n)
        } else {
            &n.style
        }
    }
    #[inline]
    fn text_style(&self, k: NodeKey) -> &TextStyle {
        &self.node(k).text_style
    }
    #[inline]
    fn paragraph_limit(&self, k: NodeKey) -> Option<core::num::NonZeroU32> {
        self.node(k).paragraph_limit
    }
    #[inline]
    fn text(&self, k: NodeKey) -> &str {
        self.node(k).text()
    }
    fn text_source(&self, k: NodeKey) -> (&str, Option<TextVersion>, &TextSourceId) {
        let node = self.node(k);
        (
            node.text(),
            node.text.as_ref().map(|text| text.version),
            self.text_identity.get_or_init(TextSourceId::default),
        )
    }
    #[inline]
    fn epoch(&self, k: NodeKey) -> Epoch {
        self.node(k).epoch
    }
    #[inline]
    fn style_epoch(&self, k: NodeKey) -> Epoch {
        self.node(k).style_epoch
    }
    #[inline]
    fn natural_gen(&self) -> Option<u64> {
        Some(self.natural_gen)
    }
    #[inline]
    fn deps(&self, k: NodeKey) -> &SubtreeDeps {
        if k.is_anonymous_text() {
            return &self.anonymous_deps;
        }
        &self.node(k).deps
    }
    #[inline]
    fn hints(&self, k: NodeKey) -> SubtreeHints {
        if k.is_anonymous_text() {
            return SubtreeHints::UNPROVEN;
        }
        self.node(k).hints
    }
    #[inline]
    fn calc_table(&self) -> &CalcTable {
        &self.calc
    }
    #[inline]
    fn node_info(&self, k: NodeKey) -> NodeInfo<'_> {
        let n = self.node(k);
        if k.is_anonymous_text() {
            NodeInfo {
                style: Self::anonymous_node_style(n),
                children: &[],
                deps: &self.anonymous_deps,
                hints: SubtreeHints::UNPROVEN,
                epoch: n.epoch,
                style_epoch: n.style_epoch,
                has_text: n.text.is_some(),
                has_leaf: false,
            }
        } else {
            NodeInfo {
                style: &n.style,
                children: &n.children,
                deps: &n.deps,
                hints: n.hints,
                epoch: n.epoch,
                style_epoch: n.style_epoch,
                has_text: n.text.is_some(),
                has_leaf: n.has_leaf,
            }
        }
    }
}
