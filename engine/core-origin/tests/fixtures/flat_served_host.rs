//! A flat served collection's product: opened through `Collecting::new`, as a product whose
//! plan declares none of the served forms opens.
include!("served_host.rs");

fn main() {
    let envelope = envelope();
    let platform = Box::new(Fixed);
    let engine = Collecting::new(&envelope, 7, platform, DEFAULT_VIEWPORT, links(), origin());
    run(
        engine,
        &envelope,
        CollectionPlan::decode_flat,
        BODY,
        1,
        &[("row-1", "first"), ("row-2", "second")],
    );
}
