//! The origin Notebook session's seed (`engine/interim/tests/linking/origin_styled.rs`): the
//! same run-time registry with the router row selected, so the runner's router is linked.
//! The check must refuse it.
include!("notebook_host.rs");
include!("notebook_origin_styled.rs");
include!("notebook_surface.rs");
include!("notebook_registry.rs");

fn main() {
    let envelope = input(1);
    let mut engine = open(&envelope, registry(links()));
    surface(&mut engine);
}
