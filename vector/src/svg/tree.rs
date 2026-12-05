//! Kernel-independent SVG tree trait and lightweight scratch arena (`SvgArena`)
//! for `exact-svg-file` and native SVG scene resolution (LLP 1210.000 D1).

use super::refs::IdIndex;
use exact_scene_schema::dom::{Frame, NodeKey, PropList, PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::{Env, StyleProps, TextStyle};
use exact_style_api::StyleMask;
use std::collections::HashMap;

/// Borrowed view of one node in an [`SvgTree`].
#[derive(Clone, Copy)]
pub struct SvgNode<'a> {
    pub id: ViewId,
    pub key: NodeKey,
    pub node_type: NodeType,
    pub props: &'a PropList,
    pub style: &'a StyleProps,
    pub child_ids: &'a [ViewId],
    pub parent: Option<ViewId>,
    pub frame: Frame,
}

impl<'a> SvgNode<'a> {
    pub fn children(&self) -> Vec<ViewId> {
        self.child_ids.to_vec()
    }
}

/// Read-only tree interface consumed by the SVG scene resolver (`svg::scene`).
pub trait SvgTree {
    fn node(&self, id: ViewId) -> Option<SvgNode<'_>>;
    fn resolve_id(&self, from: ViewId, id: &str) -> Option<ViewId>;
    fn env_of(&self, id: ViewId) -> Env;
    fn computed_inherited(&self, id: ViewId) -> StyleProps;
    fn resolved_padding(&self, key: NodeKey) -> Option<(f32, f32, f32, f32)> {
        let _ = key;
        None
    }
    fn embolden(&self, _id: ViewId, _style: &mut TextStyle) {}
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Lightweight SVG document op (replaces `exact_kernel::Op` in `exact-svg-file`).
#[derive(Debug, Clone)]
pub enum SvgOp {
    CreateView { id: ViewId, node_type: NodeType },
    SetProp { id: ViewId, prop: PropId, value: PropValue },
    SetStyle { id: ViewId, patch: Box<StyleProps> },
    SetChildren { id: ViewId, children: Vec<ViewId> },
    AttachRoot { id: ViewId },
}

struct ArenaNode {
    id: ViewId,
    node_type: NodeType,
    props: PropList,
    style: StyleProps,
    children: Vec<ViewId>,
    parent: Option<ViewId>,
}

/// Lightweight layout-free SVG DOM arena implementing [`SvgTree`].
#[derive(Default)]
pub struct SvgArena {
    nodes: HashMap<ViewId, ArenaNode>,
    by_id: HashMap<String, Vec<ViewId>>,
    refs: IdIndex<ViewId>,
    roots: Vec<ViewId>,
    env: Env,
}

impl SvgArena {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, ops: &[SvgOp]) -> Result<(), String> {
        for op in ops {
            match op {
                SvgOp::CreateView { id, node_type } => {
                    if self.nodes.contains_key(id) {
                        return Err(format!("duplicate view id {id}"));
                    }
                    self.nodes.insert(
                        *id,
                        ArenaNode {
                            id: *id,
                            node_type: *node_type,
                            props: PropList::new(),
                            style: StyleProps::default(),
                            children: Vec::new(),
                            parent: None,
                        },
                    );
                }
                SvgOp::SetProp { id, prop, value } => {
                    let node = self.nodes.get_mut(id).ok_or_else(|| format!("unknown view id {id}"))?;
                    if *prop == PropId::Id {
                        if let Some(old) = node.props.str(PropId::Id).map(str::to_owned) {
                            if let Some(list) = self.by_id.get_mut(&old) {
                                list.retain(|v| v != id);
                            }
                        }
                        if let Some(name) = value.as_str() {
                            if !name.is_empty() {
                                self.by_id.entry(name.to_owned()).or_default().push(*id);
                            }
                        }
                        self.refs.clear();
                    }
                    node.props.set(*prop, value.clone());
                }
                SvgOp::SetStyle { id, patch } => {
                    let node = self.nodes.get_mut(id).ok_or_else(|| format!("unknown view id {id}"))?;
                    node.style.apply_patch(patch);
                }
                SvgOp::SetChildren { id, children } => {
                    if !self.nodes.contains_key(id) {
                        return Err(format!("unknown view id {id}"));
                    }
                    for &c in children {
                        let child = self.nodes.get_mut(&c).ok_or_else(|| format!("unknown child view id {c}"))?;
                        child.parent = Some(*id);
                    }
                    self.nodes.get_mut(id).unwrap().children = children.clone();
                    self.refs.clear();
                }
                SvgOp::AttachRoot { id } => {
                    if !self.nodes.contains_key(id) {
                        return Err(format!("unknown root view id {id}"));
                    }
                    if !self.roots.contains(id) {
                        self.roots.push(*id);
                    }
                }
            }
        }
        let roots = self.roots.clone();
        for root in roots {
            self.resolve_relative(root, self.env.root_font_size);
        }
        Ok(())
    }

