use super::*;
use std::cmp::Reverse;

#[test]
fn landing_reports_the_largest_wall_costs_and_the_whole() {
    let fixture = LandingFixture::with_inputs(
        &row("cargo test -p app --lib app_is_ready -- --exact"),
        |fixture| {
            fixture.write("Cargo.toml", "[workspace]\nmembers = ['app']\nresolver = '2'\n");
            fixture.write(
                "app/Cargo.toml",
                "[package]\nname = 'app'\nversion = '0.1.0'\nedition = '2021'\n",
            );
            fixture.write(
                "Cargo.lock",
                FIXTURE_LOCK.split_once("\n[[package]]\nname = \"fixture-loop\"").unwrap().0,
            );
            fixture.write(
                "app/build.rs",
                "fn main() {\n    std::thread::sleep(std::time::Duration::from_millis(700));\n}\n",
            );
            for (name, delay) in [("slow", 400), ("medium", 180), ("small", 20)] {
                let path = format!("app/timing/{name}.test.mjs");
                fixture.write(
                    &path,
                    &format!("import {{ test }} from 'bun:test';\ntest('waits', async () => {{ await Bun.sleep({delay}); }});\n"),
                );
                fixture.write(
                    &format!("loop/tables/units/{name}-check.toml"),
                    &row(&format!("bun test {path}")),
                );
            }
        },
    );
    let land = |value| {
        fixture.write(
            "app/src/lib.rs",
            &format!("pub fn value() -> u8 {{ {value} }}\n\n#[test]\nfn app_is_ready() {{\n    assert!(value() >= 2);\n}}\n"),
        );
        fixture.commit(fixture.root());
        if value == 3 {
            assert_eq!(fixture.qualify()["cost"]["units_run"], 4);
        }
        let output = fixture.output(
            &fixture.submit_root(),
            &["queue", "submit", "lane/fixture", "--message", "The input holds."],
            |_| {},
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        let landed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{stderr}\n{landed}");
        assert_eq!(git(fixture.root(), &["rev-parse", "main"]), landed["landed"]);
        eprint!("{stderr}");
        (stderr, landed)
    };
    let (cold, landed) = land(2);
    assert_eq!(landed["cost"]["units_run"], 4);
    for time in landed["gate"]["unit_times"].as_array().unwrap() {
        assert!(time["estimated_waiting_ms"].is_u64(), "{time}");
        assert!(time.get("waiting_ms").is_none(), "{time}");
        assert!(time["prerequisite_steps_ms"].is_u64(), "{time}");
        assert!(time.get("prerequisite_build_ms").is_none(), "{time}");
    }
    git(fixture.root(), &["reset", "--soft", "main"]);
    let (warm, reused) = land(3);
    assert_eq!(reused["cost"]["units_run"], 0);
    assert_eq!(reused["cost"]["units_reused"], 4);
    assert_eq!(check(&cold, &landed), Ok(()));
    let lines: Vec<_> = cold.lines().collect();
    let mut reordered = lines.clone();
    reordered.swap(1, 2);
    assert_eq!(check(&reordered.join("\n"), &landed), Err("largest unit order"));
    for (index, label, reason) in [
        (1, "prerequisite steps ", "prerequisite attribution"),
        (1, "estimated waiting ", "waiting attribution"),
        (0, "gate and integration ", "whole wall time"),
        (0, "push ", "ref-update wall time"),
    ] {
        let (prefix, after) = lines[index].split_once(label).unwrap();
        assert!(!after.contains(label));
        let (value, suffix) = after.split_once(" ms").unwrap();
        let wrong = value.parse::<u64>().unwrap() + 1;
        let changed = format!("{prefix}{label}{wrong} ms{suffix}");
        let mut seeded = lines.clone();
        seeded[index] = &changed;
        assert_eq!(check(&seeded.join("\n"), &landed), Err(reason));
    }
    let (summary, phases) = cold.split_once(" (gate and integration ").unwrap();
    let seeded = format!("{summary} (queue wait 0 ms, gate and integration {phases}");
    assert_eq!(check(&seeded, &landed), Err("landing phases"));
    assert_eq!(check(&warm, &reused), Ok(()));
    let seeded = format!("{warm}{}\n", lines[1]);
    assert_eq!(check(&seeded, &reused), Err("number of timing lines"));
}

fn row(check: &str) -> String {
    format!(
        "check = {check:?}\npackage = 'app'\npaths = ['.']\ngate = true\nbudget_ms = 100\nmeasured_ms = 50\n"
    )
}

fn ms(text: &str, label: &str) -> Option<u64> {
    text.split_once(label)?.1.split_once(" ms")?.0.parse().ok()
}

fn unit_wall_ms(time: &serde_json::Value) -> u64 {
    let build = time["build_seconds"].as_f64().unwrap();
    let test = time["test_seconds"].as_f64().unwrap();
    ((build + test) * 1000.0).round() as u64
}

fn check(stderr: &str, landed: &serde_json::Value) -> Result<(), &'static str> {
    let mut lines = stderr.lines();
    let whole = lines.next().ok_or("missing landing line")?;
    let total = ms(whole, "landed: ").ok_or("missing landing total")?;
    let (integration, push) = whole
        .split_once(" (gate and integration ")
        .and_then(|(_, phases)| phases.strip_suffix(" ms)")?.split_once(" ms, push "))
        .ok_or("landing phases")?;
    let integration: u64 = integration.parse().map_err(|_| "integration wall time")?;
    let push: u64 = push.parse().map_err(|_| "push wall time")?;
    let ref_update = landed["phase_seconds"]["ref_update"].as_f64().ok_or("ref-update phase")?;
    if push != (ref_update * 1000.0) as u64 {
        return Err("ref-update wall time");
    }
    if total != integration + push || landed["wall_ms"] != total {
        return Err("whole wall time");
    }
    let details: Vec<_> = lines.collect();
    let mut expected: Vec<_> = landed["gate"]["unit_times"].as_array().unwrap().iter().collect();
    expected.sort_by_key(|time| (Reverse(unit_wall_ms(time)), time["unit"].as_str().unwrap()));
    expected.truncate(3);
    if details.len() != expected.len() {
        return Err("number of timing lines");
    }
    for (line, time) in details.into_iter().zip(expected) {
        let (unit, timing) = line.trim_start().split_once(": ").ok_or("unit timing syntax")?;
        if time["unit"] != unit {
            return Err("largest unit order");
        }
        let (wall_floor, waiting_floor) = match unit {
            "app-check" => (700, 0),
            "slow-check" => (400, 375),
            "medium-check" => (180, 155),
            "small-check" => (20, 0),
            _ => return Err("unknown timing unit"),
        };
        let elapsed = ms(timing, "").ok_or("unit total")?;
        let prerequisite =
            ms(timing, ", of which prerequisite steps ").ok_or("prerequisite attribution")?;
        let waiting = ms(timing, "; estimated waiting ").ok_or("waiting attribution")?;
        if elapsed != unit_wall_ms(time) || elapsed > total || elapsed < wall_floor {
            return Err("unit wall time");
        }
        if time["prerequisite_steps_ms"] != prerequisite
            || prerequisite > elapsed
            || (unit == "app-check" && prerequisite < wall_floor)
            || (unit != "app-check" && prerequisite != 0)
        {
            return Err("prerequisite attribution");
        }
        if time["estimated_waiting_ms"] != waiting || waiting > elapsed || waiting < waiting_floor {
            return Err("waiting attribution");
        }
    }
    Ok(())
}
