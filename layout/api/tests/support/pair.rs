use exact_layout::*;
use std::{cell::Cell, rc::Rc};

/// A chain stored by column. The solver reads the text from this
/// store on intrinsic, measure and layout questions.
pub struct Pair {
    keys: Vec<NodeKey>,
    styles: Vec<BoxStyle>,
    anonymous: BoxStyle,
    text_style: TextStyle,
    text: String,
    refusals: Vec<Option<LayoutRefusal>>,
    pub leaf: Option<Rc<dyn MeasureLeaf>>,
    pub reads: Rc<Cell<usize>>,
    calc: CalcTable,
    deps: SubtreeDeps,
    epoch: Epoch,
}
impl Pair {
    pub fn new(keys: [NodeKey; 2], styles: [BoxStyle; 2], text: &str, epoch: Epoch) -> Self {
        Self::chain(keys.into(), styles.into(), text, epoch)
    }

    pub fn chain(keys: Vec<NodeKey>, styles: Vec<BoxStyle>, text: &str, epoch: Epoch) -> Self {
        assert_eq!(keys.len(), styles.len());
        let text_style = TextStyle::default();
        let mut refusals = vec![None; keys.len()];
        let mut descendant = None;
        for (i, style) in styles.iter().enumerate().rev() {
            // These immutable documents carry no flex-item keyword declarations.
            assert_eq!(style.flex_item_keywords, FlexItemKeywords::default());
            let own_text = if i + 1 == keys.len() { text } else { "" };
            descendant = (style.display != Display::None)
                .then(|| style.layout_refusal(own_text, &text_style).or(descendant))
                .flatten();
            refusals[i] = descendant;
        }
        Self {
            keys,
            styles,
            text: text.into(),
            leaf: None,
            reads: Rc::default(),
            text_style,
            refusals,
            anonymous: BoxStyle {
                display: Display::Block,
                ..Default::default()
            },
            calc: CalcTable::default(),
            deps: Default::default(),
            epoch,
        }
    }
}
impl LayoutTree for Pair {
    fn check_subtree(&self, n: NodeKey) -> Result<(), LayoutRefusal> {
        self.reads.set(self.reads.get() + 1);
        if !n.is_anonymous_text() {
            if let Some(reason) = self.refusals[n.index as usize] {
                return Err(reason);
            }
        }
        Ok(())
    }
    fn has_unread_keywords(&self, _: NodeKey) -> bool {
        false
    }
    fn has_leaf_storage(&self) -> bool {
        self.leaf.is_some()
    }
    fn leaf_source(&self, n: NodeKey) -> Option<Option<&Rc<dyn MeasureLeaf>>> {
        self.has_measured_leaf(n).then(|| self.leaf.as_ref())
    }
    fn mutations(&mut self) -> Option<&mut dyn TreeMutations> {
        None
    }
    fn contains(&self, n: NodeKey) -> bool {
        self.keys.get(n.index as usize) == Some(&n.owner())
    }
    fn children(&self, n: NodeKey) -> &[NodeKey] {
        self.reads.set(self.reads.get() + 1);
        let next = n.index as usize + 1;
        if !n.is_anonymous_text() && next < self.keys.len() {
            &self.keys[next..next + 1]
        } else {
            &[]
        }
    }
    fn parent(&self, n: NodeKey) -> Option<NodeKey> {
        if n.is_anonymous_text() {
            Some(n.owner())
        } else {
            n.index.checked_sub(1).map(|i| self.keys[i as usize])
        }
    }
    fn style(&self, n: NodeKey) -> &BoxStyle {
        if n.is_anonymous_text() {
            &self.anonymous
        } else {
            &self.styles[n.index as usize]
        }
    }
    fn has_measured_leaf(&self, n: NodeKey) -> bool {
        self.leaf.is_some() && self.keys.last() == Some(&n)
    }
    fn text_style(&self, _: NodeKey) -> &TextStyle {
        &self.text_style
    }
    fn text(&self, n: NodeKey) -> &str {
        if self.keys.last() == Some(&n.owner()) {
            &self.text
        } else {
            ""
        }
    }
    fn paragraph_limit(&self, _: NodeKey) -> Option<std::num::NonZeroU32> {
        None
    }
    fn epoch(&self, _: NodeKey) -> Epoch {
        self.epoch
    }
    fn deps(&self, _: NodeKey) -> &SubtreeDeps {
        &self.deps
    }
    fn calc_table(&self) -> &CalcTable {
        &self.calc
    }
}
