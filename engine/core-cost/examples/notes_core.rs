//! Notes on the core with its generated links, as a product runs it: decode, construct,
//! open, answer the list request with three notes, then take and acknowledge every
//! revision. With `EXACT_NOTES_ROWS` it answers with that many notes and holds the
//! engine alive, for a peak-memory reading.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Acknowledgement, Engine, Metrics, Reply, StyledPlatform, Viewport};
use exact_plan::Plan;

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics::new(size * r.runs[0].text.len() as f32 / 2., size, size * 0.75)
    }
}

fn list(n: usize) -> Vec<u8> {
    let rows: Vec<String> = (1..=n)
        .map(|id| format!(r#"{{"id":{id},"title":"Note {id}"}}"#))
        .collect();
    format!("[{}]", rows.join(",")).into_bytes()
}

pub fn main() {
    let n = std::env::var("EXACT_NOTES_ROWS").map_or(3, |v| v.parse().unwrap());
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/notes.plan"));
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
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/notes.links.rs"));
    let mut engine = CoreEngine::<
        '_,
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >::product(&plan, 1, host, LINKS)
    .unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let work = engine.take_work().pop().unwrap();
    let body = std::hint::black_box(list(n));
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    engine.deliver(&work.capability, reply);
    while let Some(r) = engine.take_revision().unwrap() {
        let h = r.header;
        std::hint::black_box(&r);
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation));
    }
    std::hint::black_box(&engine);
}