    fn resolve_relative(&mut self, id: ViewId, parent_font: f32) {
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let env = self.env.clone();
        let own_font = if node.style.relative.is_empty() {
            if node.style.mask.has(exact_style_api::StyleId::FontSize) {
                node.style.font_size
            } else {
                parent_font
            }
        } else {
            let mut own = if node.style.mask.has(exact_style_api::StyleId::FontSize) {
                node.style.font_size
            } else {
                parent_font
            };
            if let Some((unit, n)) = node.style.relative.get(exact_style_api::StyleId::FontSize) {
                let px = unit.px(n, env.root_font_size, parent_font, 1.0, &env);
                node.style.set_resolved(exact_style_api::StyleId::FontSize, px);
                own = px;
            }
            let ids: Vec<_> = node.style.relative.iter().collect();
            for (sid, unit, n) in ids {
                if sid == exact_style_api::StyleId::FontSize {
                    continue;
                }
                let px = unit.px(n, env.root_font_size, own, 1.0, &env);
                node.style.set_resolved(sid, px);
            }
            own
        };
        let children = node.children.clone();
        for child in children {
            self.resolve_relative(child, own_font);
        }
    }
}

impl SvgTree for SvgArena {
    fn node(&self, id: ViewId) -> Option<SvgNode<'_>> {
        let n = self.nodes.get(&id)?;
        Some(SvgNode {
            id: n.id,
            key: NodeKey { index: n.id, generation: 1 },
            node_type: n.node_type,
            props: &n.props,
            style: &n.style,
            child_ids: &n.children,
            parent: n.parent,
            frame: Frame::default(),
        })
    }

    fn resolve_id(&self, from: ViewId, id: &str) -> Option<ViewId> {
        self.refs.resolve(
            id,
            Some(from),
            || self.by_id.get(id).into_iter().flatten().copied(),
            |v| self.nodes.get(&v).and_then(|n| n.parent),
            |v| self.nodes.get(&v).map(|n| n.children.as_slice()).unwrap_or(&[]).iter().copied(),
        )
    }

    fn env_of(&self, _id: ViewId) -> Env {
        self.env.clone()
    }

    fn computed_inherited(&self, id: ViewId) -> StyleProps {
        let mut chain = Vec::new();
        let mut cur = Some(id);
        while let Some(v) = cur {
            if let Some(n) = self.nodes.get(&v) {
                chain.push(n);
                cur = n.parent;
            } else {
                break;
            }
        }
        let mut out = StyleProps::default();
        for n in chain.into_iter().rev() {
            let set = if n.id == id { n.style.mask } else { n.style.mask.intersect(StyleMask::INHERITED) };
            if !set.is_empty() {
                out.copy_rows(&n.style, set);
            }
        }
        out
    }

    fn len(&self) -> usize {
        self.nodes.len()
    }
}
