//! Plant Life on exact3: Direct Metal 3D garden + reusable native Exact Contract UI
//! (`exact-game-ui`) with live `.contract` hot-reload.

mod showcase;

use std::path::{Path, PathBuf};

const EMBEDDED_CONTRACT: &str = include_str!("../app.contract");

fn resolve_contract_path(args: &[String]) -> Option<PathBuf> {
    if let Some(pos) = args.iter().position(|a| a == "--watch") {
        if let Some(path) = args.get(pos + 1) {
            return Some(PathBuf::from(path));
        }
    }
    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("app.contract")))
    {
        if beside.exists() {
            return Some(beside);
        }
    }
    let dev_path = Path::new("apps/plant-life/app.contract");
    if dev_path.exists() {
        return Some(dev_path.to_path_buf());
    }
    None
}

fn load_contract_source(watch_path: Option<&Path>) -> String {
    if let Some(path) = watch_path {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
    }
    EMBEDDED_CONTRACT.to_string()
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let watch_path = resolve_contract_path(&args);
    let source = load_contract_source(watch_path.as_deref());

    if args.len() >= 3 && args[1] == "--demo-reel" {
        return match showcase::run_demo_reel(&source, Path::new(&args[2])) {
            Ok(report) => {
                println!("demo reel complete: {report:?}");
                std::process::ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("demo reel failed: {err}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if args.len() >= 3 && args[1] == "--save-moment" {
        return match showcase::save_plant_life_moment(Path::new(&args[2])) {
            Ok((tick, hash, bytes)) => {
                println!(
                    "saved playable moment: tick={} hash={hash:#018x} bytes={bytes}",
                    tick.0
                );
                std::process::ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("save-moment failed: {err}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if args.len() >= 3 && args[1] == "--load-moment" {
        return match showcase::load_plant_life_moment(Path::new(&args[2])) {
            Ok((tick, hash, _)) => {
                println!("loaded playable moment: tick={} hash={hash:#018x}", tick.0);
                std::process::ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("load-moment failed: {err}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if args.len() >= 2 && args[1] == "--check-hud" {
        return match showcase::check_plant_life_hud(&source) {
            Ok((missing, issues)) => {
                println!("hud check: missing_keys={missing} matrix_issues={issues}");
                if missing == 0 {
                    std::process::ExitCode::SUCCESS
                } else {
                    std::process::ExitCode::FAILURE
                }
            }
            Err(err) => {
                eprintln!("hud check failed: {err}");
                std::process::ExitCode::FAILURE
            }
        };
    }

    #[cfg(all(target_os = "macos", feature = "dev-preview"))]
    {
        use exact_game_plant_life::contract_hud::{hud_json_from_sim, ContractWindowed, SAY};
        use exact_game_ui::AppKitContractOverlay;

        if args.len() >= 3 && args[1] == "--audit-hud-png" {
            let mut sim = match exact_game_core::Sim::new::<ContractWindowed>(
                exact_game_plant_life::Args::default(),
                exact_game_plant_life::SEED,
                exact_game_plant_life::IDENTITY,
            ) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("sim boot failed: {err:?}");
                    return std::process::ExitCode::FAILURE;
                }
            };
            sim.step(1);
            let json = hud_json_from_sim(&sim, "Planted Carrot — click Shop to buy more seeds");
            let overlay = match AppKitContractOverlay::new("world", SAY, &source) {
                Ok(o) => o,
                Err(err) => {
                    eprintln!("failed to boot Contract UI: {err}");
                    return std::process::ExitCode::FAILURE;
                }
            };
            let states = [
                ("hud-default", None),
                ("hud-shop", Some("tab-shop")),
                ("hud-bag", Some("tab-bag")),
                ("hud-market", Some("tab-market")),
                ("hud-garden", Some("tab-garden")),
            ];
            match overlay.audit_hud_pngs(
                &json,
                [1200.0, 760.0],
                [0.36, 0.56, 0.34, 1.0],
                &states,
                Path::new(&args[2]),
            ) {
                Ok(reports) => {
                    if reports.iter().any(|r| r.truncated_labels > 0) {
                        return std::process::ExitCode::FAILURE;
                    }
                    return std::process::ExitCode::SUCCESS;
                }
                Err(err) => {
                    eprintln!("audit failed: {err}");
                    return std::process::ExitCode::FAILURE;
                }
            }
        }

        let mut overlay = match AppKitContractOverlay::new("world", SAY, &source) {
            Ok(o) => o,
            Err(err) => {
                eprintln!("failed to boot Plant Life Contract UI: {err}");
                return std::process::ExitCode::FAILURE;
            }
        };
        if let Some(path) = watch_path {
            overlay = overlay.with_hot_reload(path);
        }
        return match exact_game_plant_life::contract_hud::contract_window() {
            Ok(options) => exact_game_native::metal::run_with_overlay(options, Box::new(overlay)),
            Err(refused) => {
                eprintln!("{refused}");
                std::process::ExitCode::FAILURE
            }
        };
    }

    #[cfg(not(all(target_os = "macos", feature = "dev-preview")))]
    {
        eprintln!("plant-life-contract desktop preview requires macOS with `--features dev-preview` (use --check-hud, --demo-reel, --save-moment, or --load-moment headlessly)");
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::EMBEDDED_CONTRACT;
    use exact_game_core::{data, Inbound, InputEvent, InputKind, Player, Sim};
    use exact_game_plant_life::contract_hud::{hud_json_from_sim, ContractWindowed, SAY};
    use exact_game_plant_life::{Args, IDENTITY, SEED};
    use exact_game_ui::{ContractSession, MonospaceMeasurer, PaintKind, PaintNode};

    fn find_by_test_id<'a>(nodes: &'a [PaintNode], id: &str) -> &'a PaintNode {
        nodes
            .iter()
            .find(|n| n.test_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("missing testId={id}"))
    }

    #[test]
    fn full_round_trip_contract_ui_drives_plant_life_simulation() {
        let mut sim = Sim::new::<ContractWindowed>(Args::default(), SEED, IDENTITY)
            .expect("plant-life sim boots");
        sim.step(1);

        let mut ui = ContractSession::boot(
            "world",
            EMBEDDED_CONTRACT,
            Box::new(MonospaceMeasurer::default()),
            [1200.0, 760.0],
        )
        .expect("app.contract compiles, bakes, and boots");

        let json = hud_json_from_sim(&sim, "");
        assert!(ui.set_world_record(&json).unwrap());

        let nodes = ui.layout().unwrap();
        assert_eq!(
            find_by_test_id(&nodes, "coins").text.as_deref(),
            Some("20c")
        );

        // Open Shop drawer and verify non-overlap, SF Symbol, ScrollView, and TextInput Search.
        let shop_tab = find_by_test_id(&nodes, "tab-shop").id;
        assert!(ui.press(shop_tab).unwrap().is_empty());
        let nodes = ui.layout().unwrap();
        let shop_panel = find_by_test_id(&nodes, "panel-shop");
        let panel_tabs = find_by_test_id(&nodes, "panel-tabs");
        assert!(shop_panel.frame[1] + shop_panel.frame[3] <= panel_tabs.frame[1] - 6.0);

        let coin_icon = find_by_test_id(&nodes, "icon-coins");
        assert_eq!(coin_icon.kind, PaintKind::Image);
        assert_eq!(
            coin_icon.image_source.as_deref(),
            Some("symbol:sf/dollarsign.circle.fill")
        );

        let shop_scroll = find_by_test_id(&nodes, "shop-scroll");
        assert_eq!(shop_scroll.kind, PaintKind::ScrollView);
        assert!(shop_scroll.content_size[1] > shop_scroll.frame[3]);

        // Buy Carrot (kind 0) -> postMessage("buy 0", "world") -> coins 20c -> 10c.
        let buy_carrot = find_by_test_id(&nodes, "buy-0").id;
        let posts = ui.press(buy_carrot).unwrap();
        assert_eq!(posts, vec!["buy 0"]);
        for cmd in posts {
            sim.input(InputEvent {
                at: sim.tick(),
                player: Player(0),
                kind: InputKind::Message(Inbound {
                    topic: SAY.into(),
                    payload: data::encode(&cmd),
                }),
            })
            .unwrap();
        }
        sim.step(1);
        let json2 = hud_json_from_sim(&sim, "Bought Carrot seed (-10c)");
        assert!(ui.set_world_record(&json2).unwrap());
        let nodes = ui.layout().unwrap();
        assert_eq!(
            find_by_test_id(&nodes, "coins").text.as_deref(),
            Some("10c")
        );

        // Live Shop Search filtering ("apple") and Clear button.
        let search_id = find_by_test_id(&nodes, "shop-search").id;
        assert!(ui.input_text(search_id, "apple".into()).unwrap().is_empty());
        let filtered = ui.layout().unwrap();
        assert!(filtered
            .iter()
            .any(|n| n.test_id.as_deref() == Some("buy-7")));
        assert!(filtered
            .iter()
            .all(|n| n.test_id.as_deref() != Some("buy-0")));
        let clear_id = find_by_test_id(&filtered, "shop-search-clear").id;
        assert!(ui.press(clear_id).unwrap().is_empty());
        let restored = ui.layout().unwrap();
        assert!(restored
            .iter()
            .any(|n| n.test_id.as_deref() == Some("buy-0")));

        // Verify hot-reload preserves the live Plant Life record without restarting Sim!
        ui.reload(EMBEDDED_CONTRACT, Box::new(MonospaceMeasurer::default()))
            .unwrap();
        let reloaded = ui.layout().unwrap();
        assert_eq!(
            find_by_test_id(&reloaded, "coins").text.as_deref(),
            Some("10c")
        );
    }

    #[test]
    fn demo_reel_wires_all_engine_primitives_end_to_end() {
        let dir = std::env::temp_dir().join(format!("exact3-demo-reel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let report = super::showcase::run_demo_reel(EMBEDDED_CONTRACT, &dir)
            .expect("demo reel succeeds end to end");
        assert!(report.moment_hash_matched);
        assert!(report.moment_png_bytes > 1000);
        assert_eq!(report.foresight_branches, 4);
        assert!(report.foresight_parallel_matched);
        assert!(report.retroactive_diverged_at.is_some());
        assert!(report.butterfly_entities_diverged > 0);
        assert!(report.forward_wav_bytes > 44);
        assert_eq!(report.forward_wav_bytes, report.reverse_wav_bytes);
        assert!(report.audio_peak > 0.05 && !report.audio_clipped);
        assert_eq!(report.hitstop_frames_frozen, 4);
        assert!(report.carry_rewind_hash_matched);
        assert_eq!(report.anchor_contract_commits, 0);
        assert_eq!(report.hud_missing_keys, 0);
        assert_eq!(report.autosave_commits, 4);
        assert!(report.autosave_exact_parity);
        assert!(report.copy_audit_columns > 0);
        assert!(dir.join("plant-life-moment.png").exists());
        assert!(dir.join("cairn-impacts.wav").exists());
        assert!(dir.join("cairn-reverse.wav").exists());
        assert!(dir.join("demo-reel-report.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
