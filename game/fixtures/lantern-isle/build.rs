//! Bake the authored level and model once, for both native and page builds.
#![forbid(unsafe_code)]
use exact_game_core::{Game, Input, Registration, World};
#[path = "src/level.rs"]
mod level;
use level::{Authored, Level};
#[path = "build/records.rs"]
mod records;

// The scene contains one typed table. Its bake needs no runtime component lists.
struct Tables;
impl Game for Tables {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn main() {
    for path in [
        "art/crate.gltf",
        "content/island.scene",
        "src/level.rs",
        "build/records.rs",
        "build.rs",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("build output"));
    let (model, level) = records::records::<Tables>();
    std::fs::write(output.join("crate.model"), model).expect("write baked crate");
    std::fs::write(output.join("island.level"), level).expect("write baked island");
}
