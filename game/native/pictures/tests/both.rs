//! Each game that opens the native host's window and that plain Cargo builds
//! whole, drawn on the native executor and on wgpu on the same device: Belfry, the
//! guide and Easel, each at its first frame and after one and sixty held
//! ticks, from its window's own start. None of them gives a shader bundle, so the check gives each the
//! bundle its build would (gpu/census README, "A game's shader bundle") and
//! draws it on the native executor from that, with no shader source compiled. Equal bytes,
//! or each difference counted and placed.
//!
//! Look rows and Plant Life are not drawn here, and are not comparable from a
//! check of another package: each one's window draws look rows that its own
//! build bakes and gives the compiler (and Plant Life's, art that build writes).
//! Built by Cargo alone, Look rows refuses its first present (E0751), before
//! either executor draws it. Their pictures are their own builds' to compare.
//!
//! These bake shaders for the platform executor, so they are ignored by default:
//! `cargo test -p exact-game-native-pictures -- --ignored --nocapture`.
#![cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "../../tests/bundle/mod.rs"]
mod bundle;
#[path = "../../tests/pictures/mod.rs"]
mod pictures;

use exact_game_core::Game;
#[cfg(target_os = "macos")]
use exact_game_native::metal::Metal as Native;
#[cfg(target_os = "linux")]
use exact_game_native::vulkan::Vulkan as Native;
use exact_game_native::{held, Command, Options, Renderer, Wgpu};
use exact_game_web::WebGame;
use std::path::{Path, PathBuf};

/// The directory of one invocation of a check, named for it: its frames, its
/// pictures and its baked assets are written there and nowhere else, so two
/// checks of one process that draw the same games at once keep apart.
fn own(invocation: &str) -> PathBuf {
    let dir = format!(
        "exact-game-native-pictures-{}-{invocation}",
        std::process::id()
    );
    std::env::temp_dir().join(dir)
}

/// An invocation's directory, made empty, and removed when the check ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(invocation: &str) -> Scratch {
        let dir = own(invocation);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two invocations of one process write no file of the same path, whatever
/// they name alike: each one's directory is its own.
fn apart(own: impl Fn(&str) -> PathBuf) -> Result<(), String> {
    let (one, other) = (own("the pictures"), own("the seeded picture"));
    for file in ["Belfry.frames", "Belfry-metal.png", "easel-baked"] {
        if one.join(file) == other.join(file) {
            return Err(format!("two invocations both write {:?}", one.join(file)));
        }
    }
    Ok(())
}

#[test]
fn each_invocation_writes_in_a_directory_of_its_own() {
    apart(own).unwrap();
}

/// The directory that was: one for the process, which both checks wrote in.
#[test]
fn seeded_one_directory_for_every_invocation_is_refused() {
    let one = |_: &str| own("");
    let refusal = apart(one).unwrap_err();
    assert!(refusal.contains("Belfry.frames"), "{refusal}");
}

/// A game's window, drawn after each of `ticks` held ticks (none is the first
/// frame shown, with all of its start on the device) on the native
/// executor, from the bundle of its `producers`, and on wgpu, from its text:
/// how many pictures were compared and found equal. `seed` changes each native
/// picture as a wrong pixel would.
fn on_both<G: Game>(
    scratch: &Path,
    name: &str,
    window: impl Fn() -> Options<G>,
    producers: impl Fn(&mut Renderer),
    ticks: [u64; 3],
    seed: impl Fn(&mut [u8]),
) -> Result<usize, String> {
    let plain = window();
    let bundle = bundle::bundle_in(scratch, &plain, producers, ticks[2], name);
    let keyed = window();
    let keyed = Options {
        start: keyed.start.shaders(bundle),
        ..keyed
    };
    for ticks in ticks {
        // A screenshot asked for is what makes a held run draw on a device.
        let shot = |file: &str| Command {
            held: true,
            ticks,
            screenshot: Some(scratch.join(format!("{name}-{file}.png"))),
            ..Command::default()
        };
        let what = format!("{name} after {ticks} ticks");
        let (_, native) = held::run_with::<Native, G>(&keyed, &shot("native"))?;
        let (_, reference) = held::run_with::<Wgpu, G>(&plain, &shot("reference"))?;
        let size = native.report.pixels;
        if size != reference.report.pixels || native.hash != reference.hash {
            return Err(format!(
                "{what}: the two runs are not one world at one size"
            ));
        }
        let mut picture = native.picture.ok_or("no native picture")?;
        seed(&mut picture);
        let reference = reference.picture.ok_or("no picture on the reference")?;
        pictures::the_references(&what, &picture, &reference, size)?;
        println!("{what}: {}x{} pixels, equal bytes", size[0], size[1]);
    }
    Ok(ticks.len())
}

