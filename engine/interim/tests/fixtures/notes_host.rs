//! Notes' product for the link check (`tests/linking.rs`): the links its plan's registry
//! selects, a router and requests, and no list.
#[allow(dead_code)]
mod core {
    include!("core_host.rs");
    pub fn notes() {
        run(Links {
            router: Links::ALL.router,
            requests: Links::ALL.requests,
            runner: exact_runner::RunnerLinks {
                requests: exact_runner::RunnerLinks::ALL.requests,
                ..exact_runner::RunnerLinks::CORE
            },
        });
    }
}
fn main() {
    core::notes();
}
