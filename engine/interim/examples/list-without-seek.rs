#[path = "support/seek.rs"]
mod support;

fn main() {
    support::run(&exact_runner::LISTS_WITHOUT_SEEK, false);
}
