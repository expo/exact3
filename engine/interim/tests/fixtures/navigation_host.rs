//! The navigation product for the link check (`tests/linking.rs`): the links its plan's
//! registry selects, a router alone, and no list.
#[allow(dead_code)]
mod core {
    include!("core_host.rs");
    pub fn navigation() {
        run(Links {
            router: Links::ALL.router,
            ..Links::CORE
        });
    }
}
fn main() {
    core::navigation();
}
