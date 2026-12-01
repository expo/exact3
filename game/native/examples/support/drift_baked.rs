use super::{bundle, screen};
use exact_game_native::{Options, Renderer, Start};
use exact_game_web_fixture::{Args, Drift, IDENTITY};

fn producers(renderer: &mut Renderer) {
    renderer.add(exact_game_drift::sprites());
    renderer.add(exact_game_drift::meshes());
}

pub fn main() -> std::process::ExitCode {
    let start = Start::new(IDENTITY, Args::default());
    let start = start.seed(exact_game_drift::SEED).producers(producers);
    let start = match bundle::beside("drift.shaders") {
        Ok(Some(bundle)) => start.shaders(bundle),
        Ok(None) => start,
        Err(unread) => {
            eprintln!("{unread}");
            return std::process::ExitCode::FAILURE;
        }
    };
    screen::run::<Drift>(Options {
        title: "Drift",
        start,
        bindings: Some(exact_game_drift::bindings()),
        size: [544.0, 544.0],
    })
}
