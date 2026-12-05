use exact_engine_api::host_seams::web_runtime::{WebDom, WebRunner};
use exact_engine_api::host_seams::Viewport;
use exact_scene_schema::dom::{Frame, ViewId};
use exact_scene_schema::NodeType;
use exact_style_api::css::{Env, StyleProps};
use exact_vector::svg::scene::{self, Kind};
use exact_vector::svg::tree::{SvgNode, SvgTree};
use exact_vector::svg::Seg;
use serde_json::{json, Value};

struct WebSvgTree<'a>(&'a WebDom);

impl<'a> SvgTree for WebSvgTree<'a> {
    fn node(&self, id: ViewId) -> Option<SvgNode<'_>> {
        let n = self.0.node(id)?;
        Some(SvgNode {
            id: n.id,
            key: n.key,
            node_type: n.node_type,
            props: n.props,
            style: n.style,
            child_ids: n.child_ids(),
            parent: n.parent,
            frame: Frame::default(),
        })
    }

    fn resolve_id(&self, from: ViewId, id: &str) -> Option<ViewId> {
        self.0.resolve_id(from, id)
    }

    fn env_of(&self, id: ViewId) -> Env {
        self.0.env_of(id)
    }

    fn computed_inherited(&self, id: ViewId) -> StyleProps {
        let mut chain = Vec::new();
        let mut cur = Some(id);
        while let Some(nid) = cur {
            if let Some(n) = self.0.node(nid) {
                chain.push((nid, n.style));
                cur = n.parent;
            } else {
                break;
            }
        }
        let mut out = StyleProps::default();
        for (nid, style) in chain.into_iter().rev() {
            let set = if nid == id { style.mask } else { style.mask.intersect(exact_style_api::StyleMask::INHERITED) };
            if !set.is_empty() {
                out.copy_rows(style, set);
            }
        }
        out
    }

    fn len(&self) -> usize {
        let mut n = 0;
        let mut stack = self.0.roots();
        while let Some(id) = stack.pop() {
            if let Some(node) = self.0.node(id) {
                n += 1;
                stack.extend(node.child_ids().iter().copied());
            }
        }
        n
    }
}

fn preorder_svgs(dom: &WebDom) -> Vec<ViewId> {
    let mut out = Vec::new();
    let mut stack: Vec<ViewId> = dom.roots().into_iter().rev().collect();
    while let Some(id) = stack.pop() {
        if let Some(node) = dom.node(id) {
            if node.node_type == NodeType::Svg {
                out.push(id);
            }
            for &c in node.child_ids().iter().rev() {
                stack.push(c);
            }
        }
    }
    out
}

pub fn oracle(source: &str) -> Vec<Value> {
    let plan = contract::compile(source).unwrap();
    assert!(!plan.regions.is_empty(), "the reference executes conditional regions");
    assert!(exact_vector::bake(&plan).is_err(), "the reference must execute its conditions");
    let runner = WebRunner::boot(plan, (), WebDom::with_monospace(), Viewport::sized(390., 844.), "/").unwrap();
    let dom = runner.kernel();
    let tree = WebSvgTree(dom);
    preorder_svgs(dom)
        .into_iter()
        .map(|id| {
            let node = tree.node(id).unwrap();
            let drawing = scene::resolve(&tree, &node, (0., 0., 24., 24.), &|_, _| None, false);
            assert!(drawing.refused.is_none() && drawing.over.is_none());
            let mut paths = vec![];
            drawing.walk(&mut |item| {
                if let Kind::Shape(shape) = &item.kind {
                    paths.push(
                        shape
                            .path
                            .0
                            .iter()
                            .map(|s| match *s {
                                Seg::Move(x, y) => json!([0, x, y]),
                                Seg::Line(x, y) => json!([1, x, y]),
                                Seg::Cubic(a, b, c, d, e, f) => {
                                    json!([2, a, b, c, d, e, f])
                                }
                                Seg::Close => json!([3]),
                            })
                            .collect::<Vec<_>>(),
                    );
                }
            });
            assert!(!paths.is_empty());
            json!(paths)
        })
        .collect()
}

#[allow(dead_code)] // The folding differential reads paths only.
pub fn paint_sites(source: &str) -> Vec<Vec<(u32, u8, String)>> {
    let plan = contract::compile(source).unwrap();
    let runner = WebRunner::boot(plan, (), WebDom::with_monospace(), Viewport::sized(390., 844.), "/").unwrap();
    let sites: std::collections::BTreeMap<_, _> =
        runner.sites_all().into_iter().map(|(view, site, _)| (view, site.0)).collect();
    let dom = runner.kernel();
    let tree = WebSvgTree(dom);
    preorder_svgs(dom)
        .into_iter()
        .map(|id| {
            let node = tree.node(id).unwrap();
            let drawing = scene::resolve(&tree, &node, (0., 0., 24., 24.), &|_, _| None, false);
            let mut rows = vec![];
            drawing.walk(&mut |item| {
                if let Kind::Shape(shape) = &item.kind {
                    let (channel, paint) = match (&shape.fill, &shape.stroke) {
                        (Some(fill), None) => (0, fill),
                        (None, Some(stroke)) => (1, stroke),
                        _ => panic!("the fixture binds exactly one paint channel"),
                    };
                    rows.push((sites[&item.id], channel, format!("{paint:?}")));
                }
            });
            rows
        })
        .collect()
}
