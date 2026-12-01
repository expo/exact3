#[path = "linking/origin_set.rs"]
mod origin_set;
#[path = "linking/reply.rs"]
mod reply;
#[path = "linking/request_settlement.rs"]
mod request_settlement;
#[path = "linking/rollback.rs"]
mod rollback;
#[path = "linking/scroll.rs"]
mod scroll;
#[path = "linking/seek.rs"]
mod seek;
#[path = "../../../tools/browser/cargo.rs"]
mod tools;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
fn symbols(path: &Path) -> String {
    symbol_output(Command::new("nm").arg(path))
}

fn demangled_symbols(path: &Path) -> String {
    let mut nm = if std::env::consts::OS == "macos" {
        let mut nm = Command::new("xcrun");
        nm.args(["llvm-nm", "--demangle"]);
        nm
    } else {
        let mut nm = Command::new("nm");
        nm.arg("--demangle=rust");
        nm
    };
    symbol_output(nm.arg(path))
}

fn symbol_output(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
/// What a core construction must not link today.
const ABSENT: &[&str] = &[
    "exact_runner6format",
    "exact_runner8geometry",
    "contract3map",
    "contract5build",
    "contract7compile",
    "compile_path",
    "contract_lower5lower",
    "9SourceMap",
    "contract_syntax5parse",
    "development_sites",
    "read_development_table",
    "unicode_linebreak",
    "MonospaceMeasurer",
    "exact_runner8instance4list",
    // App calls (LLP 1172.005 E20): a plan with no app source links none of them.
    "exact_engine_calls",
    "10AppSources",
    "exact_logic_abi4draw",
    "exact_engine_carrier7drawing",
    "exact_engine_interim7drawing",
    "InputBindings",
    "entry_coverage",
];
const LIFECYCLE: &[&str] = &[
    "post_session_activity",
    "exact_engine_interim9lifecycle",
    "ImageLifecycle",
    "image_has_presented",
];
const BACK_GUARD: &[&str] = &[
    "guard_reader",
    "enabled_back_guard",
    "dispatch_dialog_back",
    "select_back_guards",
    "walk_with_back_guard",
    "next_with_back_guard",
];
const SCROLL_ADMISSION: &[&str] = &[
    "scroll_input",
    "scroll_in_published_projection",
    "select_scroll_admission",
    "mounted_scroll",
    "held_scroller",
];
/// What the copied runner still reaches from every construction. The check requires these to
/// be present, so that the change which removes one fails here and moves it to `ABSENT`.
const AWAITED: &[&str] = &[
    "exact_runner6runner6router",
    "exact_runner8instance10collection",
    "exact_runner6runner8canvas2d",
];
/// A module counts as linked by its code. Drop glue names a type the binary drops (an
/// `Rc<dyn InlineGeometry>` field of a linked value) without linking its module's code.
fn absent(symbols: &str) -> Result<(), Vec<&'static str>> {
    let code = |l: &&str| !l.contains("drop_slow") && !l.contains("drop_in_place");
    let found: Vec<_> = ABSENT
        .iter()
        .chain(SCROLL_ADMISSION)
        .chain(BACK_GUARD)
        .chain(LIFECYCLE)
        .copied()
        .filter(|s| symbols.lines().filter(code).any(|l| l.contains(s)))
        .collect();
    if found.is_empty() {
        Ok(())
    } else {
        Err(found)
    }
}
#[test]
fn drop_glue_is_not_linked_code_and_a_module_function_is() {
    let glue = "t __RNvMs6_NtCs6_5alloc2rcINtB5_2RcDNtNtCs1_12exact_runner8geometry14InlineGeometryEL_E9drop_slowCs4_8contract";
    assert_eq!(absent(glue), Ok(()));
    let code = "t __RNvNtCs1_12exact_runner8geometry7measure";
    assert_eq!(
        absent(&format!("{glue}\n{code}")),
        Err(vec!["exact_runner8geometry"])
    );
}
#[test]
fn the_link_check_refuses_a_selected_guard_reader() {
    let reader = "t __RNvNtC1_20exact_engine_interim19dialog_presentation18enabled_back_guard";
    assert_eq!(absent(reader), Err(vec!["enabled_back_guard"]));
}

fn linked_presence(symbols: &str) -> Vec<&str> {
    symbols
        .lines()
        .filter(|line| {
            line.split_once("exact_runner8presence")
                .is_some_and(|(_, rest)| rest.contains("7Backend"))
                || (line.contains("exact_runner")
                    && (line.contains("pump_presence") || line.contains("presence_let_go")))
                || (line.contains("5btree")
                    && (line.contains("exact_runner8presence5Entry")
                        || line.contains("exact_runner8presence3Job")
                        || line.contains("7modules8presence4Call")))
        })
        .collect()
}

#[test]
fn the_link_check_refuses_presence_code_and_btrees_over_presence_records() {
    for symbol in [
        "t _RNvMs_NtNtC1_12exact_runner8presence7Backend4step",
        "t _RNvMs2_NtCs5g0ZmxbKB4Y_12exact_runner8presenceNtB5_7Backend4step",
        "t _RNvMs_NtNtC1_12exact_runner6runner13pump_presence",
        "t _RNvMs_NtNtC1_12exact_runner6runner15presence_let_go",
        "t _RINvNtNtNtC1_5alloc11collections5btree6searchNtNtCs_12exact_runner8presence5EntryE",
        "t _RINvNtNtNtC1_5alloc11collections5btree6searchNtNtCs_12exact_runner8presence3JobE",
        "t _RINvNtNtNtC1_5alloc11collections5btree6searchNtNtNtNtCs_12exact_runner6runner7modules8presence4CallE",
    ] {
        assert_eq!(linked_presence(symbol), [symbol]);
    }
    assert!(linked_presence("t exact_runner8presence9Occupancy4word").is_empty());
}

const PRESENCE_STATE: &[&str] = &[
    // The store reads the presence policy off each secret.keep declaration at boot.
    "exact_grants::presence::line_presence",
    // The grant reader checks the words of a declared policy.
    "exact_grants::presence::presence_words",
    // The grant reader maps a policy word to the stored policy value.
    "<exact_grants::presence::Policy>::from_word",
    // The grant reader names valid policy words in a refusal.
    "<exact_grants::presence::Policy>::word",
    // The store drops the parsed grant policies with the other store metadata.
    "<alloc::vec::Vec<(alloc::string::String, exact_grants::presence::Presence)> as core::ops::drop::Drop>::drop",
];

