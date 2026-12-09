//! Notebook over its origin collection as a session archive builds it
//! (`engine/interim/tests/linking/origin_styled.rs`): through
//! `Collecting::from_styled_selected` over a registry filled at run time, selecting a list
//! without seek and its feedback entry, then the session surface. It links no router.
include!("notebook_host.rs");
include!("notebook_origin_styled.rs");
include!("notebook_surface.rs");
include!("notebook_registry.rs");

fn main() {
    let envelope = input(1);
    let mut engine = open(&envelope, registry(links()));
    surface(&mut engine);
}
