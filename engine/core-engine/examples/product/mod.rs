//! An engine product through its first acknowledged frame.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Acknowledgement, Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_plan::Plan;

pub(super) fn open<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u8>(
    bytes: &[u8],
    links: exact_core_plan::Links,
) where
    for<'p> CoreEngine<'p, DATA, EDITS, ROUTES, SELECT>: exact_core_engine::DataPath,
{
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
    let mut engine =
        CoreEngine::<DATA, EDITS, ROUTES, SELECT>::product(&plan, 1, host, links).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    std::hint::black_box(revision);
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
}