fn presence_symbols(symbols: &str) -> Vec<&str> {
    symbols
        .lines()
        .filter_map(|line| {
            let (first, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let rest = rest.trim_start();
            let name = if first.len() == 1 {
                rest
            } else {
                rest.split_once(char::is_whitespace)?.1.trim_start()
            };
            let name = name.rsplit_once("::h").map_or(name, |(base, hash)| {
                if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    base
                } else {
                    name
                }
            });
            ((name.contains("presence") || name.contains("Presence"))
                && !PRESENCE_STATE.contains(&name))
            .then_some(name)
        })
        .collect()
}

#[test]
fn the_core_presence_check_refuses_adapter_methods() {
    let adapter = "<exact_runner::runner::Runner<D> as exact_runner::runner::modules::presence::PresenceHost>::store_check";
    let sample = format!("1234 t {adapter}\n1235 T exact_runner::runner::Runner::slot");
    assert_eq!(presence_symbols(&sample), [adapter]);
}

fn linked_data_call_retirement(symbols: &str) -> Vec<&str> {
    symbols
        .lines()
        .filter(|line| line.contains("::let_go_data_calls"))
        .collect()
}

#[test]
fn the_core_retirement_check_refuses_the_body_and_its_outlined_closures() {
    let body = "t <exact_runner::runner::Runner<D>>::let_go_data_calls";
    let closure = "t <BTreeMap<u64, u64>>::retain<<exact_runner::runner::Runner<D>>::let_go_data_calls::{closure#3}>";
    let symbols = format!("{body}\n{closure}\nt <exact_runner::runner::Runner<D>>::release_idle");
    assert_eq!(linked_data_call_retirement(&symbols), [body, closure]);
}

fn stripped_bytes(binary: &Path, into: &Path) -> u64 {
    std::fs::copy(binary, into).unwrap();
    let mut strip = if cfg!(target_os = "macos") {
        let mut command = Command::new("xcrun");
        command.arg("strip");
        command
    } else {
        Command::new("strip")
    };
    assert!(strip.arg(into).status().unwrap().success());
    std::fs::metadata(into).unwrap().len()
}

fn cargo_at(root: &Path, target: &Path, canvas: bool) -> Command {
    // Generated sources embed their build paths in panic locations.
    let mut flags = format!("--remap-path-prefix={}=/build", target.display());
    if canvas {
        flags.push_str("\x1f--cfg\x1fexact_canvas_draw");
    }
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(root)
        .env("CARGO_TARGET_DIR", target)
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags);
    cargo
}

/// [`cargo_at`] for a native product, as every shipped Apple product is built.
fn cargo_native(root: &Path, target: &Path) -> Command {
    let flags = format!("--remap-path-prefix={}=/build", target.display());
    let mut cargo = cargo_at(root, target, false);
    cargo.env(
        "CARGO_ENCODED_RUSTFLAGS",
        flags + "\x1f--cfg\x1fexact_native",
    );
    cargo
}

