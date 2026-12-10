use exact_core_engine::{CoreEngine, DevStyleSnapshot, HostInputs, SsrViewId};
use exact_engine_api::{Engine, Measurement, Metrics, StyledPlatform, Viewport};
use exact_kernel_style::{
    svg::{self, Paint, Seg, Viewport as SvgViewport},
    NodeType, StyleId,
};
use serde_json::{json, Value};

struct Text;
impl StyledPlatform for Text {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics { width: 40., height: size, baseline: size }
    }
}

fn boot_snapshot(plan: exact_plan::Plan) -> DevStyleSnapshot {
    if let Ok(mut engine) = CoreEngine::new(
        plan.clone(),
        1,
        HostInputs {
            viewport: Viewport { width: 390., height: 844., font: 17. },
            platform: Box::new(Text),
            column: exact_kernel_style::style::metrics::column(),
        },
    ) {
        engine.open("/").unwrap();
        return engine.style_snapshot().unwrap();
    }
    exact_core_engine::project_static_snapshot(&plan, &[]).unwrap()
}

fn svg_roots_in(snap: &DevStyleSnapshot) -> Vec<SsrViewId> {
    fn walk(snap: &DevStyleSnapshot, id: SsrViewId, out: &mut Vec<SsrViewId>) {
        let Some(node) = snap.view_node(id) else {
            return;
        };
        if node.node_type == NodeType::Svg {
            out.push(id);
            return;
        }
        for child in node.children() {
            walk(snap, child, out);
        }
    }
    let mut out = Vec::new();
    for root in snap.roots() {
        walk(snap, root, &mut out);
    }
    out
}

fn walk_shapes(
    snap: &DevStyleSnapshot,
    id: SsrViewId,
    vp: SvgViewport,
    visit: &mut impl FnMut(SsrViewId, svg::Path, &exact_kernel_style::StyleProps),
) {
    let Some(node) = snap.view_node(id) else {
        return;
    };
    if let Some(path) = svg::geometry(node.node_type, node.props, node.style, vp) {
        visit(id, path, node.style);
    }
    for child in node.children() {
        walk_shapes(snap, child, vp, visit);
    }
}

pub fn oracle(source: &str) -> Vec<Value> {
    let plan = contract::compile(source).unwrap();
    assert!(!plan.regions.is_empty(), "the reference executes conditional regions");
    assert!(exact_vector::bake(&plan).is_err(), "the reference must execute its conditions");
    let snap = boot_snapshot(plan);
    svg_roots_in(&snap)
        .into_iter()
        .map(|id| {
            let root = snap.view_node(id).unwrap();
            let (vw, vh) = svg::view_box(root.props)
                .map(|vb| (vb.width, vb.height))
                .unwrap_or((24., 24.));
            let env = exact_kernel_style::Env::default();
            let vp = SvgViewport { width: vw, height: vh, env: &env };
            let mut paths = vec![];
            walk_shapes(&snap, id, vp, &mut |_, path, _| {
                paths.push(
                    path.0
                        .iter()
                        .map(|s| match *s {
                            Seg::Move(x, y) => json!([0, x, y]),
                            Seg::Line(x, y) => json!([1, x, y]),
                            Seg::Cubic(a, b, c, d, e, f) => json!([2, a, b, c, d, e, f]),
                            Seg::Close => json!([3]),
                        })
                        .collect::<Vec<_>>(),
                );
            });
            assert!(!paths.is_empty());
            json!(paths)
        })
        .collect()
}

fn resolve_paint(paint: &Paint, style: &exact_kernel_style::StyleProps) -> Option<String> {
    match paint {
        Paint::None => None,
        Paint::CurrentColor => Some(format!("{:?}", style.text_color.resolve(false))),
        Paint::Color(c) => Some(format!("{:?}", c.resolve(false))),
        Paint::Url(..) => Some(format!("{paint:?}")),
    }
}

#[allow(dead_code)] // The folding differential reads paths only.
pub fn paint_sites(source: &str) -> Vec<Vec<(u32, u8, String)>> {
    let plan = contract::compile(source).unwrap();
    let snap = boot_snapshot(plan);
    svg_roots_in(&snap)
        .into_iter()
        .map(|id| {
            let root = snap.view_node(id).unwrap();
            let (vw, vh) = svg::view_box(root.props)
                .map(|vb| (vb.width, vb.height))
                .unwrap_or((24., 24.));
            let env = exact_kernel_style::Env::default();
            let vp = SvgViewport { width: vw, height: vh, env: &env };
            let mut rows = vec![];
            walk_shapes(&snap, id, vp, &mut |shape_id, _, style| {
                let fill = if style.mask.has(StyleId::Fill) {
                    resolve_paint(&style.fill, style)
                } else {
                    resolve_paint(&Paint::CurrentColor, style)
                };
                let stroke = if style.mask.has(StyleId::Stroke) {
                    resolve_paint(&style.stroke, style)
                } else {
                    None
                };
                let (channel, paint) = match (fill, stroke) {
                    (Some(fill), None) => (0, fill),
                    (None, Some(stroke)) => (1, stroke),
                    _ => panic!("the fixture binds exactly one paint channel"),
                };
                let site = snap.view_site(shape_id).unwrap().0;
                rows.push((site, channel, paint));
            });
            rows
        })
        .collect()
}
