#![allow(dead_code)]
use exact_kernel::{Kernel, Offer};
use exact_runner::{DataError, DataSource, Runner};
use exact_scene::{Facts, Producer, Snapshot};
use std::path::Path;
pub struct NoData;
impl DataSource for NoData {
    fn query(
        &mut self,
        name: &str,
        _: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}
pub fn boot(path: &str) -> Runner<NoData> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path);
    start(contract::compile_path(&path).unwrap())
}
pub fn source(text: &str) -> Runner<NoData> {
    start(contract::compile(text).unwrap())
}
pub fn paint_fixture(path: &str) -> Runner<NoData> {
    boot(path)
}
pub fn start(plan: exact_plan::Plan) -> Runner<NoData> {
    let mut r = Runner::boot(
        plan,
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    r.set_root_font_size(17.).unwrap();
    layout(&mut r);
    r
}
pub fn layout(r: &mut Runner<NoData>) {
    for root in r.roots() {
        r.kernel_mut()
            .compute_layout(root, Offer::definite(390., 844.))
            .unwrap();
    }
}
pub fn press(r: &mut Runner<NoData>, test_id: &str) {
    let n = r.kernel().find_first_by_test_id(test_id).unwrap();
    let id = r.kernel().node_by_key(n).unwrap().id;
    r.dispatch(id, exact_runner::runner::Event::Press).unwrap();
    layout(r);
}
pub fn reply(r: &mut Runner<NoData>, target: &str, file: &str) {
    let requests = r.take_requests();
    let request = requests.iter().find(|r| r.target == target).unwrap();
    let body = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../apps/notes/data")
            .join(file),
    )
    .unwrap();
    r.fulfill(
        request.ticket,
        exact_runner::Outcome::Response(exact_runner::Response {
            status: 200,
            headers: vec![],
            body,
        }),
    )
    .unwrap();
    layout(r);
}
pub fn snapshot(k: &Kernel, visits: &[(u64, String)]) -> Snapshot {
    let revision = Producer::new(1, 1)
        .unwrap()
        .publish(
            k,
            &Facts {
                visits,
                ..Facts::default()
            },
        )
        .unwrap()
        .unwrap();
    let mut s = Snapshot::default();
    s.apply(&revision).unwrap();
    s
}
pub struct Mono;
impl exact_engine_api::Platform for Mono {
    fn measure(&self, text: &str, size: f32, width: f32) -> exact_scene::Metrics {
        use exact_kernel::{
            AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
        };
        let runs = [TextRun::new(
            text,
            TextStyle {
                font_size: size,
                ..TextStyle::from_style(&Default::default())
            },
        )];
        let m = exact_kernel::MonospaceMeasurer::default().measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&Default::default()),
            width: if width.is_finite() {
                AxisOffer::Definite(width)
            } else {
                AxisOffer::MaxContent
            },
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        exact_scene::Metrics::new(m.width, m.height, m.first_baseline.unwrap_or(0.))
    }
}

impl exact_scene::text::StyledPlatform for Mono {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> exact_scene::Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        exact_engine_api::Platform::measure(self, &text, r.runs[0].style.font_size, width)
    }
}

pub fn check_gates(
    k: &Kernel,
    visits: &[(u64, String)],
    nodes: &[exact_painted::Accessible],
) -> Result<(), String> {
    use exact_kernel::PropId;
    let top = visits.last().map(|v| v.0);
    for a in nodes {
        let mut at = k.node(a.node);
        let mut entry = None;
        while let Some(n) = at {
            if let Some(key) = n.props.str(PropId::NavigationKey) {
                entry = key.parse::<u64>().ok();
                break;
            }
            at = n.parent.and_then(|p| k.node(p));
        }
        let reachable = entry.is_none() || entry == top;
        let n = k.node(a.node).unwrap();
        let kind = exact_scene::kind_of(
            n.node_type,
            exact_kernel::ControlKind::of(n.node_type, n.props),
        )
        .unwrap();
        let input = reachable
            && n.props.bool(PropId::Disabled) != Some(true)
            && kind.flags() & (exact_scene::flag::PRESSABLE | exact_scene::flag::EDITABLE) != 0;
        if a.reachable != reachable || a.takes_input != input {
            return Err("covered entry is reachable".into());
        }
        check_gates(k, visits, &a.children)?;
    }
    Ok(())
}

// Different borders distinguish the padding edge from every border edge.
pub const BORDERED: &str = "component Bordered\n  view\n    scroll testId=\"bordered\" width=120 height=80 border-top-width=3 border-right-width=5 border-bottom-width=7 border-left-width=11 border-color=\"#000000\" border-style=\"solid\" border-left-style=\"solid\"\n      box width=200 height=140 flex-shrink=0\n";
