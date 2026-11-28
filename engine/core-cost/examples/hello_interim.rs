//! Hello opened through `Engine::open` on the current engine with the smallest registry an
//! Apple archive builds (`Links::CORE` with the walking publisher), by the same recipe as
//! `hello_core`: decode, construct, open, take the first revision and acknowledge it.
use exact_engine_api::{Acknowledgement, Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_engine_interim::{Interim, Linked, Links, WALK};

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics::new(size * r.runs[0].text.len() as f32 / 2., size, size * 0.75)
    }
}

pub fn main() {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"));
    let viewport = Viewport {
        width: 320.,
        height: 640.,
        font: 16.,
    };
    let links = Linked(Links::CORE, WALK).into();
    let plan = std::hint::black_box(&bytes[..]);
    let mut engine =
        Interim::from_styled_plan_selected::<false>(plan, 1, Box::new(Fixed), viewport, links)
            .unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    std::hint::black_box(revision);
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
}

/// The same recipe to the acknowledged first frame, returning the engine alive.
#[allow(dead_code)]
pub fn open() -> impl Sized {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"));
    let viewport = Viewport {
        width: 320.,
        height: 640.,
        font: 16.,
    };
    let links = Linked(Links::CORE, WALK).into();
    let plan = std::hint::black_box(&bytes[..]);
    let mut engine =
        Interim::from_styled_plan_selected::<false>(plan, 1, Box::new(Fixed), viewport, links)
            .unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    (engine, revision)
}
