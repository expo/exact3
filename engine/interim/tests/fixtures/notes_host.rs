//! Notes' product for the link check (`tests/linking.rs`): the links its plan's registry
//! selects, a router and requests without account classification, and no list.
#[allow(dead_code)]
mod core {
    include!("core_host.rs");
    pub fn notes() {
        run(Links {
            router: Links::ALL.router,
            requests: Some(exact_engine_interim::SelectedRequests::ORDINARY),
            runner: exact_runner::RunnerLinks {
                requests: Some(&exact_runner::runner::RequestLinks::ORDINARY),
                ..exact_runner::RunnerLinks::CORE
            },
        });
    }
}
fn main() {
    core::notes();
}
