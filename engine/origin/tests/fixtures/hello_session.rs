// The smallest app's session: Hello's plan, measured by a styled platform and constructed
// through `CoreEngine::selected` over a registry filled at run time, then opened, lent a
// live clock and driven through the session surface.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::{Links, StyleColumn};
use exact_engine_api::*;
use exact_plan::Plan;
use std::hint::black_box;

struct Styled;
impl StyledPlatform for Styled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(17., |run| run.style.font_size);
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

/// The file argument `n` names, or nothing.
#[inline(never)]
fn input(n: usize) -> Vec<u8> {
    std::env::args_os()
        .nth(n)
        .map_or_else(Vec::new, |path| std::fs::read(path).unwrap_or_default())
}

include!("notebook_surface.rs");

/// Open Hello over `links` and drive the surface.
fn run(links: Links) {
    let plan = Plan::decode(&input(1)).unwrap();
    let inputs = HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Styled),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::selected(plan, 7, inputs, black_box(links)).unwrap();
    engine.open("/").unwrap();
    // A device session exports the live clock, so its archive links what lending one reaches.
    assert_eq!(engine.live_clock(Box::new(|| 0.0)), Verdict::Accepted);
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let ack = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        println!("{h:?}");
    }
    surface(&mut engine);
}
