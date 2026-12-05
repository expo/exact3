// The smallest app's session: Hello's plan, measured by a styled platform and constructed
// through `Interim::from_styled_plan_selected` over a registry filled at run time, then
// opened, lent a live clock and driven through the session surface.
use exact_engine_api::*;
use exact_engine_interim::{Interim, Linked, Links, ReplyEntry, SelectedLinks};
use exact_engine_interim::{DEFAULT_VIEWPORT, WALK};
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

/// Open Hello over `links` and the reply entry the registry holds, and drive the surface.
fn run(links: Links, reply: Option<ReplyEntry<exact_engine_interim::Declared>>) {
    let plan = input(1);
    // The registry's rows are filled at run time, as an archive's are by the rows its host
    // calls: the compiler sees none of them.
    let selected = SelectedLinks::from_registry(
        black_box(Linked(links, WALK)),
        black_box(reply),
        black_box(None),
        black_box(None),
    );
    let platform = Box::new(Styled);
    let engine =
        Interim::from_styled_plan_selected::<false>(&plan, 7, platform, DEFAULT_VIEWPORT, selected);
    let mut engine = engine.unwrap();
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
