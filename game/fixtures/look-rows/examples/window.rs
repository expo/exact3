//! A window whose first present reads the rows supplied by the fixture build.
use exact_game_look_rows_fixture::Picture;
use exact_game_native::{run_native, Options, Start};
use exact_game_web::WebGame;

fn main() -> std::process::ExitCode {
    let start = Start::new(Default::default(), Default::default()).producers(Picture::producers);
    run_native::<Picture>(Options {
        title: "Look rows",
        start,
        bindings: None,
        size: [544.0, 544.0],
    })
}
