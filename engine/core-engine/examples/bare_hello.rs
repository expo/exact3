use exact_core::layout_seam::Constraints;
use exact_plan::Plan;

fn main() {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"));
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
    let plan = Plan::decode(std::hint::black_box(bytes)).unwrap();
    let mut session =
        exact_core_plan::boot_linked::<{ LINKS.data.is_some() }, { LINKS.selection() }>(
            &plan,
            1,
            Constraints::new(320 * 64, 640 * 64),
            "/",
            0.,
            LINKS.in_column(exact_core_plan::StyleColumn::Web),
        )
        .unwrap();
    let revision = session.take_revision().unwrap();
    let epoch = revision.epoch;
    std::hint::black_box(revision);
    session.acknowledge(epoch).unwrap();
}