#[test]
#[ignore = "builds and measures optimized presence, clock and module products"]
fn presence_links_only_when_a_backend_is_installed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let target = scratch_parent(&root);
    let mut cargo = cargo_at(&root, &target, false);
    cargo.args([
        "build",
        "-p",
        "exact-engine-interim",
        "--release",
        "--config",
        "profile.release.lto=\"fat\"",
        "--config",
        "profile.release.opt-level=\"z\"",
        "--config",
        "profile.release.strip=false",
    ]);
    for package in ["exact-kernel", "exact-runner", "taffy"] {
        cargo.args([
            "--config",
            &format!("profile.release.package.{package}.opt-level=3"),
        ]);
    }
    let plans = [
        (
            "core-host",
            contract::compile_path_mapped(&root.join("apps/hello/app.contract"))
                .unwrap()
                .0,
        ),
        (
            "opaque-core",
            contract::compile(include_str!("fixtures/opaque_core.contract")).unwrap(),
        ),
        (
            "clock-host",
            contract::compile(
                "component App\n  state count = 0\n  action add\n    count = count + 1\n  task tick mount\n    after(10, add)\n  view\n    text `${count}`\n",
            )
            .unwrap(),
        ),
        (
            "presence-host",
            contract::compile(
                "component App\n  state count = 0\n  action add\n    count = count + 1\n  view\n    button \"Add\" press=add testId=\"add\"\n",
            )
            .unwrap(),
        ),
    ];
    for (name, _) in &plans {
        cargo.args(["--example", name]);
    }
    cargo.args(["--example", "held-data-host"]);
    let binaries = tools::artifacts(&mut cargo);
    let output = tempfile::tempdir().unwrap();
    let mut errors = Vec::new();
    for (name, plan) in plans {
        let binary = &binaries[name];
        let delivered = output.path().join(format!("{name}.plan"));
        std::fs::write(&delivered, plan.encode()).unwrap();
        let result = Command::new(binary).arg(delivered).output().unwrap();
        if !result.status.success() {
            errors.push(format!(
                "{name} failed its plan: {}",
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        let stripped = stripped_bytes(binary, &output.path().join(name));
        let text = text_bytes(binary);
        println!("{name}: {stripped} stripped bytes, {text} .text bytes");
        let seen = demangled_symbols(binary);
        if name != "presence-host" {
            let linked = linked_data_call_retirement(&seen);
            if !linked.is_empty() {
                errors.push(format!(
                    "{name} links held data-call retirement: {linked:?}"
                ));
            }
        }
        match name {
            "presence-host" => {
                if !seen.contains("<exact_runner::presence::Backend>::step") {
                    errors.push(format!("{name} did not link the selected backend"));
                }
            }
            "clock-host" => {
                let mangled = symbols(binary);
                let linked = linked_presence(&mangled);
                if !linked.is_empty() {
                    errors.push(format!("{name} links presence backend code: {linked:?}"));
                }
            }
            _ => {
                let linked = presence_symbols(&seen);
                if !linked.is_empty() {
                    errors.push(format!("{name} links presence symbols: {linked:?}"));
                }
            }
        }
    }
    let name = "held-data-host";
    let binary = &binaries[name];
    let result = Command::new(binary).output().unwrap();
    if !result.status.success() {
        errors.push(format!(
            "{name} failed its plan: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    let stripped = stripped_bytes(binary, &output.path().join(name));
    let text = text_bytes(binary);
    println!("{name}: {stripped} stripped bytes, {text} .text bytes");
    if linked_data_call_retirement(&demangled_symbols(binary)).is_empty() {
        errors.push(format!(
            "{name} did not link selected held data-call retirement"
        ));
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The hourly tier refuses a nested build whose output directory is outside the row's own.
fn scratch_parent(root: &Path) -> PathBuf {
    std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET")
        .map_or_else(|| root.join("target"), PathBuf::from)
}

fn archive_main(root: &Path, main: &str) -> tempfile::TempDir {
    let parent = scratch_parent(root);
    std::fs::create_dir_all(&parent).unwrap();
    let control = tempfile::tempdir_in(parent).unwrap();
    let mut archive = Command::new("git")
        .current_dir(root)
        .args(["archive", main])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let unpack = Command::new("tar")
        .args(["-xf", "-"])
        .current_dir(control.path())
        .stdin(archive.stdout.take().unwrap())
        .status()
        .unwrap();
    assert!(
        archive.wait().unwrap().success() && unpack.success(),
        "archive main"
    );
    control
}

fn main_core_bytes(root: &Path, main: &str, build: &Command, output: &Path) -> u64 {
    let control = archive_main(root, main);
    let fixture = Path::new("engine/interim/tests/fixtures/core_host.rs");
    std::fs::copy(root.join(fixture), control.path().join(fixture)).unwrap();
    let target = control.path().join("target");
    let binaries = tools::artifacts(
        cargo_at(control.path(), &target, false)
            .args(build.get_args())
            .args(["--example", "core-host"]),
    );
    stripped_bytes(&binaries["core-host"], &output.join("main-core-host"))
}

#[test]
#[ignore = "builds and measures optimized host binaries"]
fn core_links_ship_no_optional_capability_or_development_symbols_and_all_seed_is_refused() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let main = Command::new("git")
        .current_dir(&root)
        .args(["rev-parse", "--verify", "main"])
        .output()
        .unwrap();
    assert!(main.status.success(), "resolve the main control revision");
    let main = String::from_utf8(main.stdout).unwrap();
    let target = scratch_parent(&root);
    let mut build = cargo_at(&root, &target, false);
    build.args([
        "build",
        "-p",
        "exact-engine-interim",
        "--release",
        "--config",
        "profile.release.lto=\"fat\"",
        "--config",
        "profile.release.opt-level=\"z\"",
        "--config",
        "profile.release.strip=false",
    ]);
    for p in ["exact-kernel", "exact-runner", "taffy"] {
        build.args([
            "--config",
            &format!("profile.release.package.{p}.opt-level=3"),
        ]);
    }
    let example = |name| ["--example", name];
    let mut binaries = tools::artifacts(
        cargo_at(&root, &target, false).args(build.get_args()).args(
            ["core-host", "notes-host", "navigation-host", "kept-host"]
                .map(example)
                .concat(),
        ),
    );
    binaries.extend(tools::artifacts(
        cargo_at(&root, &target, true)
            .args(build.get_args())
            .args(example("all-host")),
    ));
    let args: Vec<_> = build
        .get_args()
        .map(|a| {
            a.to_str()
                .unwrap()
                .replace("exact-engine-interim", "exact-engine-calls")
        })
        .collect();
    binaries.extend(tools::artifacts(
        cargo_at(&root, &target, false).args(args).arg("--examples"),
    ));
    let app = root.join("apps/hello");
    let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
    let output = tempfile::tempdir().unwrap();
    let sites = output.path().join("hello.sites");
    std::fs::write(&sites, map.development_table(&plan.encode(), &app).unwrap()).unwrap();
    let delivered = output.path().join("hello.plan");
    std::fs::write(&delivered, plan.encode()).unwrap();
    let drawing = output.path().join("drawing.plan");
    let plan =
        contract::compile(include_str!("../../api/tests/completions/drawing.contract")).unwrap();
    std::fs::write(&drawing, plan.encode()).unwrap();
    let (mut core, mut refused) = (None, Vec::new());
    for product in rollback::PRODUCTS {
        let name = product.name;
        let binary = binaries.get(name).unwrap_or_else(|| panic!("tool {name} is missing; run cargo build --release -p exact-engine-interim --examples"));
        let opened = match product.plans {
            ["apps/hello", ..] => delivered.clone(),
            [app, ..] => {
                let plan = contract::compile_path(&root.join(app).join("app.contract")).unwrap();
                let opened = output.path().join(format!("{name}.plan"));
                std::fs::write(&opened, plan.encode()).unwrap();
                opened
            }
            [] => panic!("{name} has no plan"),
        };
        assert!(Command::new(binary)
            .arg(&opened)
            .arg(&sites)
            .arg(&drawing)
            .status()
            .unwrap()
            .success());
        // A staged commit is linked by the lists row of the product's registry alone.
        let lists = rollback::has_a_list(&root, product.plans);
        let verdict = rollback::check(name, lists, &demangled_symbols(binary));
        println!("{name}: a list {lists}, the staged commit {verdict:?}");
        if product.seed {
            let seed = verdict.expect_err("the seed keeps a staged symbol and must be refused");
            assert!(seed.contains("abort_document_commit"), "{seed}");
            continue;
        }
        refused.extend(verdict.err());
        let seen = symbols(binary);
        let bytes = std::fs::metadata(binary).unwrap().len();
        println!(
            "{name}: {bytes} unstripped bytes, symbols: {:?}",
            absent(&seen)
        );
        let stripped = output.path().join(format!("{name}-stripped"));
        std::fs::copy(binary, &stripped).unwrap();
        let stripped = stripped_bytes(binary, &stripped);
        println!("{name}: {stripped} stripped bytes");
        if name == "calls-host" {
            assert!(
                seen.contains("exact_engine_calls"),
                "the calls seed links no calls"
            );
        } else if name == "core-host" {
            let reached: Vec<_> = AWAITED.iter().filter(|s| seen.contains(**s)).collect();
            assert_eq!(
                reached.len(),
                AWAITED.len(),
                "an awaited symbol is gone: move it to ABSENT"
            );
            assert_eq!(absent(&seen), Ok(()));
            let presence = linked_presence(&seen);
            assert!(
                presence.is_empty(),
                "core-host links presence: {presence:?}"
            );
            core = Some(stripped);
        } else if name == "all-host" {
            assert!(
                seen.contains("read_development_table"),
                "development seed lost its reader"
            );
            let linked = absent(&seen).unwrap_err();
            for draw in ["exact_logic_abi4draw", "exact_engine_interim7drawing"] {
                assert!(
                    linked.contains(&draw),
                    "the selected draw seed must fail the same check for {draw}: {linked:?}"
                );
            }
        }
    }
    // Built native, a product's host checks each commit's tree, and with no list it still
    // links no staged commit; the seed is refused native too.
    let native = tools::artifacts(
        cargo_native(&root, &target.join("native"))
            .args(build.get_args())
            .args(
                ["core-host", "notes-host", "navigation-host", "kept-host"]
                    .map(example)
                    .concat(),
            ),
    );
    for product in rollback::PRODUCTS {
        let Some(binary) = native.get(product.name) else {
            continue;
        };
        let lists = rollback::has_a_list(&root, product.plans);
        let verdict = rollback::check(product.name, lists, &demangled_symbols(binary));
        println!("{} native: the staged commit {verdict:?}", product.name);
        match product.seed {
            true => assert!(verdict.is_err(), "the native seed must be refused"),
            false => refused.extend(verdict.err().map(|e| format!("native {e}"))),
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
    let main_bytes = main_core_bytes(&root, main.trim(), &build, output.path());
    println!(
        "main {} core-host: {main_bytes} stripped bytes",
        main.trim()
    );
    let core = core.unwrap();
    assert!(
        within_clockless_allowance(main_bytes, core),
        "clockless core host grew from {main_bytes} to {core} bytes, over the 300-byte allowance"
    );
}

fn within_clockless_allowance(control: u64, product: u64) -> bool {
    product.saturating_sub(control) <= 300
}

#[test]
fn clockless_byte_check_allows_shrinkage_and_refuses_growth_over_the_ceiling() {
    assert!(within_clockless_allowance(1000, 999));
    assert!(within_clockless_allowance(1000, 1300));
    assert!(!within_clockless_allowance(1000, 1301));
}

const BINDINGS: &[&str] = &[
    "InputBindings",
    "precedes",
    "entry_coverage",
    "select_input_bindings",
    "refresh_bindings",
    "admission_records_publish",
    "LiveCoverage7covered",
    "LiveCoverage7permits",
];

fn sections(binary: &Path) -> Vec<(String, u64)> {
    let mac = std::env::consts::OS == "macos";
    let mut dump = if mac {
        let mut dump = Command::new("xcrun");
        dump.args(["llvm-objdump", "--macho", "--section-headers"]);
        dump
    } else {
        let mut dump = Command::new("objdump");
        dump.arg("-h");
        dump
    };
    let output = dump.arg(binary).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            fields.next()?.parse::<usize>().ok()?;
            let name = fields.next()?.to_owned();
            Some((name, u64::from_str_radix(fields.next()?, 16).ok()?))
        })
        .collect()
}

fn section_bytes(binary: &Path) -> u64 {
    let total = sections(binary).into_iter().map(|(_, bytes)| bytes).sum();
    assert!(total > 0, "no section sizes for {}", binary.display());
    total
}

fn text_bytes(binary: &Path) -> u64 {
    sections(binary)
        .into_iter()
        .find_map(|(name, bytes)| matches!(name.as_str(), ".text" | "__text").then_some(bytes))
        .expect("the linked program has a text section")
}

#[test]
#[ignore = "builds and measures matched optimized host binaries"]
fn opaque_core_leaves_binding_maintenance_to_the_selected_router() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let main = Command::new("git")
        .current_dir(&root)
        .args(["rev-parse", "--verify", "main"])
        .output()
        .unwrap();
    assert!(main.status.success(), "resolve the main control revision");
    let main = String::from_utf8(main.stdout).unwrap();
    let control = archive_main(&root, main.trim());
    let examples = Path::new("engine/interim/examples");
    for file in ["opaque-core.rs", "opaque-router.rs", "support/mod.rs"] {
        let target = control.path().join(examples).join(file);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(root.join(examples).join(file), target).unwrap();
    }
    let target = scratch_parent(&root);
    let build = |root: &Path, target: &Path| {
        let mut build = cargo_at(root, target, false);
        build.args([
            "build",
            "-p",
            "exact-engine-interim",
            "--release",
            "--config",
            "profile.release.lto=\"fat\"",
            "--config",
            "profile.release.opt-level=\"z\"",
            "--config",
            "profile.release.strip=false",
            "--example",
            "opaque-core",
        ]);
        for package in ["exact-kernel", "exact-runner", "taffy"] {
            build.args([
                "--config",
                &format!("profile.release.package.{package}.opt-level=3"),
            ]);
        }
        build
    };
    let programs = tools::artifacts(build(&root, &target).args([
        "--example",
        "opaque-router",
        "--example",
        "opaque-list",
    ]));
    let output = tempfile::tempdir().unwrap();
    let core = &output.path().join("opaque-core");
    let router = &output.path().join("opaque-router");
    std::fs::copy(&programs["opaque-core"], core).unwrap();
    std::fs::copy(&programs["opaque-router"], router).unwrap();
    let reference = tools::artifacts(
        build(control.path(), &control.path().join("target")).args(["--example", "opaque-router"]),
    );
    let main_core = &reference["opaque-core"];
    let linked = |path: &Path, names: &[&'static str]| {
        let seen = symbols(path);
        names
            .iter()
            .copied()
            .filter(|s| {
                seen.lines().any(|line| {
                    !line.contains("drop_slow")
                        && !line.contains("drop_in_place")
                        && line.contains(s)
                })
            })
            .collect::<Vec<_>>()
    };
    let core_bindings = linked(core, BINDINGS);
    let core_scroll = linked(core, SCROLL_ADMISSION);
    let router_bindings = linked(router, BINDINGS);
    let list = &programs["opaque-list"];
    let list_bindings = linked(list, BINDINGS);
    let list_sections = section_bytes(list);
    let core_symbols = symbols(core);
    let core_has_url_check = core_symbols.contains("canonical_url");
    let main_sections = section_bytes(main_core);
    let core_sections = section_bytes(core);
    let delta = core_sections as i64 - main_sections as i64;
    println!(
        "opaque core section bytes: {core_sections}, main {}: {main_sections}, delta {delta:+}",
        main.trim()
    );
    println!("opaque core binding symbols: {core_bindings:?}; opaque router binding symbols: {router_bindings:?}");
    println!("opaque list section bytes: {list_sections}; binding symbols: {list_bindings:?}");
    let mut errors = Vec::new();
    for (binary, source) in [
        (main_core, include_str!("fixtures/opaque_core.contract")),
        (core, include_str!("fixtures/opaque_core.contract")),
        (router, include_str!("fixtures/opaque_router.contract")),
        (
            &reference["opaque-router"],
            include_str!("fixtures/opaque_router.contract"),
        ),
    ] {
        let plan = contract::compile(source).unwrap().encode();
        let delivered = output.path().join("opaque.plan");
        std::fs::write(&delivered, plan).unwrap();
        let result = Command::new(binary).arg(delivered).output().unwrap();
        if !result.status.success() {
            errors.push(format!(
                "{}: {}",
                binary.display(),
                String::from_utf8_lossy(&result.stderr)
            ));
        }
    }
    let app = root.join("apps/apple-list/app.contract");
    let (plan, _) = contract::compile_path_mapped(&app).unwrap();
    let delivered = output.path().join("list.plan");
    std::fs::write(&delivered, plan.encode()).unwrap();
    let result = Command::new(list).arg(delivered).output().unwrap();
    if !result.status.success() {
        errors.push(format!(
            "opaque list: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    if !core_bindings.is_empty() {
        errors.push(format!(
            "opaque core links binding maintenance: {core_bindings:?}"
        ));
    }
    let presence = linked_presence(&core_symbols);
    if !presence.is_empty() {
        errors.push(format!("opaque core links presence: {presence:?}"));
    }
    let router_guards = linked(router, BACK_GUARD);
    if !router_guards.is_empty() {
        errors.push(format!(
            "opaque router links Back guards: {router_guards:?}"
        ));
    }
    let main_router = stripped_bytes(
        &reference["opaque-router"],
        &output.path().join("main-router"),
    );
    let router_bytes = stripped_bytes(router, &output.path().join("stripped-router"));
    println!("opaque router stripped bytes: {router_bytes}, main {main_router}");
    if !within_clockless_allowance(main_router, router_bytes) {
        errors.push(format!(
            "opaque router grows from {main_router} to {router_bytes} stripped bytes"
        ));
    }
    if !core_scroll.is_empty() {
        errors.push(format!(
            "opaque core links scroll admission: {core_scroll:?}"
        ));
    }
    if !list_bindings.is_empty() {
        errors.push(format!(
            "opaque list links entry-binding maintenance: {list_bindings:?}"
        ));
    }
    if core_has_url_check {
        errors.push("opaque core links the router's URL check".into());
    }
    if delta > 0 {
        errors.push(format!("opaque core grows {delta} section bytes over main"));
    }
    // The recorded pre-inert control (02eca0896) is an arm64 Mach-O.
    const PRE_INERT_LIST: u64 = 4_362_045;
    const LIST_ALLOWANCE: u64 = 4_000;
    if (std::env::consts::OS, std::env::consts::ARCH) == ("macos", "aarch64") {
        if list_sections > PRE_INERT_LIST + LIST_ALLOWANCE {
            errors.push(format!(
                "opaque list grows {} section bytes (maximum {LIST_ALLOWANCE})",
                list_sections - PRE_INERT_LIST
            ));
        }
    } else {
        println!("opaque list byte ceiling has no recorded control on this host");
    }
    // The optimizer may inline the entry walk into this trait implementation.
    for name in [
        "InputBindings",
        "LiveCoverage7permits",
        "select_input_bindings",
    ] {
        if !router_bindings.contains(&name) {
            errors.push(format!("the router seed did not link {name}"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

const DIALOG_FAMILY: &[&str] = &[
    "dialog_presentation",
    "dialog_navigation",
    "read_dialog_popover",
    "alert_popover",
    "hides_popover",
    "navigation_for_guards",
    "dialog_commands_required",
    "back_guards_required",
    "with_image_guard",
    "project_image_guard",
];

fn dialog_code(line: &str) -> bool {
    !line.contains("drop_slow")
        && !line.contains("drop_in_place")
        && !line.contains("core3ptr9drop_glue")
        && !line.contains("core::ptr::drop_glue")
}

fn linked_dialogs(symbols: &str) -> Vec<&'static str> {
    DIALOG_FAMILY
        .iter()
        .chain(BACK_GUARD)
        .copied()
        .filter(|name| {
            symbols
                .lines()
                .filter(|line| dialog_code(line))
                .any(|line| line.contains(name))
        })
        .collect()
}

#[test]
fn dialog_symbol_matcher_recognizes_each_family_in_sample_text() {
    assert!(linked_dialogs("t exact_engine_interim7interim11native_event").is_empty());
    assert!(linked_dialogs(
        "t _RINvNtCs_4core3ptr9drop_glueINtCs_20exact_engine_interim19dialog_presentation16CompanionDialogsEE"
    )
    .is_empty());
    for name in DIALOG_FAMILY.iter().chain(BACK_GUARD) {
        assert_eq!(
            linked_dialogs(&format!("t exact_engine_interim{name}")),
            [*name]
        );
    }
}

#[test]
#[ignore = "builds matched native hostless products and reads optimized text"]
fn unselected_routed_products_have_no_matching_dialog_symbols() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let main = archive_main(&root, "main");
    for file in [
        "opaque-router.rs",
        "opaque-router-image.rs",
        "support/mod.rs",
    ] {
        let example = Path::new("engine/interim/examples").join(file);
        std::fs::copy(root.join(&example), main.path().join(&example)).unwrap();
    }
    let output = tempfile::tempdir_in(scratch_parent(&root)).unwrap();
    let build = |root: &Path, target: &Path, examples: &[&str]| {
        let mut cargo = cargo_at(root, target, false);
        let flags = format!(
            "--remap-path-prefix={}=/build\x1f--cfg\x1fexact_native\x1f--cfg\x1fexact_typography",
            target.display()
        );
        cargo.env("CARGO_ENCODED_RUSTFLAGS", flags).args([
            "build",
            "-p",
            "exact-engine-interim",
            "--release",
            "--config",
            "profile.release.lto=\"fat\"",
            "--config",
            "profile.release.opt-level=\"z\"",
            "--config",
            "profile.release.strip=false",
        ]);
        for example in examples {
            cargo.args(["--example", example]);
        }
        for package in ["exact-kernel", "exact-runner", "taffy"] {
            cargo.args([
                "--config",
                &format!("profile.release.package.{package}.opt-level=3"),
            ]);
        }
        tools::artifacts(&mut cargo)
    };
    let source = include_str!("fixtures/dialog_free_router.contract");
    let plan = contract::compile(source).unwrap();
    assert!(plan.router.is_some());
    assert!(plan
        .bindings
        .iter()
        .all(|binding| binding.kind != exact_plan::BindingKind::Prop
            || binding.id != exact_kernel::PropId::NavigationBack as u16));
    let delivered = output.path().join("dialog-free.plan");
    std::fs::write(&delivered, plan.encode()).unwrap();
    let main = build(
        main.path(),
        &main.path().join("target"),
        &["opaque-router", "opaque-router-image"],
    );
    let current = build(
        &root,
        &output.path().join("target"),
        &["opaque-router", "opaque-router-image"],
    );
    let main_ordinary = &main["opaque-router"];
    let ordinary = &current["opaque-router"];
    let image = &current["opaque-router-image"];
    let main_image = &main["opaque-router-image"];
    let text = |binary: &Path| -> u64 {
        let result = Command::new("objdump")
            .arg("-h")
            .arg(binary)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8_lossy(&result.stdout)
            .lines()
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                fields.next()?.parse::<usize>().ok()?;
                matches!(fields.next()?, ".text" | "__text")
                    .then(|| u64::from_str_radix(fields.next().unwrap(), 16).unwrap())
            })
            .expect("the linked program has a text section")
    };
    let mut failures = Vec::new();
    for binary in [main_ordinary, ordinary, image, main_image] {
        let run = Command::new(binary).arg(&delivered).output().unwrap();
        if !run.status.success() {
            failures.push(format!(
                "{} failed the routed plan: {}",
                binary.file_name().unwrap().to_string_lossy(),
                String::from_utf8_lossy(&run.stderr)
            ));
        }
    }
    for (product, binary) in [("ordinary", ordinary), ("image", image)] {
        let seen = symbols(binary);
        let lifecycle: Vec<_> = seen
            .lines()
            .filter(|line| LIFECYCLE.iter().any(|name| line.contains(name)))
            .collect();
        if !lifecycle.is_empty() {
            failures.push(format!(
                "the unselected routed {product} links {lifecycle:?}"
            ));
        }
        let linked = linked_dialogs(&seen);
        if !linked.is_empty() {
            let code: Vec<_> = seen
                .lines()
                .filter(|line| dialog_code(line) && linked.iter().any(|name| line.contains(name)))
                .collect();
            failures.push(format!("the unselected routed {product} links {code:?}"));
        }
        println!(
            "routed {product} .text: {} B, optional symbols {linked:?}",
            text(binary)
        );
    }
    let before = text(main_ordinary);
    let after = text(ordinary);
    let delta = after as i64 - before as i64;
    println!("routed ordinary .text: {before} B main, {after} B current, {delta:+} B");
    if after > before {
        failures.push(format!("routed ordinary .text grew by {delta} B from main"));
    }
    let stripped_image_text = |binary: &Path, name: &str| {
        let stripped = output.path().join(name);
        stripped_bytes(binary, &stripped);
        text(&stripped)
    };
    let main_image_text = stripped_image_text(main_image, "main-image-stripped");
    let image_text = stripped_image_text(image, "image-stripped");
    println!("routed image stripped .text: {main_image_text} B main, {image_text} B current");
    if image_text > main_image_text {
        failures.push(format!(
            "routed image .text grew from {main_image_text} to {image_text} B"
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const ROUTED_PRODUCTS: [&str; 6] = [
    "routed-ordinary-plain",
    "routed-ordinary-guards",
    "routed-ordinary-combined",
    "routed-image-plain",
    "routed-image-guards",
    "routed-image-combined",
];

const COMMAND_CARRIER: &[&str] = &[
    "dialog_presentation::carrier::SelectedDialogs",
    // Command batches and publication. The guard stages an empty DialogBatch.
    "DialogPublication>::prepare",
    "publish_dialog_commands",
    "register_dialog_publication",
    "discard_replayed_dialogs",
    // Invocation tables and their history.
    "dialog_presentation::Invocations",
    "dialog_presentation::InvocationBefore",
    "dialog_presentation::projection::Transition",
    "PublisherState>::invocation_at",
    // Expected phases and dismissal settlement.
    "dialog_presentation::projection::DialogPhase",
    "DialogPublication>::is_open",
    "DialogPublication>::advance",
    "DialogPublication>::dismiss",
    "settle_selected_dialogs",
    "observe_dialog",
    "dialog_popover",
    // Command release at acknowledgement and the runner queue it draws from.
    "release_companion_dialogs",
    "dialog_commands",
    "dispatch_dialog_command",
];

fn linked_command_symbol(symbol: &str, bytes: u64, plain: &[(u64, String)]) -> bool {
    COMMAND_CARRIER.iter().any(|family| symbol.contains(family))
        || symbol.ends_with("DialogPublication>::register")
        || symbol.contains("DialogPublication>::register::")
        || (symbol.contains("native_dialogs::") && !same_static_dialog_row(symbol, bytes, plain))
}

// DialogPublication::state reads the guard's presented visit and node generations.
// state_mut stages or settles those records for the matching publisher.
// register_guard_frame stages the visit and changed or removed node generations.
// reconcile_companion_dialogs settles a companion receipt through the selected guard hook.

// The native scene identifies static dialog rows even with neither carrier selected.
const STATIC_DIALOG_ROW: &[&str] = &[
    "exact_scene::walk::native_dialogs::dialog",
    "exact_scene_images::walk::native_dialogs::dialog",
];

fn same_static_dialog_row(symbol: &str, bytes: u64, plain: &[(u64, String)]) -> bool {
    STATIC_DIALOG_ROW.contains(&symbol)
        && plain
            .iter()
            .any(|(size, name)| *size == bytes && name == symbol)
}

#[test]
fn only_the_matching_static_dialog_row_is_shared_with_plain_native_layout() {
    let name = STATIC_DIALOG_ROW[0];
    let plain = [(132, name.into())];
    assert!(!linked_command_symbol(name, 132, &plain));
    assert!(linked_command_symbol(name, 133, &plain));
    for seed in [
        "<exact_engine_interim::dialog_presentation::DialogPublication>::prepare",
        "<exact_engine_interim::dialog_presentation::DialogPublication>::register",
        "<exact_engine_interim::dialog_presentation::Invocations>::acknowledge",
        "core::ptr::drop_glue::<exact_engine_interim::dialog_presentation::InvocationBefore>",
        "<alloc::collections::btree::map::BTreeMap<u32, exact_engine_interim::dialog_presentation::projection::Transition>>::insert",
        "core::option::Option<exact_engine_interim::dialog_presentation::projection::DialogPhase>",
        "<exact_engine_interim::dialog_presentation::DialogPublication>::dismiss",
        "exact_engine_interim::Interim::settle_selected_dialogs",
        "exact_engine_interim::Interim::release_companion_dialogs",
        "exact_scene::walk::native_dialogs::read_dialog_popover",
    ] {
        assert!(linked_command_symbol(seed, 132, &[(132, seed.into())]));
    }
    for shared in [
        "<exact_engine_interim::dialog_presentation::DialogPublication>::state",
        "<exact_engine_interim::dialog_presentation::DialogPublication>::state_mut",
        "<exact_engine_interim::dialog_presentation::DialogPublication>::register_guard_frame",
        "exact_engine_interim::Interim::reconcile_companion_dialogs",
    ] {
        assert!(!linked_command_symbol(shared, 132, &[]));
    }
}

fn named_text(binary: &Path) -> Vec<(u64, String)> {
    let mac = cfg!(target_os = "macos");
    let mut nm = if mac {
        let mut nm = Command::new("xcrun");
        nm.arg("llvm-nm");
        nm
    } else {
        Command::new("nm")
    };
    let result = nm
        .args(["-S", "-C", "--defined-only", "--numeric-sort"])
        .arg(binary)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let (start, bytes) = text_section(binary);
    let end = start + bytes;
    let code: Vec<_> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, ' ');
            let address = u64::from_str_radix(fields.next()?, 16).ok()?;
            let bytes = u64::from_str_radix(fields.next()?, 16).ok()?;
            let kind = fields.next()?;
            let name = fields.next()?.trim_start();
            ((start..end).contains(&address) && matches!(kind, "T" | "t" | "W" | "w"))
                .then(|| (address, bytes, name.to_owned()))
        })
        .collect();
    assert!(!code.is_empty(), "no text symbols in {}", binary.display());
    let mut next = end;
    let mut rows: Vec<_> = code
        .into_iter()
        .rev()
        .map(|(address, bytes, name)| {
            // Mach-O has addresses but no per-symbol sizes.
            let bytes = if mac { next - address } else { bytes };
            next = address;
            (bytes, name)
        })
        .collect();
    rows.sort_unstable_by(|a, b| b.cmp(a));
    rows
}

fn stripped_text(binary: &Path, stripped: &Path) -> u64 {
    stripped_bytes(binary, stripped);
    text_section(stripped).1
}

fn text_section(binary: &Path) -> (u64, u64) {
    let mut dump = if cfg!(target_os = "macos") {
        let mut dump = Command::new("xcrun");
        dump.args(["llvm-objdump", "--macho", "--section-headers"]);
        dump
    } else {
        let mut dump = Command::new("objdump");
        dump.arg("-h");
        dump
    };
    let result = dump.arg(binary).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            fields.next()?.parse::<usize>().ok()?;
            if !matches!(fields.next()?, ".text" | "__text") {
                return None;
            }
            let bytes = u64::from_str_radix(fields.next()?, 16).ok()?;
            let address = u64::from_str_radix(fields.next()?, 16).ok()?;
            Some((address, bytes))
        })
        .expect("the stripped product has a text section")
}

const GUARD_TEXT_CEILINGS: [[u64; 2]; 2] = [
    [
        // Base ordinary: 9,216 B plus 2%; target 6,000 B.
        // Next cut: publish_guard, enabled_back_guard, navigation_for_guards,
        // dispatch_dialog_back, Host::next, settle_guard, handlers_of,
        // discard_replayed_guard, project_image_guard, reconcile_companion_dialogs.
        9_400,
        // Base image: 9,520 B plus 2%; target 6,000 B.
        // Next cut: publish_guard, enabled_back_guard, navigation_for_guards,
        // dispatch_dialog_back, settle_guard, handlers_of, reconcile_companion_dialogs,
        // discard_replayed_guard, project_image_guard, effect_revision.
        9_710,
    ],
    [
        // Native ordinary: 24,736 B plus 2%; target 6,000 B.
        // Next cut: navigation_for_guards, publish_guard, coverage quicksort,
        // node-generation BTreeMap::insert, coverage drift::sort, dispatch_native,
        // enabled_back_guard, observe_presented_navigation, discard_replayed_guard, settle_guard.
        25_230,
        // Native image: 24,512 B plus 2%; target 6,000 B.
        // Next cut: navigation_for_guards, publish_guard, coverage quicksort,
        // node-generation BTreeMap::insert, coverage drift::sort, dispatch_native,
        // enabled_back_guard, observe_presented_navigation, settle_guard, dispatch_dialog_back.
        25_002,
    ],
];

#[test]
#[ignore = "builds matched routed products in both layouts"]
fn guard_only_routed_products_leave_dialog_commands_unlinked() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let parent = scratch_parent(&root);
    std::fs::create_dir_all(&parent).unwrap();
    let output = tempfile::tempdir_in(&parent).unwrap();
    let source = include_str!("fixtures/routed_publication.contract");
    let plain = source.replace(" navigationBack=\"guard\"", "");
    let combined = source.replace(
        "  view\n",
        "  action show\n    showModal(\"confirm\")\n  view\n",
    ) + "      button \"Show\" press=show\n      dialog id=\"confirm\"\n        text \"Confirm\"\n";
    let plans = [
        ("plain", plain.as_str()),
        ("guards", source),
        ("combined", combined.as_str()),
    ]
    .map(|(name, source)| {
        let plan = contract::compile(source).unwrap();
        assert!(plan.router.is_some());
        assert_eq!(
            exact_engine_interim::back_guards_required(&plan),
            name != "plain"
        );
        assert_eq!(
            exact_engine_interim::dialog_commands_required(&plan),
            name == "combined"
        );
        let path = output.path().join(format!("{name}.plan"));
        std::fs::write(&path, plan.encode()).unwrap();
        path
    });
    let mut failures = Vec::new();
    for (layout, native) in [("base", false), ("native", true)] {
        let target = parent.join(format!("link-{layout}"));
        let mut cargo = cargo_at(&root, &target, false);
        if native {
            cargo.env("CARGO_ENCODED_RUSTFLAGS", format!(
                "--remap-path-prefix={}=/build\x1f--cfg\x1fexact_native\x1f--cfg\x1fexact_typography",
                target.display()
            ));
        }
        cargo.args([
            "build",
            "-p",
            "exact-engine-interim",
            "--release",
            "--config",
            "profile.release.lto=\"fat\"",
            "--config",
            "profile.release.opt-level=\"z\"",
            "--config",
            "profile.release.strip=false",
        ]);
        for example in ROUTED_PRODUCTS {
            cargo.args(["--example", example]);
        }
        for package in ["exact-kernel", "exact-runner", "taffy"] {
            cargo.args([
                "--config",
                &format!("profile.release.package.{package}.opt-level=3"),
            ]);
        }
        let products = tools::artifacts(&mut cargo);
        for (publication, arrangement) in ROUTED_PRODUCTS.chunks_exact(3).enumerate() {
            let mut text = Vec::new();
            for (name, plan) in arrangement.iter().zip(&plans) {
                let binary = &products[*name];
                let result = Command::new(binary).arg(plan).output().unwrap();
                if !result.status.success() {
                    failures.push(format!(
                        "{layout} {name}: {}",
                        String::from_utf8_lossy(&result.stderr)
                    ));
                }
                let bytes = stripped_text(binary, &output.path().join(name));
                text.push(bytes);
                println!("{layout} {name} stripped text: {bytes} B");
            }
            let plain = named_text(&products[arrangement[0]]);
            if native {
                let combined = named_text(&products[arrangement[2]]);
                if !combined
                    .iter()
                    .any(|(bytes, symbol)| linked_command_symbol(symbol, *bytes, &plain))
                {
                    failures.push(format!(
                        "{layout} {} links no command carrier seed",
                        arrangement[2]
                    ));
                }
            }
            let name = arrangement[1];
            let rows = named_text(&products[name]);
            let mut total = 0;
            for (bytes, symbol) in rows {
                if dialog_code(&symbol)
                    && (DIALOG_FAMILY
                        .iter()
                        .chain(BACK_GUARD)
                        .chain(COMMAND_CARRIER)
                        .any(|name| symbol.contains(name))
                        || symbol.contains("CompanionDialogs")
                        || symbol.contains("dialog_guards")
                        || symbol.contains("::dialog_presentation::guards::"))
                {
                    println!("{layout} {name} symbol: {bytes:5} {symbol}");
                    total += bytes;
                }
                if linked_command_symbol(&symbol, bytes, &plain) {
                    failures.push(format!("{layout} {name} links {bytes} B {symbol}"));
                }
            }
            println!("{layout} {name} symbol total: {total} B");
            let delta = text[1].saturating_sub(text[0]);
            let ceiling = GUARD_TEXT_CEILINGS[usize::from(native)][publication];
            if delta > ceiling {
                failures.push(format!(
                    "{layout} {name} adds {delta} text bytes over the plain product, ceiling {ceiling} B"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_link_check_refuses_the_session_lifecycle_receiver() {
    let receiver = "t __RNvNtC1_20exact_engine_interim9lifecycle21post_session_activity";
    assert_eq!(
        absent(receiver),
        Err(vec![
            "post_session_activity",
            "exact_engine_interim9lifecycle"
        ])
    );
    for symbol in ["ImageLifecycle", "image_has_presented"] {
        assert_eq!(absent(symbol), Err(vec![symbol]));
    }
}

const FIELD_OBSERVATION_CODE: &[&str] = &[
    "::field_completion::",
    "::drops_superseded",
    "::dispatch_completed_observation",
    "::commit_completed_value",
    "::commit_observed_edit",
    "::admit_shown_field_observation",
];

fn field_observation_code(symbols: &str) -> Vec<&str> {
    symbols
        .lines()
        .filter(|line| {
            !line.contains("drop_in_place")
                && !line.contains("drop_slow")
                && FIELD_OBSERVATION_CODE
                    .iter()
                    .any(|name| line.contains(name))
        })
        .collect()
}

#[test]
fn field_observation_link_check_reports_selected_receivers() {
    let seed = FIELD_OBSERVATION_CODE
        .iter()
        .map(|name| format!("00 t exact_engine_interim::field_completion{name}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        field_observation_code(&seed).len(),
        FIELD_OBSERVATION_CODE.len()
    );
    assert!(
        field_observation_code("00 t exact_engine_interim::Interim::dispatch_posted").is_empty()
    );
}

#[test]
#[ignore = "builds native optimized field-free products"]
fn field_free_products_omit_selected_observation_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let target = scratch_parent(&root).join("link-native-fields");
    let mut cargo = cargo_at(&root, &target, false);
    cargo
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            format!(
                "--remap-path-prefix={}=/build\x1f--cfg\x1fexact_native\x1f--cfg\x1fexact_typography",
                target.display()
            ),
        )
        .args([
            "build", "-p", "exact-engine-interim", "--release", "--config",
            "profile.release.strip=false", "--example", "opaque-router-image",
        ]);
    cargo.args([
        "--example",
        "field-observation-plain",
        "--example",
        "field-observation-selected",
    ]);
    let binaries = tools::artifacts(&mut cargo);
    for product in ["opaque-router-image", "field-observation-plain"] {
        let binary = binaries
            .get(product)
            .unwrap_or_else(|| panic!("Cargo did not emit {product}"));
        let symbols = demangled_symbols(binary);
        let linked = field_observation_code(&symbols);
        assert!(linked.is_empty(), "{product} links {linked:?}");
    }
    let symbols = demangled_symbols(&binaries["field-observation-selected"]);
    let linked = field_observation_code(&symbols);
    for receiver in [
        "::dispatch_completed_observation",
        "::admit_shown_field_observation",
    ] {
        assert!(
            linked.iter().any(|symbol| symbol.contains(receiver)),
            "the selected field product is missing {receiver}"
        );
    }
}
