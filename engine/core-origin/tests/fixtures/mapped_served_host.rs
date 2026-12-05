//! A served collection with a mapped field: opened through `Collecting::new_selected` with
//! the links its build emitted.
include!("served_host.rs");

fn main() {
    let envelope = envelope();
    let engine = Collecting::new_selected(
        &envelope,
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        links().into(),
        include!("mapped_served.expr"),
        origin(),
    );
    run(
        engine,
        &envelope,
        CollectionPlan::decode_served_extended,
        BODY,
        1,
        &[("row-1", "one"), ("row-2", "two")],
    );
}
