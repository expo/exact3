//! Principal-box child traversal and checkpointed collapsible white-space scanning.
use super::*;

/// Source-order principal box children for flex and grid item discovery.
/// A node's own text comes before its children: the container's own text and
/// a `display: contents` wrapper's text each yield the owner's anonymous text
/// key (`NodeKey::anonymous_text`), unless the text is collapsible white
/// space only.
pub struct BoxChildren {
    walk: Vec<(NodeKey, usize)>,
    text_scan: usize,
}
impl BoxChildren {
    pub fn new(node: NodeKey) -> Self {
        Self {
            walk: vec![(node, 0)],
            text_scan: 0,
        }
    }
    /// Advance over at most one tree edge (or one chunk of a collapsible white-space
    /// scan), including display:contents ancestors.
    pub fn step(&mut self, tree: &dyn LayoutTree) -> Option<Option<NodeKey>> {
        let (parent, i) = self.walk.last_mut()?;
        let parent = *parent;
        if *i == 0 {
            let Some(renders) = poll_rendered_text(tree, parent, &mut self.text_scan) else {
                return Some(None);
            };
            *i = 1;
            return Some(renders.then(|| parent.anonymous_text()));
        }
        let Some(&child) = tree.children(parent).get(*i - 1) else {
            self.walk.pop();
            return Some(None);
        };
        *i += 1;
        match tree.style(child).display {
            Display::None => Some(None),
            Display::Contents => {
                self.walk.push((child, 0));
                Some(None)
            }
            _ => Some(Some(child)),
        }
    }
}

/// The bytes of a node's own text checked per checkpoint for collapsible white space.
const BLANK_SCAN_STEP: usize = 4_096;

/// Advances a collapsible white-space scan of `node`'s own text by at most
/// `BLANK_SCAN_STEP` bytes: returns `None` while more bytes remain, or `Some(renders)`
/// once decided (and resets `cursor` to 0).
pub fn poll_rendered_text(
    tree: &dyn LayoutTree,
    node: NodeKey,
    cursor: &mut usize,
) -> Option<bool> {
    let text = tree.text(node);
    if text.is_empty() {
        *cursor = 0;
        return Some(false);
    }
    let white_space = tree.text_style(node).white_space;
    let collapses = matches!(
        white_space,
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
    );
    if !collapses {
        *cursor = 0;
        return Some(true);
    }
    let allow_nl = white_space != WhiteSpace::PreLine;
    let bytes = text.as_bytes();
    let end = (*cursor + BLANK_SCAN_STEP).min(bytes.len());
    for &b in &bytes[*cursor..end] {
        let blank = matches!(b, b' ' | b'\t' | 0x0c | b'\r') || (b == b'\n' && allow_nl);
        if !blank {
            *cursor = 0;
            return Some(true);
        }
    }
    if end < bytes.len() {
        *cursor = end;
        return None;
    }
    *cursor = 0;
    Some(false)
}

/// Bounded single-step version of [`rendered_text`]: returns `None` only when `node`'s
/// text begins with more than `BLANK_SCAN_STEP` collapsible white-space bytes.
pub fn rendered_text_bounded(tree: &dyn LayoutTree, node: NodeKey) -> Option<bool> {
    let mut cursor = 0;
    poll_rendered_text(tree, node, &mut cursor)
}

/// Whether a node's own text generates a box: text that is not only white
/// space the node's `white-space` collapses away (CSS Text 3 §4.1.1).
pub fn rendered_text(tree: &dyn LayoutTree, node: NodeKey) -> bool {
    renders_text(tree.text(node), tree.text_style(node).white_space)
}

pub(super) fn renders_text(text: &str, white_space: WhiteSpace) -> bool {
    let collapses = matches!(
        white_space,
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
    );
    let allow_nl = white_space != WhiteSpace::PreLine;
    !text.is_empty()
        && !(collapses
            && text
                .as_bytes()
                .iter()
                .all(|&b| matches!(b, b' ' | b'\t' | 0x0c | b'\r') || (b == b'\n' && allow_nl)))
}
