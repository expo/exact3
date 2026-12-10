//! Wharf in a window on the Metal screen (LLP 1187 D3): its bundle is installed
//! by key and no shader module is made from source over every frame the
//! window's device is given, and a bundle without its
//! sprites row is refused by name. Its pictures at three ticks of its scripted
//! run, read back from the window's drawable, are Metal offscreen's and the
//! reference's; its world hash is the native pin and the straight run's; and a
//! contact sheet of the window at those ticks is written under `target/`.
use super::hashes;
use super::window::{Check, Pumped as Main, Three};
use exact_game_core::InputKind;
use exact_game_native::{Event, Options, Start};
use exact_game_render_core::ShaderKeys;
use exact_game_wharf::{Args, WharfGame, IDENTITY};
use exact_gpu_device::Device;

/// The ticks filmed: the first crate falls; the fourth falls past the line onto
/// a sleeping stack; the run is won, every crate asleep.
const FILMED: [u64; 3] = [60, 450, 900];
/// The world's hash after the script's last tick, natively.
const PIN: u64 = 0xbf30_b379_2595_af52;

pub fn options() -> Options<WharfGame> {
    // The seed the straight run starts from.
    let start = Start::new(IDENTITY, Args::default()).seed(1);
    let start = start.producers(exact_game_wharf::producers);
    Options {
        title: "Wharf",
        start,
        bindings: Some(super::keys::bindings()),
        size: super::keys::SIZE,
    }
}

/// The key that sends an action of the script.
fn key(action: &str) -> &'static str {
    match action {
        "drop" => "Space",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        other => panic!("Wharf's script has no action {other}"),
    }
}

pub fn filmed(main: &mut Main) -> Vec<String> {
    match run(main) {
        Ok(()) => vec![],
        Err(e) => vec![e],
    }
}

fn run(main: &mut Main) -> Check {
    let bundle = super::bundle::bundle(&options(), exact_game_wharf::producers, 60, "wharf");
    refuses_a_missing_row(main, &bundle)?;
    let mut three = Three::new(main, &options(), &bundle, None)?;
    let mut pictures = vec![];
    for tick in 0..=*FILMED.last().unwrap() {
        if let Some(at) = FILMED.iter().position(|f| *f == tick) {
            let (picture, pixels) = three.draw(main, &format!("Wharf at tick {tick}"))?;
            println!("wharf: tick {tick}: {}", what_is_shown(at));
            pictures.push((picture, pixels));
        }
        if tick == *FILMED.last().unwrap() {
            break;
        }
        for event in hashes::inputs(tick) {
            let (action, down) = match &event.kind {
                InputKind::Pressed(a) => (a.as_str(), true),
                InputKind::Released(a) => (a.as_str(), false),
                other => panic!("Wharf's script sends {other:?}"),
            };
            three.apply(Event::Key(key(action).into(), down))?;
        }
        three.advance(1)?;
    }
    // Over every frame the window's device was given, the host's first ones
    // included: each module by key, none from text; and the device loaded
    // baked libraries and compiles no source.
    let screen = three.screen.borrow();
    let (sources, keyed) = (screen.screen().sources, screen.screen().keyed);
    // The device's counters are a development build's; a release reads none.
    #[cfg(debug_assertions)]
    let loaded = Some(screen.screen().metal.device().counters().libraries_loaded);
    #[cfg(not(debug_assertions))]
    let loaded: Option<u64> = None;
    super::window::ensure!(
        sources == 0 && keyed > 0 && loaded != Some(0) && !screen.screen().compiles_source(),
        "the window's device was given {sources} modules from source and {keyed} by key, and loaded {loaded:?} baked libraries"
    );
    println!("wharf: the window's device made {keyed} modules by key, none from source, and loaded {loaded:?} baked libraries (counted in development)");
    drop(screen);
    let hash = three.window.sim().hash();
    let straight = hashes::straight(Args::default(), *FILMED.last().unwrap(), None);
    println!(
        "wharf: the world's hash after tick {}: {hash:#018x}",
        FILMED.last().unwrap()
    );
    super::window::ensure!(
        straight.last() == Some(&hash),
        "the window's world hash {hash:#018x} is not the straight run's {:#018x?}",
        straight.last()
    );
    super::window::ensure!(
        hash == PIN,
        "the world hash {hash:#018x} is not the pin {PIN:#018x}"
    );
    sheet(&pictures)
}

/// What the window shows at the `at`-th filmed tick.
fn what_is_shown(at: usize) -> &'static str {
    [
        "the first crate falls from the crane",
        "a crate falls past the line onto the sleeping stack",
        "the run is won, every crate asleep",
    ][at]
}

/// A bundle without the sprites row: the world is refused, naming the selection.
fn refuses_a_missing_row(main: &mut Main, bundle: &[u8]) -> Check {
    let (mut keys, manifest) = ShaderKeys::decode(bundle)?;
    let sprites = keys
        .0
        .keys()
        .find(|s| s.name == "sprites")
        .ok_or("Wharf's bundle has no sprites row")?
        .clone();
    keys.0.remove(&sprites);
    let short = [keys.encode(), manifest.to_vec()].concat();
    match Three::new(main, &options(), &short, None) {
        Err(refusal) if refusal.contains("sprites") => {
            println!("wharf: a bundle without its sprites row is refused: {refusal}");
            Ok(())
        }
        Err(other) => Err(format!(
            "a short bundle was refused for another reason: {other}"
        )),
        Ok(_) => Err("a bundle without the sprites row was taken".into()),
    }
}

/// Writes the window's pictures side by side, at half their size, as
/// `target/metal-window/wharf.png`.
fn sheet(pictures: &[(Vec<u8>, [u32; 2])]) -> Check {
    let [width, height] = pictures[0].1;
    let (w, h) = (width / 2, height / 2);
    let sheet_width = w * pictures.len() as u32;
    let mut sheet = vec![0u8; (sheet_width * h * 4) as usize];
    for (i, (picture, _)) in pictures.iter().enumerate() {
        for y in 0..h {
            for x in 0..w {
                let from = (((y * 2) * width + x * 2) * 4) as usize;
                let to = ((y * sheet_width + i as u32 * w + x) * 4) as usize;
                sheet[to..to + 4].copy_from_slice(&picture[from..from + 4]);
            }
        }
    }
    let target = std::env::current_exe().unwrap();
    let dir = target.parent().unwrap();
    let profile =
        if dir.ends_with("out") && dir.ancestors().nth(3).is_some_and(|p| p.ends_with("build")) {
            dir.ancestors().nth(4).unwrap()
        } else {
            dir.parent().unwrap()
        };
    let target = profile.parent().unwrap().join("metal-window");
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    let path = target.join("wharf.png");
    let png = exact_game_native::held::png(&sheet, [sheet_width, h], false);
    std::fs::write(&path, png).map_err(|e| e.to_string())?;
    println!("wharf: the window at ticks {FILMED:?}: {}", path.display());
    Ok(())
}
