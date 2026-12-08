//! Integration tests for `exact-game-native`'s dev-only `O14` stdio reload adapter
//! (`LLP 1183.009` O8–O15; `LLP 1229` D4 Slice 3 & D5).

use exact_game_native::Command;

#[cfg(not(debug_assertions))]
#[test]
fn reload_stdio_flag_is_absent_in_release_builds() {
    let err = Command::parse(["--reload-stdio".to_string()]).unwrap_err();
    assert!(
        err.contains("--reload-stdio is not an option"),
        "release builds must refuse --reload-stdio, got: {err}"
    );
}

#[cfg(debug_assertions)]
mod dev_reload_stdio {
    use super::*;
    use exact_game_core::Identity;
    use exact_game_drift::{Args, Drift, SEED};
    use exact_game_native::reload::run_stdio_io;
    use exact_game_native::{Options, Start};
    use std::io::Cursor;

    const ID_A: Identity = Identity {
        logic: 0x1229_aaaa,
        content: 0,
    };
    const ID_B: Identity = Identity {
        logic: 0x1229_bbbb,
        content: 0,
    };

    fn make_options(identity: Identity) -> Options<Drift> {
        Options {
            title: "Drift Reload Test",
            start: Start::new(identity, Args::default()).seed(SEED),
            bindings: None,
            size: [320.0, 200.0],
        }
    }

    fn run_lines(options: &Options<Drift>, input: &str) -> Vec<String> {
        let mut out = Vec::new();
        let cmd = Command::parse(["--reload-stdio".to_string()]).unwrap();
        assert!(cmd.reload_stdio);
        run_stdio_io(
            options,
            &cmd,
            |_pixels| Err("no gpu needed for headless test".into()),
            Cursor::new(input.as_bytes()),
            &mut out,
        )
        .unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(ToString::to_string)
            .collect()
    }

    fn extract(line: &str, key: &str) -> String {
        let needle = format!("\"{key}\":\"");
        let start = line.find(&needle).unwrap() + needle.len();
        let end = line[start..].find('"').unwrap() + start;
        line[start..end].to_string()
    }

    #[test]
    fn full_o14_transaction_carries_world_and_matches_uninterrupted_run() {
        let opts = make_options(ID_A);

        // Old instance: warm -> start -> input(left) -> step(3) -> hold -> carry -> end.
        let old_script = concat!(
            "{\"op\":\"warm\",\"surface\":false}\n",
            "{\"op\":\"start\"}\n",
            "{\"op\":\"input\",\"action\":\"left\",\"pressed\":true}\n",
            "{\"op\":\"step\",\"ticks\":3}\n",
            "{\"op\":\"hold\"}\n",
            "{\"op\":\"carry\"}\n",
            "{\"op\":\"step\",\"ticks\":1}\n", // must be refused while held
            "{\"op\":\"resume\"}\n",
            "{\"op\":\"step\",\"ticks\":4}\n",
            "{\"op\":\"end\"}\n",
        );
        let old_lines = run_lines(&opts, old_script);
        assert!(old_lines[0].contains("\"ok\":true,\"op\":\"warm\""));
        assert!(old_lines[1].contains("\"ok\":true,\"op\":\"start\""));
        assert!(old_lines[4].contains("\"ok\":true,\"op\":\"hold\""));
        assert!(old_lines[5].contains("\"ok\":true,\"op\":\"carry\""));
        assert!(old_lines[6].contains("\"ok\":false"));
        assert!(old_lines[7].contains("\"ok\":true,\"op\":\"resume\""));
        let expected_final_hash = extract(&old_lines[8], "hash");
        let hold_hash = extract(&old_lines[5], "hash");
        let save_hex = extract(&old_lines[5], "save_hex");
        let held_str = extract(&old_lines[5], "held");
        assert_eq!(held_str, "0:left");

        // Candidate instance: warm -> adopt(continued, keeping 0:left) -> forked -> draw -> show -> step(4) -> end.
        let cand_script = format!(
            "{{\"op\":\"warm\",\"surface\":false}}\n\
             {{\"op\":\"adopt\",\"save_hex\":\"{save_hex}\",\"allow_restart\":true,\"held\":\"0:left\"}}\n\
             {{\"op\":\"step\",\"ticks\":1}}\n\
             {{\"op\":\"forked\"}}\n\
             {{\"op\":\"draw\"}}\n\
             {{\"op\":\"show\"}}\n\
             {{\"op\":\"step\",\"ticks\":4}}\n\
             {{\"op\":\"end\"}}\n"
        );
        let cand_lines = run_lines(&opts, &cand_script);
        assert!(cand_lines[1].contains("\"outcome\":\"continued\""));
        assert_eq!(extract(&cand_lines[1], "hash"), hold_hash);
        // Step while staged must be refused!
        assert!(cand_lines[2].contains("\"ok\":false"));
        // Lazy forked save succeeds!
        assert!(cand_lines[3].contains("\"ok\":true,\"op\":\"forked\""));
        assert!(!extract(&cand_lines[3], "save_hex").is_empty());
        assert!(cand_lines[4].contains("\"ok\":true,\"op\":\"draw\""));
        assert!(cand_lines[5].contains("\"ok\":true,\"op\":\"show\""));
        assert_eq!(extract(&cand_lines[6], "hash"), expected_final_hash);
    }

    #[test]
    fn incompatible_identity_restarts_or_refuses_cleanly() {
        let opts_a = make_options(ID_A);
        let opts_b = make_options(ID_B);

        let lines_a = run_lines(
            &opts_a,
            "{\"op\":\"warm\",\"surface\":false}\n{\"op\":\"start\"}\n{\"op\":\"step\",\"ticks\":2}\n{\"op\":\"carry\"}\n{\"op\":\"end\"}\n",
        );
        let save_hex = extract(&lines_a[3], "save_hex");

        // allow_restart = false -> refused cleanly.
        let refused = run_lines(
            &opts_b,
            &format!("{{\"op\":\"adopt\",\"save_hex\":\"{save_hex}\",\"allow_restart\":false}}\n{{\"op\":\"end\"}}\n"),
        );
        assert!(refused[0].contains("\"ok\":false"));

        // allow_restart = true -> restarted at tick 0 with refusal reason.
        let restarted = run_lines(
            &opts_b,
            &format!("{{\"op\":\"adopt\",\"save_hex\":\"{save_hex}\",\"allow_restart\":true}}\n{{\"op\":\"show\"}}\n{{\"op\":\"end\"}}\n"),
        );
        assert!(restarted[0].contains("\"outcome\":\"restarted\""));
        assert!(restarted[0].contains("\"tick\":0"));
        assert!(restarted[1].contains("\"ok\":true,\"op\":\"show\""));
    }
}
