#[path = "../common/mod.rs"]
mod common;

fn main() -> std::process::ExitCode {
    exact_game_native::run(common::rejected_shader())
}
