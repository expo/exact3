use exact_apple_session::DEFAULT_VIEWPORT;
use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::{Links, StyleColumn};
use exact_engine_api::*;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request
            .runs
            .iter()
            .map(|run| AsRef::<str>::as_ref(&run.text))
            .collect();
        let size = request.runs[0].style.font_size;
        let width = match request.width {
            AxisOffer::Definite(width) => width,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        Metrics {
            width: (text.len() as f32 * size).min(width),
            height: size,
            baseline: size,
        }
    }
}

const LINKS: Links = {
    let base = exact_core_link::dynamic(StyleColumn::Web);
    if INPUTS {
        base
    } else {
        Links {
            property_mask: base.property_mask
                & !(exact_core_plan::LISTS | exact_core_plan::WINDOWS | exact_core_plan::TIMERS),
            routes: None,
            regions: None,
            clips: None,
            data: None,
            fetches: None,
            theme: None,
            columns: None,
            native: None,
            ..base
        }
    }
};

type SelectedEngine = CoreEngine<
    { LINKS.data.is_some() },
    { exact_core_engine::edits(&LINKS) },
    { exact_core_engine::routes(&LINKS) },
    { LINKS.selection() },
>;

fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).expect("supply the delivered plan")).unwrap();
    let plan =
        exact_plan::Plan::decode_admitted::<{ exact_plan::table_id::BASE_MASK }>(&bytes).unwrap();
    let host = HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Fixed),
        column: StyleColumn::Web,
    };
    let mut engine = SelectedEngine::product(plan, 7, host, LINKS).unwrap();
    engine.open("/").unwrap();
    let test_id = std::env::args().nth(3).unwrap_or_else(|| "list".into());
    let node = match engine.sync(Question::Find { test_id }).unwrap() {
        Answered::Node(node) => node.unwrap_or(0),
        _ => panic!("find returns a node"),
    };
    let event = match std::env::args().nth(2).as_deref() {
        Some("clock") => Event::Clock { by_ms: Some(20.0) },
        _ => Event::Scroll {
            node,
            motion: ScrollMotion::End,
            position: None,
        },
    };
    assert_eq!(engine.post(event), Verdict::Queued);
    println!("{:?}", engine.run());
    println!("{:?}", engine.take_revision().unwrap().unwrap().header);
}
