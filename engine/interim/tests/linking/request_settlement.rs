use super::*;

const APPEND_REQUEST: &str = "::append_request";

fn check_request_settlement(symbols: &str) -> Result<(), String> {
    let linked: Vec<_> = symbols
        .lines()
        .filter(|line| line.contains(APPEND_REQUEST))
        .collect();
    if linked.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unselected request settlement: {}",
            linked.join("\n")
        ))
    }
}

#[test]
fn the_request_link_check_names_each_unselected_body() {
    assert!(
        check_request_settlement(&format!("1000 t Runner{APPEND_REQUEST}"))
            .unwrap_err()
            .contains(APPEND_REQUEST)
    );
    assert_eq!(
        check_request_settlement("1000 t Runner::take_requests"),
        Ok(())
    );
}

#[test]
#[ignore = "links optimized request and request-free products"]
fn request_settlement_links_only_with_the_requests_entry() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let core = ["core-host", "list-with-seek", "list-without-seek"];
    let request = ["reply-host", "opaque-list", "all-host"];
    let mut build = cargo_at(&root, &scratch_parent(&root), false);
    size_build(&mut build);
    for name in core.into_iter().chain(request) {
        build.args(["--example", name]);
    }
    let binaries = tools::artifacts(&mut build);
    let mut failures = Vec::new();
    for name in core {
        if let Err(error) = check_request_settlement(&demangled_symbols(&binaries[name])) {
            failures.push(format!("{name}: {error}"));
        }
    }
    for name in request {
        if !demangled_symbols(&binaries[name]).contains(APPEND_REQUEST) {
            failures.push(format!("{name}: missing {APPEND_REQUEST}"));
        }
    }
    let fixture = tempfile::tempdir().unwrap();
    let plan = fixture.path().join("reply.plan");
    let encoded = contract::compile(include_str!("../fixtures/one_reply.contract"))
        .unwrap()
        .encode();
    std::fs::write(&plan, encoded).unwrap();
    let reply = Command::new(&binaries["reply-host"])
        .arg(&plan)
        .output()
        .unwrap();
    if !reply.status.success() {
        failures.push(format!(
            "reply-host: {}",
            String::from_utf8_lossy(&reply.stderr)
        ));
    }
    let core = Command::new(&binaries["core-host"])
        .arg(&plan)
        .output()
        .unwrap();
    let refusal = String::from_utf8_lossy(&core.stderr);
    if core.status.success()
        || !refusal.contains("missing links: requests; supply these capability links")
    {
        failures.push(format!(
            "core-host: expected requests refusal at load, got {refusal}"
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

pub(super) fn size_build(build: &mut Command) {
    build.args([
        "build",
        "--locked",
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
        build.args([
            "--config",
            &format!("profile.release.package.{package}.opt-level=3"),
        ]);
    }
}

#[test]
#[ignore = "links an optimized core product with a restored direct call"]
fn the_link_check_refuses_a_restored_direct_settlement_call() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let source = archive_main(&root, "HEAD");
    let path = source.path().join("runner/src/runner/commit.rs");
    let runner = std::fs::read_to_string(&path).unwrap();
    let selected = r#"let append = self
            .request_entry
            .expect("request link admitted before loading the plan");"#;
    let direct = "let append = Self::append_request;";
    assert_eq!(runner.matches(selected).count(), 1, "seed one call site");
    std::fs::write(path, runner.replacen(selected, direct, 1)).unwrap();

    let target = source.path().join("target");
    let mut build = cargo_at(source.path(), &target, false);
    size_build(&mut build);
    build.args(["--example", "core-host"]);
    let binaries = tools::artifacts(&mut build);
    let binary = &binaries["core-host"];
    let plan = contract::compile_path_mapped(&root.join("apps/hello/app.contract"))
        .unwrap()
        .0
        .encode();
    let delivered = source.path().join("hello.plan");
    std::fs::write(&delivered, plan).unwrap();
    assert!(Command::new(binary)
        .arg(delivered)
        .status()
        .unwrap()
        .success());
    let refusal = check_request_settlement(&demangled_symbols(binary)).unwrap_err();
    assert!(refusal.contains(APPEND_REQUEST), "{refusal}");
    println!("{refusal}");
}

#[test]
#[ignore = "compares request transcripts with an archived main runner"]
fn runner_request_transcripts_match_main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let reference = archive_main(&root, "main");
    let scenario = "runner/tests/it/keep_sent.rs";
    std::fs::copy(root.join(scenario), reference.path().join(scenario)).unwrap();
    let run = |source: &Path, target: &Path| {
        let output = Command::new("cargo")
            .current_dir(source)
            .env("CARGO_TARGET_DIR", target)
            .args([
                "test",
                "--locked",
                "-p",
                "exact-runner",
                "--test",
                "it",
                "keep_sent::request_selection_transcript",
                "--",
                "--ignored",
                "--exact",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("request-selection ").map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let expected = run(reference.path(), &reference.path().join("target"));
    let actual = run(&root, &scratch_parent(&root));
    let scenarios = actual
        .iter()
        .filter(|line| line.starts_with("scenario "))
        .count();
    let accepted = actual
        .iter()
        .filter(|line| line.contains(" accepted requests="))
        .count();
    let refused = actual
        .iter()
        .filter(|line| line.contains(" refused ") && line.contains(" requests="))
        .count();
    let pumps = actual.iter().filter(|line| line.contains(" pump ")).count();
    assert_eq!((scenarios, accepted, refused, pumps), (6, 36, 12, 6));
    assert_eq!(actual.len(), expected.len(), "transcript length");
    let differences = actual
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .collect::<Vec<_>>();
    assert!(differences.is_empty(), "{differences:#?}");
    println!("{scenarios} scenarios, {accepted} accepted and {refused} refused verdicts, {pumps} pumps, zero differences");
}
