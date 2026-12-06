use super::tools;
use exact_apple_tool::root;
const INPUT_ROOTS: &[&str] = &[
    "scroll_turn",
    "Interim>::clock",
    "collection_feedback",
    "::advance_steps",
];
const IMAGE_ROOTS: &[&str] = &[
    "exact_scene_images::",
    "exact_images_clock_shown_create",
    "exact_images_clock_shown_take",
    "exact_images_snapshot_source",
];
fn input_roots(symbols: &str) -> Vec<&'static str> {
    INPUT_ROOTS
        .iter()
        .copied()
        .filter(|&root| {
            if root == "scroll_turn" {
                return symbols.lines().any(|symbol| {
                    symbol.contains(root) && routine_path(symbol).ends_with("::scroll_turn")
                });
            }
            symbols.contains(root)
        })
        .collect()
}

fn routine_path(symbol: &str) -> &str {
    // A qualified method starts with its receiver type in angle brackets.
    let mut depth = 0;
    for (offset, byte) in symbol.bytes().enumerate() {
        match byte {
            b'<' if offset == 0 || depth > 0 => depth += 1,
            b'>' if depth > 0 && symbol.as_bytes()[offset - 1] != b'-' => depth -= 1,
            b'<' | b'{' | b'.' if depth == 0 => return symbol[..offset].trim_end_matches("::"),
            _ => {}
        }
    }
    symbol
}

#[test]
fn scroll_root_uses_the_routines_own_path() {
    let direct = "<exact_engine_interim::Interim>::scroll_turn";
    assert_eq!(input_roots(direct), ["scroll_turn"]);
    let iterator = concat!(
        "<core::iter::adapters::map::Map<",
        "core::iter::adapters::filter::Filter<IntoIter, ",
        "<exact_engine_interim::Interim>::turn<",
        "<exact_engine_interim::Interim>::scroll_turn::{closure#0}>::{closure#1}>, ",
        "<exact_engine_interim::Interim>::turn<",
        "<exact_engine_interim::Interim>::scroll_turn::{closure#0}>::{closure#2}> ",
        "as core::iter::traits::iterator::Iterator>::next",
    );
    assert!(input_roots(iterator).is_empty(), "{iterator}");
}

fn input_symbols(names: [&str; 3]) -> [String; 3] {
    let binaries = names.map(|name| {
        tools::peer(
            name,
            &[
                "-p",
                "exact-apple-tool",
                "--release",
                "--examples",
                "--config",
                "toolchain/device/release.toml",
            ],
        )
    });
    let output = std::process::Command::new("nm")
        // GNU nm drops filename prefixes with -j; -A alone keeps them on both hosts.
        .args(["-A", "-C"])
        .args(&binaries)
        .output()
        .expect("read host symbols; run the unit's prepare command");
    assert!(output.status.success(), "nm refused the prepared hosts");
    let symbols = String::from_utf8(output.stdout).unwrap();
    binaries.map(|binary| {
        let prefix = format!("{}:", binary.display());
        let rows: Vec<_> = symbols
            .lines()
            .filter_map(|line| {
                let row = line.strip_prefix(&prefix)?.trim_start();
                let (address, rest) = row.split_once(char::is_whitespace)?;
                let (_, name) = rest.trim_start().split_once(char::is_whitespace)?;
                address
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
                    .then_some(name.trim_start())
            })
            .collect();
        assert!(
            !rows.is_empty(),
            "nm supplied no symbols for {}; retain filename prefixes",
            binary.display()
        );
        rows.join("\n")
    })
}
fn no_inputs(symbols: &str) -> std::result::Result<(), Vec<&'static str>> {
    let mut reached = input_roots(symbols);
    reached.extend(
        IMAGE_ROOTS
            .iter()
            .chain(&["SceneImageView", "ImageLoader"])
            .copied()
            .filter(|r| symbols.contains(r)),
    );
    if reached.is_empty() {
        Ok(())
    } else {
        Err(reached)
    }
}

fn no_reorder_cleanup(symbols: &str) -> Result<(), &str> {
    match symbols.lines().find(|symbol| {
        symbol.contains("::reconcile_active_reorder")
            || symbol.contains("::reconcile_reorder::{closure")
            || routine_path(symbol).ends_with("::reconcile_group")
    }) {
        Some(symbol) => Err(symbol),
        None => Ok(()),
    }
}

fn image_runner_matches(symbols: &str, clock: bool) -> bool {
    let source = if clock {
        "CapturedInputs<true, true>"
    } else {
        "CapturedInputs<false, true>"
    };
    let mut runners = symbols.lines().filter(|symbol| {
        symbol.starts_with("<exact_runner::runner::Runner<")
            && symbol.contains(">>::boot_inner::<")
            && !symbol.contains("{closure")
    });
    runners.next().is_some_and(|runner| runner.contains(source)) && runners.next().is_none()
}

