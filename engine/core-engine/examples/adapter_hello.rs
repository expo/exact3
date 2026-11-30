//! The hello product opened through `Engine::open` with its generated links: a plan
//! without sources selects no source, fetch or reply code, and one without a router no
//! route code.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Acknowledgement, Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_plan::Plan;

fn main() {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"));
    let plan = Plan::decode(std::hint::black_box(bytes)).unwrap();
    let viewport = Viewport {
        width: 320.,
        height: 640.,
        font: 16.,
    };
    struct Fixed;
    impl StyledPlatform for Fixed {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let size = r.runs[0].style.font_size;
            Metrics::new(size * r.runs[0].text.len() as f32 / 2., size, size * 0.75)
        }
    }
    let host = HostInputs {
        viewport,
        platform: Box::new(Fixed),
        column: exact_kernel::style::metrics::Column::Web,
    };
    // The product's source, edit and route selections are its links', fixed at compile
    // time: route code by its router alone.
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
    let mut engine = CoreEngine::<
        '_,
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
    >::product(&plan, 1, host, LINKS)
    .unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    std::hint::black_box(revision);
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
}
