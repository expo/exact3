//! Hello on the core linking `driver_flex_buttons_without_inline` (block + flex + ButtonFrame).
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Acknowledgement, Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_plan::Plan;

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics::new(size * r.runs[0].text.len() as f32 / 2., size, size * 0.75)
    }
}

pub fn main() {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"));
    let plan = Plan::decode(std::hint::black_box(bytes)).unwrap();
    let host = HostInputs {
        viewport: Viewport {
            width: 320.,
            height: 640.,
            font: 16.,
        },
        platform: Box::new(Fixed),
        column: exact_kernel::style::metrics::Column::Web,
    };
    const BASE: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
    const LINKS: exact_core_plan::Links = exact_core_plan::Links {
        layout: Some(exact_core_layout::driver_flex_buttons_without_inline),
        ..BASE
    };
    let mut engine = CoreEngine::<
        '_,
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >::product(&plan, 1, host, LINKS)
    .unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    std::hint::black_box(revision);
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
}
