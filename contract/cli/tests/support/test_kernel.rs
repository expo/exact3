//! Test-harness `TestKernel` facade over `StyleTree` + `exact-layout` frames.
#![allow(dead_code)]

use exact_kernel_style::style_tree::{StyleNodeRef, StyleTree};
use exact_kernel_style::{
    ColorValue, Env, NodeType, PropList, Rect, RowValue, StyleId, StyleMask, StyleProps,
};
use std::collections::{BTreeMap, HashMap};

pub type ViewId = u32;
pub type Frame = contract::testing::Frame;
pub type SortedMap<K, V> = BTreeMap<K, V>;
pub type Kernel = TestKernel;
pub type NodeRef<'a> = TestNodeRef<'a>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Offer {
    pub width: f32,
    pub height: f32,
}

impl Offer {
    pub const MAX_CONTENT: Self = Self {
        width: f32::INFINITY,
        height: f32::INFINITY,
    };

    pub fn definite(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// Test-harness facade wrapping `StyleTree` + cached `exact-layout` frames so
/// `contract/cli/tests/` run without `exact-kernel`.
#[derive(Debug, Clone, Default)]
pub struct TestKernel {
    tree: StyleTree,
    frames: HashMap<ViewId, Frame>,
    pub(super) bold_text: bool,
}

impl TestKernel {
    pub fn with_monospace() -> Self {
        Self::default()
    }

    pub fn new(_: ()) -> Self {
        Self::default()
    }

    pub(crate) fn from_tree(tree: StyleTree) -> Self {
        Self {
            tree,
            frames: HashMap::new(),
            bold_text: false,
        }
    }

    pub fn tree(&self) -> &StyleTree {
        &self.tree
    }

    pub fn roots(&self) -> Vec<ViewId> {
        self.tree.roots()
    }

    pub fn node(&self, id: ViewId) -> Option<TestNodeRef<'_>> {
        let inner = self.tree.node(id)?;
        let frame = self.frames.get(&id).copied().unwrap_or_default();
        Some(TestNodeRef {
            kernel: self,
            inner,
            frame,
            key: id,
            id: inner.id,
            node_type: inner.node_type,
            parent: inner.parent,
            is_root: inner.is_root,
            props: inner.props,
            style: inner.style,
        })
    }

    pub fn export(&self, _root: Option<ViewId>) -> Result<String, String> {
        fn dump(k: &TestKernel, id: ViewId, out: &mut String) {
            let Some(n) = k.node(id) else { return };
            out.push_str(&format!("({}:{:?}", n.id, n.node_type));
            for (pid, val) in n.props.iter() {
                out.push_str(&format!(" {}={:?}", pid.name(), val));
            }
            out.push_str(&format!(" {:?}", n.style));
            for c in n.children() {
                out.push(' ');
                dump(k, c, out);
            }
            out.push(')');
        }
        let mut out = String::new();
        for root in self.roots() {
            dump(self, root, &mut out);
        }
        Ok(out)
    }

    pub fn resolve_id(&self, _from: ViewId, elem_id: &str) -> Option<ViewId> {
        self.find_by_id(elem_id).into_iter().next()
    }

    pub fn node_by_key(&self, id: ViewId) -> Option<TestNodeRef<'_>> {
        self.node(id)
    }

    pub fn find_by_test_id(&self, test_id: &str) -> Vec<ViewId> {
        self.tree.find_by_test_id(test_id)
    }

    pub fn find_first_by_test_id(&self, test_id: &str) -> Option<ViewId> {
        self.tree.find_first_by_test_id(test_id)
    }

    pub fn find_by_id(&self, elem_id: &str) -> Vec<ViewId> {
        self.tree.find_by_id(elem_id)
    }

    pub fn select_choices(&self, view: ViewId) -> Vec<exact_kernel_style::Choice> {
        self.tree.select_choices(view)
    }

    pub fn select_chosen(&self, view: ViewId) -> Option<exact_kernel_style::Choice> {
        self.tree.select_chosen(view)
    }

    pub fn env(&self) -> Env {
        self.tree.env()
    }

    pub fn set_env(&mut self, env: Env) -> Result<bool, String> {
        let changed = self.tree.env() != env;
        self.tree.set_env(env);
        Ok(changed)
    }

    pub fn set_segments(
        &mut self,
        cols: u8,
        rows: u8,
        segments: Vec<Rect>,
    ) -> Result<bool, String> {
        self.tree.set_segments(cols, rows, segments)
    }

    pub fn set_root_font_size(&mut self, px: f32) -> Result<(), String> {
        self.tree.set_root_font_size(px)
    }

    pub fn set_display_scale(&mut self, scale: f32) -> Result<(), String> {
        self.tree.set_display_scale(scale)
    }

    pub fn set_bold_text(&mut self, bold: bool) {
        self.bold_text = bold;
    }

    pub fn compute_layout(&mut self, root: ViewId, offer: Offer) -> Result<(), String> {
        contract::testing::compute_layout(
            &self.tree,
            root,
            offer.width,
            offer.height,
            &mut self.frames,
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TestNodeRef<'a> {
    kernel: &'a TestKernel,
    inner: StyleNodeRef<'a>,
    pub frame: Frame,
    pub key: ViewId,
    pub id: ViewId,
    pub node_type: NodeType,
    pub parent: Option<ViewId>,
    pub is_root: bool,
    pub props: &'a PropList,
    pub style: &'a StyleProps,
}

impl<'a> TestNodeRef<'a> {
    pub fn children(&self) -> Vec<ViewId> {
        self.inner.children()
    }

    pub fn child_nodes(
        &self,
    ) -> impl ExactSizeIterator<Item = TestNodeRef<'a>> + DoubleEndedIterator + 'a {
        let kernel = self.kernel;
        self.inner
            .children()
            .into_iter()
            .map(move |cid| kernel.node(cid).expect("child node exists"))
    }

    pub fn source_of(&self, id: StyleId) -> Option<ViewId> {
        self.inner.source_of(id)
    }

    pub fn starts(&self, id: StyleId) -> bool {
        self.inner.starts(id)
    }

    pub fn says(&self, id: StyleId) -> bool {
        self.inner.says(id)
    }

    pub fn computed(&self, id: StyleId) -> RowValue<'a> {
        self.inner.computed(id)
    }

    pub fn computed_row<T>(&self, id: StyleId, read: impl FnOnce(&StyleProps) -> T) -> T {
        self.inner.computed_row(id, read)
    }

    pub fn computed_style(&self, rows: StyleMask) -> StyleProps {
        self.inner.computed_style(rows)
    }

    pub fn text_color(&self) -> ColorValue {
        self.inner.text_color()
    }

    pub fn color_scheme_dark(&self) -> Option<bool> {
        self.inner.color_scheme_dark()
    }

    pub fn is_inline_run(&self) -> bool {
        self.inner.is_inline_run()
    }
}
