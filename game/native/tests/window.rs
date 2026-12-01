//! A window's picture is the picture. One held script, run in a window and with
//! none, writes the same screenshot, report and hash; and in the window the frame
//! read back is one whose present was shown, and the window's own texture after
//! the blit holds the same pixels (the run refuses otherwise). These open windows,
//! so they are ignored by default:
//! `cargo test -p exact-game-native --test window -- --ignored`.
mod bundle;
mod common;
#[cfg(target_os = "linux")]
#[path = "window/vulkan.rs"]
mod vulkan;
#[cfg(target_os = "linux")]
#[path = "bundle/wharf.rs"]
mod wharf;

use common::*;

type Check = Result<(), String>;

const SCRIPT: &str = "0 draw 0.5
10 key KeyD down
20 pointer 100 80 down
22 pointer 100 80 up
25 key KeyD up
30 size 400x300 1
30 draw 0.25
40 size 400x300 2
45 draw 0.75
";

/// The default entry's driver: Wharf through `run`, with its bundle beside it.
const DEFAULT_ENTRY: &str = "default-entry";

/// A held run of `game` over the script, in a window or not: what it printed,
/// its screenshot and its report.
fn held_run(game: &str, window: bool, seed: Option<&str>) -> Result<[Vec<u8>; 3], String> {
    let name = format!("{game}-{window}-{seed:?}");
    let input = scratch(&format!("{name}.txt"));
    let (png, json) = (
        scratch(&format!("{name}.png")),
        scratch(&format!("{name}.json")),
    );
    std::fs::write(&input, SCRIPT).unwrap();
    let mut command = std::process::Command::new(example(game));
    command.args(["--held", "--ticks", "60", "--hash", "--input"]);
    command
        .arg(&input)
        .arg("--screenshot")
        .arg(&png)
        .arg("--report")
        .arg(&json);
    if window {
        command.arg("--window");
    }
    if let Some(seed) = seed {
        command.args(["--seed", seed]);
    }
    let out = command.output().unwrap();
    let logged = String::from_utf8_lossy(&out.stderr);
    // The default entry's driver with its bundle runs on the Metal screen on
    // this Mac, and says so on the first line it logs: a stay is refused.
    let first = logged
        .lines()
        .find(|line| !line.ends_with("Metal API Validation Enabled"))
        .unwrap_or("");
    let chose = game != DEFAULT_ENTRY || first.starts_with("the host runs on the Metal screen (");
    if !out.status.success() || !chose {
        return Err(logged.into_owned());
    }
    let read = |path| std::fs::read(path).unwrap();
    Ok([out.stdout, read(&png), read(&json)])
}

/// The window's run, seeded or not, against the same script with no window.
fn same_picture(game: &str, seed: Option<&str>) -> Check {
    let none = held_run(game, false, None)?;
    let window = held_run(game, true, seed)?;
    for (at, what) in ["hashes", "screenshots", "reports"].into_iter().enumerate() {
        if none[at] != window[at] {
            return Err(format!(
                "{game}: the {what} with a window and with none differ"
            ));
        }
    }
    eprintln!(
        "{game}: hash {} and {}-byte screenshot equal with a window and with none",
        String::from_utf8_lossy(&none[0]).trim(),
        none[1].len()
    );
    Ok(())
}

#[test]
#[ignore = "opens a window"]
fn a_held_script_in_a_window_draws_the_picture_it_draws_with_none() {
    for game in ["drift", "lantern-field"] {
        same_picture(game, None).unwrap();
    }
}

#[cfg(debug_assertions)]
fn refused(check: Check, why: &str) {
    let error = check.expect_err("the seeded failure was not refused");
    assert!(error.contains(why), "refused for another reason: {error}");
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "opens a window"]
fn seeded_a_window_run_drawn_at_the_wall_clocks_phase_is_refused() {
    refused(same_picture("drift", Some("WallPhase")), "differ");
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "opens a window"]
fn seeded_a_blit_that_transposes_the_picture_is_refused() {
    refused(
        same_picture("drift", Some("BlitTransposed")),
        "the window's texture is not the picture",
    );
}

/// On the Metal executor's screen, from Drift's bundle and with no shader
/// source compiled: the window's run draws what the run with none draws, and
/// that is what the reference draws. Then through the host's default entry,
/// which holds both screens and chooses once its window is open: with Wharf's
/// bundle beside it, it says first that it runs on the Metal screen, in a
/// window and with none, and draws there what Wharf draws on the reference.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "opens a window"]
fn metal_a_held_script_in_a_window_draws_the_picture_it_draws_with_none_and_the_reference() {
    // Before a window opens: a session off the console or a sleeping display
    // shows nothing, and the row reads this exit as not run here.
    let session = exact_gpu_metal::Session::now().expect("the session is read");
    if let Some(why) = session.unseen() {
        println!("NOT RUN here: {why}; fix: run in the console session with its display awake");
        std::process::exit(77);
    }
    let drift = bundle::bundle(&drift(Default::default()), drift_producers, 60, "drift");
    bundle::beside_examples("drift", &drift);
    same_picture("drift-metal", None).unwrap();
    let (metal, reference) = (
        held_run("drift-metal", true, None).unwrap(),
        held_run("drift", false, None).unwrap(),
    );
    for (at, what) in ["hashes", "screenshots"].into_iter().enumerate() {
        assert!(
            metal[at] == reference[at],
            "the {what} on Metal and on the reference differ"
        );
    }
    // A frame's digest covers its commands, and the first creates the game's
    // modules: by key on Metal, from text on the reference. Every later frame,
    // and every colour counted, is the same.
    let report = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
    let (metal, reference) = (report(&metal[2]), report(&reference[2]));
    let digests = |r: &str| -> Vec<String> {
        r.split("\"digest\":\"")
            .skip(2)
            .map(|d| d[..16].to_string())
            .collect()
    };
    let colours = |r: &str| r.split_once("\"colours\"").map(|c| c.1.to_string());
    assert!(digests(&metal).len() >= 3 && digests(&metal) == digests(&reference));
    let first = |r: &str| r.split("\"digest\":\"").nth(1).map(|d| d[..16].to_string());
    assert!(
        first(&metal).is_some() && first(&metal) != first(&reference),
        "the default entry's first frame is the reference's: it made its modules from text"
    );
    assert!(colours(&metal).is_some() && colours(&metal) == colours(&reference));
    let start = exact_game_native::Start::new(exact_game_wharf::IDENTITY, Default::default());
    let start = start.seed(1).producers(exact_game_wharf::producers);
    let options = exact_game_native::Options::<exact_game_wharf::WharfGame> {
        title: "Wharf",
        start,
        bindings: None,
        size: [960.0, 540.0],
    };
    let wharf = bundle::bundle(&options, exact_game_wharf::producers, 60, "wharf");
    bundle::beside_examples("wharf", &wharf);
    same_picture(DEFAULT_ENTRY, None).unwrap();
    let (chosen, reference) = (
        held_run(DEFAULT_ENTRY, true, None).unwrap(),
        held_run("wharf", false, None).unwrap(),
    );
    for (at, what) in ["hashes", "screenshots"].into_iter().enumerate() {
        assert!(
            chosen[at] == reference[at],
            "the {what} through the default entry and on the reference differ"
        );
    }
}