pub fn check() {
    let [core, used, images] = input_symbols(["input-core", "input-used", "image-used"]);
    for seed in [
        "<exact_runner::runner::Runner<Data>>::reconcile_active_reorder",
        "exact_runner::instance::collection::traversal::edit_walk::<(), <exact_runner::runner::Runner<Data>>::reconcile_reorder::{closure#0}>",
    ] {
        assert_eq!(no_reorder_cleanup(seed), Err(seed));
    }
    assert_eq!(
        no_reorder_cleanup(&core),
        Ok(()),
        "Hello links reorder cleanup; select it when a reorder session begins"
    );
    let paid_inputs = input_roots(&images);
    assert!(
        paid_inputs.is_empty(),
        "an image-only plan reaches input roots {paid_inputs:?}; select the input-free image constructor"
    );
    // The real input-enabled constructor is the unconditional-reference seed for this policy.
    assert_eq!(
        input_roots(&used),
        INPUT_ROOTS,
        "the input-enabled seed must be refused naming every input root"
    );
    let missing: Vec<_> = IMAGE_ROOTS
        .iter()
        .filter(|r| !images.contains(**r))
        .collect();
    assert!(
        missing.is_empty(),
        "image host lacks roots {missing:?}; update the named roots"
    );
    let refusal = no_inputs(&images).unwrap_err();
    assert!(
        IMAGE_ROOTS.iter().all(|r| refusal.contains(r)),
        "an unconditional image entry must fail naming every image root: {refusal:?}"
    );
    eprintln!("unconditional image roots refused: {refusal:?}");
    assert!(
        no_inputs(&used).is_err(),
        "the seeded unconditional input entry must be refused"
    );
    assert_eq!(
        no_inputs(&core),
        Ok(()),
        "hello reaches input code; select inputs at construction"
    );
    let out = root().join("target/input-links");
    std::fs::create_dir_all(&out).unwrap();
    let image_plan =
        contract::compile_path(&root().join("apple/tool/tests/ratchet_inputs/images.contract"))
            .unwrap();
    let clock = exact_apple_tool::selection::clock(&image_plan);
    assert!(
        image_runner_matches(&images, clock),
        "the image-only probe must link the runner its fixture selects"
    );
    let seed = images.replace("CapturedInputs<false, true>", "CapturedInputs<true, true>");
    assert!(
        !image_runner_matches(&seed, clock),
        "a clock-enabled archive escaped the image-only probe"
    );
    let image_file = out.join("images.plan");
    std::fs::write(&image_file, image_plan.encode()).unwrap();
    let image_run = std::process::Command::new(tools::peer(
        "image-used",
        &[
            "-p",
            "exact-apple-tool",
            "--release",
            "--examples",
            "--config",
            "toolchain/device/release.toml",
        ],
    ))
    .arg(image_file)
    .output()
    .unwrap();
    assert!(
        image_run.status.success(),
        "{}",
        String::from_utf8_lossy(&image_run.stderr)
    );
    assert!(String::from_utf8_lossy(&image_run.stdout).starts_with("Accepted 1 image rows"));
    for (app, test_id, name, event, expected) in [
        (
            "apps/hello/app.contract",
            "missing",
            "input-core",
            "scroll",
            "AppRefused",
        ),
        (
            "apps/hello/app.contract",
            "missing",
            "input-core",
            "clock",
            "AppRefused",
        ),
        (
            "apps/notes/app.contract",
            "list",
            "input-used",
            "scroll",
            "AppRefused",
        ),
        (
            "apple/tool/tests/ratchet_inputs/scroll.contract",
            "scroll",
            "input-used",
            "scroll",
            "Accepted",
        ),
        (
            "apps/web-fixture/clock/app.contract",
            "count",
            "input-used",
            "clock",
            "Accepted",
        ),
    ] {
        let plan = contract::compile_path(&root().join(app)).unwrap();
        assert_eq!(
            exact_engine_interim::Interim::required_inputs(&plan.encode()).unwrap(),
            app == "apps/web-fixture/clock/app.contract" || app.ends_with("scroll.contract")
        );
        let delivered = out.join(format!("{name}-{event}.plan"));
        std::fs::write(&delivered, plan.encode()).unwrap();
        let run = std::process::Command::new(tools::peer(
            name,
            &[
                "-p",
                "exact-apple-tool",
                "--release",
                "--examples",
                "--config",
                "toolchain/device/release.toml",
            ],
        ))
        .arg(delivered)
        .arg(event)
        .arg(test_id)
        .output()
        .unwrap();
        assert!(
            run.status.success(),
            "{app}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(
            String::from_utf8_lossy(&run.stdout).starts_with(expected),
            "{app}: {:?}",
            run.stdout
        );
    }
}
