use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl BoxStyle {
    /// A refusal contributed by this box to a visible subtree.
    pub fn layout_refusal(&self, text: &str, text_style: &TextStyle) -> Option<LayoutRefusal> {
        if self.display == Display::None {
            return None;
        }
        if self.writing.mode != WritingMode::HorizontalTb
            && (self.display != Display::Contents || renders_text(text, text_style.white_space))
        {
            return Some(LayoutRefusal::UnsupportedWritingMode);
        }
        if let Some(property) = text_style.properties.as_ref().and_then(|p| {
            p.unsupported(
                text_style,
                matches!(self.display, Display::Block | Display::InlineBlock)
                    .then_some(self.writing),
            )
        }) {
            return Some(LayoutRefusal::UnlinkedSolver(property));
        }
        for value in self
            .size
            .iter()
            .chain(&self.min_size)
            .chain(&self.max_size)
            .chain([&self.flex_basis])
        {
            if let LengthValue::Keyword(k) = value {
                return Some(LayoutRefusal::UnlinkedSolver(k.name()));
            }
        }
        None
    }
}
pub(super) fn unsupported_box(style: &BoxStyle, text: &str, text_style: &TextStyle) -> u32 {
    u32::from(style.layout_refusal(text, text_style).is_some())
}
/// Uses exported through display:contents, and uses already inside a box that
/// cannot consume them. A flex formatting context consumes its in-flow items.
#[derive(Default, Copy, Clone, PartialEq)]
pub(super) struct KeywordUses {
    pub(super) items: u32,
    pub(super) unread: u32,
}
impl TreeNode {
    // One body for the edits that read it: the count is kept by every edit of the
    // tree and each undo, and a tree with no keyword pays for it in code alone.
    #[inline(never)]
    pub(super) fn keyword_uses(&self) -> KeywordUses {
        let mut uses = self.keyword_children;
        let authored = u32::from(self.style.flex_item_keywords != FlexItemKeywords::default());
        match self.style.display {
            Display::Contents => {
                uses.unread += authored;
                return uses;
            }
            Display::Flex | Display::InlineFlex => (),
            _ => uses.unread += uses.items,
        }
        uses.items = authored;
        if self.style.display == Display::None
            || matches!(self.style.position, Position::Fixed | Position::Absolute)
        {
            uses.unread += uses.items;
            uses.items = 0;
        }
        uses
    }
}
