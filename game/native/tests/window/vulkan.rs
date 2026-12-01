//! The Vulkan entry through its game binary, window manager protocol and swapchain.
use super::common::*;
use exact_game_core::InputKind;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

#[path = "../../../fixtures/wharf/tests/hashes/mod.rs"]
mod hashes;

fn display(test: &str) -> bool {
    if std::env::var_os("DISPLAY").is_some_and(|s| !s.is_empty()) {
        true
    } else {
        // The reason must also be visible when libtest captures passing tests.
        use std::io::Write;
        writeln!(std::io::stderr().lock(), "SKIP {test}: DISPLAY is unset").unwrap();
        false
    }
}

fn product() -> PathBuf {
    let binary = scratch("wharf-vulkan");
    std::fs::copy(example("wharf-vulkan"), &binary).unwrap();
    let bytes = super::wharf::bake(binary.parent().unwrap());
    std::fs::write(binary.with_file_name("wharf.shaders"), bytes).unwrap();
    binary
}

fn script(ticks: u64) -> String {
    let mut script = String::new();
    for tick in 0..ticks {
        for event in hashes::inputs(tick) {
            let (action, state) = match &event.kind {
                InputKind::Pressed(a) => (a.as_str(), "down"),
                InputKind::Released(a) => (a.as_str(), "up"),
                other => panic!("unexpected Wharf input {other:?}"),
            };
            let key = match action {
                "drop" => "Space",
                "right" => "ArrowRight",
                "left" => "ArrowLeft",
                other => panic!("unbound action {other}"),
            };
            writeln!(script, "{tick} key {key} {state}").unwrap();
        }
    }
    script
}

fn success(out: &Output, first: Option<&str>) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    if let Some(first) = first {
        assert!(err.lines().next().unwrap_or("").starts_with(first), "{err}");
    }
}

fn held(
    binary: &Path,
    window: bool,
    ticks: u64,
    script: &str,
    first: Option<&str>,
) -> (String, Vec<u8>) {
    let input = scratch("script");
    let png = input.with_file_name("frame.png");
    std::fs::write(&input, script).unwrap();
    let mut run = Command::new(binary);
    run.env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET");
    run.args(["--held", "--ticks", &ticks.to_string(), "--hash", "--input"])
        .arg(input);
    run.arg("--screenshot").arg(&png);
    if window {
        run.arg("--window");
    }
    let out = run.output().unwrap();
    success(&out, first);
    let png = std::fs::read(png).expect("held screenshot");
    assert!(png.starts_with(b"\x89PNG"));
    (
        String::from_utf8(out.stdout).unwrap().trim().to_owned(),
        png,
    )
}

#[test]
#[ignore = "opens an X window when DISPLAY is set"]
fn vulkan_held_window_exits_with_the_scripted_world_hash() {
    if !display("vulkan_held_window_exits_with_the_scripted_world_hash") {
        return;
    }
    let (hash, _) = held(&product(), true, 900, &script(900), None);
    assert_eq!(hash, "bf30b3792595af52");
}

#[test]
#[ignore = "opens an X window when DISPLAY is set"]
fn vulkan_window_pictures_at_three_ticks() {
    if !display("vulkan_window_pictures_at_three_ticks") {
        return;
    }
    let binary = product();
    for tick in [60, 450, 900] {
        let script = script(tick);
        let reference = held(
            &example("wharf"),
            false,
            tick,
            &script,
            Some("the game gave no shader bundle"),
        );
        let offscreen = held(&binary, false, tick, &script, None);
        let shown = held(&binary, true, tick, &script, None);
        let pin = hashes::straight(Default::default(), tick, None)
            .pop()
            .unwrap();
        assert_eq!(shown.0, format!("{pin:016x}"), "tick {tick}");
        if tick == 900 {
            assert_eq!(pin, 0xbf30_b379_2595_af52);
        }
        assert!(
            reference == shown && offscreen == shown,
            "Wharf at tick {tick}"
        );
    }
}

#[test]
#[ignore = "opens an X window when DISPLAY is set"]
fn vulkan_held_resize_reads_the_resized_window_image() {
    if !display("vulkan_held_resize_reads_the_resized_window_image") {
        return;
    }
    let binary = product();
    let reference = held(
        &example("wharf"),
        false,
        60,
        super::SCRIPT,
        Some("the game gave no shader bundle"),
    );
    let shown = held(&binary, true, 60, super::SCRIPT, None);
    assert_eq!(
        &shown.1[16..24],
        &[0, 0, 3, 32, 0, 0, 2, 88],
        "800 by 600 pixels"
    );
    assert!(
        reference == shown,
        "resized window's picture or hash differs"
    );
}

#[test]
#[ignore = "opens an X window when DISPLAY is set"]
fn vulkan_live_window_closes_on_its_window_manager_message() {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask};
    if !display("vulkan_live_window_closes_on_its_window_manager_message") {
        return;
    }
    let binary = product();
    let (x, screen) = x11rb::connect(None).unwrap();
    let atom = |name| x.intern_atom(false, name).unwrap().reply().unwrap().atom;
    let (pid, protocols, delete) = (
        atom(b"_NET_WM_PID"),
        atom(b"WM_PROTOCOLS"),
        atom(b"WM_DELETE_WINDOW"),
    );
    let mut game = Command::new(binary)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .args(["--seconds", "30"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let root = x.setup().roots[screen].root;
    let mut sent = false;
    while Instant::now() < deadline {
        if game.try_wait().unwrap().is_some() {
            break;
        }
        let mut windows = vec![root];
        while let Some(w) = windows.pop() {
            if let Ok(property) = x
                .get_property(false, w, pid, AtomEnum::CARDINAL, 0, 1)
                .unwrap()
                .reply()
            {
                if property.value32().and_then(|mut v| v.next()) == Some(game.id()) {
                    // Give the live game time to present before closing it.
                    std::thread::sleep(Duration::from_secs(1));
                    let event = ClientMessageEvent::new(32, w, protocols, [delete, 0, 0, 0, 0]);
                    x.send_event(false, w, EventMask::NO_EVENT, event)
                        .unwrap()
                        .check()
                        .unwrap();
                    x.flush().unwrap();
                    sent = true;
                    break;
                }
            }
            if let Ok(tree) = x.query_tree(w).unwrap().reply() {
                windows.extend(tree.children);
            }
        }
        if sent {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while game.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    if game.try_wait().unwrap().is_none() {
        game.kill().unwrap();
    }
    let out = game.wait_with_output().unwrap();
    success(&out, None);
    let log = String::from_utf8(out.stdout).unwrap();
    let frames = log.lines().find_map(|s| {
        s.strip_prefix("frames ")?
            .split(',')
            .next()?
            .parse::<u64>()
            .ok()
    });
    assert!(
        sent && frames.is_some_and(|n| n > 0) && log.contains(", window"),
        "{log}"
    );
}

#[test]
#[ignore = "requires a Vulkan device"]
fn wharfs_held_input_reaches_the_straight_runs_hash_offscreen() {
    let binary = product();
    let (hash, _) = held(&binary, false, 900, &script(900), None);
    assert_eq!(hash, "bf30b3792595af52");
}