/// Easel's assets baked into a directory of `scratch`, as its window reads
/// them.
fn easel_baked(scratch: &Path) -> Result<PathBuf, String> {
    use exact_game_asset_bake::{bake_dir, Seeds};
    let dir = scratch.join("easel-baked");
    let mut described = exact_game_core::authoring::describe::<exact_game_easel::Easel, ()>()?;
    described.declare(exact_game_easel::ASSETS);
    let assets = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/easel/assets");
    let (assets, hz) = (std::path::Path::new(assets), described.hz);
    bake_dir(assets, &dir, described.assets, vec![], hz, Seeds::default())
        .map_err(|e| e.join("\n"))?;
    Ok(dir)
}

/// Every game's window on both executors, each difference kept to the end,
/// with every file of the invocation in its own directory.
fn every_window(invocation: &str, seed: impl Fn(&mut [u8]) + Copy) -> Result<usize, String> {
    let scratch = Scratch::new(invocation);
    let scratch = scratch.0.as_path();
    let (mut compared, mut failures) = (0, vec![]);
    let mut check = |held: Result<usize, String>| match held {
        Ok(pictures) => compared += pictures,
        Err(failure) => failures.push(failure),
    };
    let ticks = [0, 1, 60];
    check(on_both(
        scratch,
        "Belfry",
        exact_game_belfry::window,
        exact_game_belfry::add_producers,
        ticks,
        seed,
    ));
    let guide = <exact_game_guide::GuideGame as WebGame>::producers;
    check(on_both(
        scratch,
        "the guide",
        exact_game_guide::window,
        guide,
        ticks,
        seed,
    ));
    match easel_baked(scratch) {
        Ok(baked) => {
            // Easel's producers are its pictures', added over a shelf that
            // holds the catalogue its bake wrote.
            let pictures = |renderer: &mut Renderer| {
                let shelf = exact_game_asset::Shelf::default();
                let catalogue = std::fs::read(baked.join("catalogue")).expect("the catalogue");
                let shelved = exact_game_asset::Arrival::begin(&shelf, catalogue, 1 << 20);
                assert!(shelved.is_ok(), "the baked catalogue was refused");
                exact_game_easel::pictures(renderer, &shelf);
            };
            let window = || exact_game_easel::window(baked.clone());
            check(on_both(scratch, "Easel", window, pictures, ticks, seed));
        }
        Err(refused) => failures.push(format!("Easel's bake: {refused}")),
    }
    match failures.is_empty() {
        true => Ok(compared),
        false => Err(failures.join("\n")),
    }
}

#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn every_window_fixtures_picture_is_the_references_byte_for_byte() {
    let compared = every_window("the pictures", |_| {}).unwrap();
    assert_eq!(compared, 9, "three games, each at three ticks");
    println!("{compared} pictures of 3 games' windows compared, each equal bytes");
}

/// One channel of one pixel off by one on the native executor is refused in every game's
/// window, counted and placed.
#[test]
#[ignore = "bakes native shaders and draws on the device"]
fn seeded_a_window_fixtures_picture_one_channel_off_is_refused() {
    let seeded = |picture: &mut [u8]| picture[4 * 7 + 1] ^= 1;
    let refusal = every_window("the seeded picture", seeded).unwrap_err();
    for game in ["Belfry", "the guide", "Easel"] {
        let wanted = format!("{game} after 0 ticks: 1 of ");
        assert!(refusal.contains(&wanted), "{game}: {refusal}");
    }
    assert!(refusal.contains("the first at (7, 0)"), "{refusal}");
}
