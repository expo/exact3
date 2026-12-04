use super::*;

/// A [`BoxStyle`] already normalized and pre-analyzed for repeated insertion into a [`SimpleTree`].
#[derive(Clone)]
pub struct PreparedBoxStyle {
    style: alloc::rc::Rc<BoxStyle>,
    deps: SubtreeDeps,
    unsupported_boxes: u32,
    keyword_uses: KeywordUses,
}

impl SimpleTree {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: Vec::with_capacity(capacity),
            ..Self::default()
        }
    }

    pub fn prepare_style(&self, style: BoxStyle) -> PreparedBoxStyle {
        let style = computed(alloc::rc::Rc::new(style));
        let deps = style.dependencies(&self.calc);
        let unsupported_boxes = unsupported_box(&style, "", &self.plain_text);
        let authored = u32::from(style.flex_item_keywords != FlexItemKeywords::default());
        let keyword_uses = if style.display == Display::None {
            KeywordUses::default()
        } else if style.display == Display::Contents {
            KeywordUses {
                items: 0,
                unread: authored,
            }
        } else {
            KeywordUses {
                items: authored,
                unread: 0,
            }
        };
        PreparedBoxStyle {
            style,
            deps,
            unsupported_boxes,
            keyword_uses,
        }
    }

    pub fn insert_prepared(
        &mut self,
        parent: Option<NodeKey>,
        prepared: &PreparedBoxStyle,
    ) -> NodeKey {
        let ordinal = parent.map_or(0, |p| self.node(p).children.len() as u32);
        let n = TreeNode {
            unsupported_boxes: prepared.unsupported_boxes,
            keyword_children: KeywordUses::default(),
            parent,
            children: vec![],
            ordinal,
            order: None,
            anonymous: core::cell::OnceCell::new(),
            style: prepared.style.clone(),
            text_style: self.plain_text.clone(),
            text: String::new(),
            paragraph_limit: None,
            epoch: self.turn,
            deps: prepared.deps,
        };
        let index = self.free.pop().unwrap_or_else(|| {
            let i = self.slots.len().try_into().expect("node table exhausted");
            self.slots.push((0, None));
            i
        });
        let slot = &mut self.slots[index as usize];
        slot.1 = Some(Box::new(n));
        let key = NodeKey {
            index,
            generation: slot.0,
        };
        if let Some(p) = parent {
            self.push_child(p, key);
            if prepared.unsupported_boxes != 0 {
                self.adjust_unsupported(Some(p), 0, prepared.unsupported_boxes);
            }
            if prepared.keyword_uses != KeywordUses::default() {
                self.adjust_keywords(Some(p), KeywordUses::default(), prepared.keyword_uses);
            }
            if prepared.deps != SubtreeDeps::default() {
                self.adjust(Some(p), SubtreeDeps::default(), prepared.deps);
            }
            if self.node(p).epoch != self.turn {
                self.touch(p);
            }
        }
        key
    }
}
