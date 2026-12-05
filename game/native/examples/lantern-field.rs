//! Lantern Field in a window: `cargo run -p exact-game-native --example lantern-field`.
//! WASD moves the keeper; Space or a click rings the bell.
use exact_game_lantern_field::{bindings, sprites, Args, LanternField, IDENTITY};
use exact_game_native::{Options, Renderer, Start};

fn producers(renderer: &mut Renderer) {
    renderer.add(sprites());
}

fn main() -> std::process::ExitCode {
    let args = Args {
        moths: 200,
        ..Args::default()
    };
    let start = Start::new(IDENTITY, args)
        .seed(0x1a17_3f13)
        .producers(producers);
    let size = [960.0, 640.0];
    let options = Options {
        title: "Lantern Field",
        start,
        bindings: Some(bindings()),
        size,
    };
    #[cfg(feature = "wgpu")]
    {
        exact_game_native::run::<LanternField>(options)
    }
    #[cfg(not(feature = "wgpu"))]
    {
        exact_game_native::run_native::<LanternField>(options)
    }
}
