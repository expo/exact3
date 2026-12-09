use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Engine, Measurement, Metrics, StyledPlatform, Viewport};
use exact_kernel::{
    svg::{
        scene::{self, Kind},
        Seg,
    },
    NodeType,
};
use serde_json::{json, Value};

struct Text;
impl StyledPlatform for Text {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics { width: 40., height: size, baseline: size }
    }
}

fn boot_snapshot(plan: exact_plan::Plan) -> exact_core_engine::DevStyleSnapshot {
    let mut engine = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport { width: 390., height: 844., font: 17. },
            platform: Box::new(Text),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    engine.open("/").unwrap();
    engine.style_snapshot().unwrap()
}

pub fn oracle(source: &str) -> Vec<Value> {
    let plan = contract::compile(source).unwrap();
    assert!(!plan.regions.is_empty(), "the reference executes conditional regions");
    assert!(exact_vector::bake(&plan).is_err(), "the reference must execute its conditions");
    let snap = boot_snapshot(plan);
    let kernel = snap.kernel();
    kernel
        .preorder_where(&kernel.roots(), |ty, _| ty == NodeType::Svg)
        .into_iter()
        .map(|id| {
            let node = kernel.node(id).unwrap();
            let drawing = scene::resolve(kernel, &node, (0., 0., 24., 24.), &|_, _| None, false);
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
                                Seg::Cubic(a, b, c, d, e, f) => json!([2, a, b, c, d, e, f]),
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
    let snap = boot_snapshot(plan);
    let kernel = snap.kernel();
    kernel
        .preorder_where(&kernel.roots(), |ty, _| ty == NodeType::Svg)
        .into_iter()
        .map(|id| {
            let node = kernel.node(id).unwrap();
            let drawing = scene::resolve(kernel, &node, (0., 0., 24., 24.), &|_, _| None, false);
            let mut rows = vec![];
            drawing.walk(&mut |item| {
                if let Kind::Shape(shape) = &item.kind {
                    let (channel, paint) = match (&shape.fill, &shape.stroke) {
                        (Some(fill), None) => (0, fill),
                        (None, Some(stroke)) => (1, stroke),
                        _ => panic!("the fixture binds exactly one paint channel"),
                    };
                    let site = snap.view_site(item.id).unwrap().0;
                    rows.push((site, channel, format!("{paint:?}")));
                }
            });
            rows
        })
        .collect()
}
