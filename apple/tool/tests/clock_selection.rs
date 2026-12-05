use exact_apple_tool::{build, root, selection, Result};
use std::{fs, path::PathBuf, process::Command};

#[test]
#[ignore = "awaited: vector and image-list archives need clockless runners within the catalogue cap"]
fn timer_free_vector_and_image_list_link_clockless_runners() -> Result<()> {
    build::prebuild(true)?;
    let root = root();
    let out = root
        .join("target/clockless-companion")
        .join(std::process::id().to_string());
    fs::create_dir_all(&out).map_err(|error| error.to_string())?;
    fs::write(
        out.join("app.json"),
        r#"{"app":{"id":"org.exact.clockless-list","name":"Clockless list"}}"#,
    )
    .map_err(|error| error.to_string())?;
    let image_list = out.join("app.contract");
    fs::write(
        &image_list,
        r#"component App
  view
    list virtualized=true height=120 width="100%" estimated-item-height=44
      for row in range(8) key=row
        image "symbol:star" width=16 height=16
"#,
    )
    .map_err(|error| error.to_string())?;
    let mut failures = Vec::new();
    for (name, source) in [
        (
            "clockless-vector",
            root.join("apps/apple-vectors/app.contract"),
        ),
        ("clockless-image-list", image_list),
    ] {
        let plan = contract::compile_path(&source).unwrap();
        assert!(!selection::clock(&plan), "{name} must need no wake");
        let product = build::build_app_from(
            build::Options {
                simulator: true,
                development: false,
                reference: false,
            },
            name,
            &source,
        )?;
        let map = fs::read(product.bundle.with_file_name("link.map"))
            .map_err(|error| error.to_string())?;
        let map = String::from_utf8_lossy(&map);
        let archive = map
            .lines()
            .find_map(|line| {
                let (_, object) = line.split_once("] ")?;
                let (archive, member) = object.split_once(".a(")?;
                (archive.contains("/libexact_apple_") && member.starts_with("exact_apple_"))
                    .then(|| PathBuf::from(format!("{archive}.a")))
            })
            .expect("the product must link a Rust archive");
        let nm = Command::new("xcrun")
            .args(["llvm-nm", "-jCU"])
            .arg(&archive)
            .output()
            .map_err(|error| error.to_string())?;
        let symbols = String::from_utf8(nm.stdout).unwrap();
        let runners: Vec<_> = symbols
            .lines()
            .filter(|line| {
                line.starts_with("<exact_runner::runner::Runner<")
                    && line.contains(">>::boot_inner::<")
            })
            .collect();
        eprintln!(
            "{name}: {}: {runners:?}",
            archive.file_name().unwrap().to_string_lossy()
        );
        if !matches!(&runners[..], [runner] if runner.contains("CapturedInputs<false, true>")) {
            failures.push(format!(
                "{name} links a clock-capable or unqualified runner"
            ));
        }
    }
    fs::remove_dir_all(out).map_err(|error| error.to_string())?;
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

#[test]
#[ignore = "launches a simulator and observes a timer-free mutation reply and continuation"]
fn timer_free_mutation_continuation_runs() -> Result<()> {
    use exact_apple_tool::{simulator::Simulator, strings};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    build::prebuild(true)?;
    let out = root()
        .join("target/mutation-clock")
        .join(std::process::id().to_string());
    fs::create_dir_all(&out).map_err(|error| error.to_string())?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| error.to_string())?;
    let origin = listener.local_addr().map_err(|error| error.to_string())?;
    fs::write(
        out.join("app.json"),
        r#"{"app":{"id":"org.exact.mutation-clock","name":"Mutation clock"}}"#,
    )
    .map_err(|error| error.to_string())?;
    let source = out.join("app.contract");
    fs::write(
        &source,
        r#"shape Answer
  text: string
source reply() as shape Answer
  url "https://notes.example/complete"
  method "POST"
component App
  state continued = false
  mutation answer as shape Answer then follow
  action sendReply
    send answer = reply()
  action follow
    continued = true
  derive label = match answer { case some(value) => value.text, case none => "No reply" }
  view
    column
      button "Send mutation" press=sendReply
      text label
      text (continued ? "Continued" : "Waiting for continuation")
      image "symbol:star" width=16 height=16
"#,
    )
    .map_err(|error| error.to_string())?;
    let plan = contract::compile_path(&source).unwrap();
    assert!(plan.timers.is_empty());
    assert!(selection::clock(&plan));
    let product = build::build_app_from(
        build::Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "mutation-clock",
        &source,
    )?;
    let common = prepare_observer(&out, &format!("http://{origin}"))?;
    let mut simulator = Simulator::named(&format!("mutation-clock-{}", std::process::id()))?;
    simulator.install(&product)?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let (finished, observer_exited) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let end = Instant::now() + Duration::from_secs(180);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && observer_exited.try_recv().is_err()
                        && Instant::now() < end =>
                {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(error) => return Err(error),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") && request.len() < 4096 {
            let mut byte = [0];
            stream.read_exact(&mut byte)?;
            request.push(byte[0]);
        }
        assert!(
            request.starts_with(b"POST /complete HTTP/1.1"),
            "{request:?}"
        );
        let body = r#"{"text":"Reply settled"}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    });
    let mut check = common;
    check.extend(strings(&[
        "-only-testing:Observe/MutationClock/testMutationContinuation",
    ]));
    let result = run_observer(check, &simulator.id);
    let _ = finished.send(());
    let reply = server.join().expect("fixture reply process");
    let deleted = simulator.delete();
    deleted?;
    if let Err(error) = &reply {
        eprintln!("mutation reply fixture: {error}");
    }
    result?;
    reply.map_err(|error| format!("mutation reply fixture: {error}"))?;
    eprintln!("UIKit showed the settled mutation and its continuation with no plan timers");
    Ok(())
}

#[test]
#[ignore = "observes standalone development and release products on an iOS simulator"]
fn timer_free_runner_deadline_arms_native_wake() -> Result<()> {
    use exact_apple_tool::{simulator::Simulator, strings};

    build::prebuild(true)?;
    let out = root()
        .join("target/idle-clock")
        .join(std::process::id().to_string());
    fs::create_dir_all(&out).map_err(|error| error.to_string())?;
    fs::write(
        out.join("app.json"),
        r#"{"app":{"id":"org.exact.idle-clock","name":"Idle clock"}}"#,
    )
    .map_err(|error| error.to_string())?;
    let source = out.join("app.contract");
    // The landmark exercises the inputs archive with the live time's implied typography.
    fs::write(
        &source,
        r#"component App
  view
    section role="region" aria-label="Elapsed time"
      text "Idle clock"
      time datetime=0 format="timer" testId="elapsed"
"#,
    )
    .map_err(|error| error.to_string())?;
    let plan = contract::compile_path(&source).unwrap();
    assert!(plan.timers.is_empty());
    assert!(!exact_apple_tool::plan_uses::never_wakes(&plan));
    let build_product = |development| {
        build::build_app_from(
            build::Options {
                simulator: true,
                development,
                reference: false,
            },
            "idle-clock",
            &source,
        )
    };
    let products = [build_product(true)?, build_product(false)?];
    let mut check = prepare_observer(&out, "")?;
    check.extend(strings(&["-only-testing:Observe/IdleClock"]));
    let mut simulator = Simulator::named(&format!("idle-clock-{}", std::process::id()))?;
    for product in &products {
        simulator.install(product)?;
    }
    let result = run_observer(check, &simulator.id);
    simulator.delete()?;
    let observed = result?;
    for line in observed
        .lines()
        .filter(|line| line.starts_with("Idle clock "))
    {
        eprintln!("{line}");
    }
    for product in products {
        let map = fs::read(product.bundle.with_file_name("link.map"))
            .map_err(|error| error.to_string())?;
        let map = String::from_utf8_lossy(&map);
        let mut live = map
            .lines()
            .take_while(|line| *line != "# Dead Stripped Symbols:");
        assert!(
            map.contains("/libexact_apple_inputs.a("),
            "{} must link the inputs archive",
            product.identifier
        );
        assert!(
            live.any(|line| line.ends_with(" _exact_clock_shown_wake")),
            "{} must link the native wake entry",
            product.identifier
        );
    }
    Ok(())
}

fn prepare_observer(out: &std::path::Path, origin: &str) -> Result<Vec<String>> {
    use exact_apple_tool::{run, strings};
    let project = out.join("Observe.xcodeproj");
    let schemes = project.join("xcshareddata/xcschemes");
    fs::create_dir_all(&schemes).map_err(|error| error.to_string())?;
    let reference = root().join("apple/tool/tests/dialog_access/Observe.xcodeproj");
    for file in ["project.pbxproj", "xcshareddata/xcschemes/Observe.xcscheme"] {
        fs::copy(reference.join(file), project.join(file)).map_err(|error| error.to_string())?;
    }
    let observer = include_str!("clock/Observe.swift");
    fs::write(
        out.join("Observe.swift"),
        format!("{observer}\nlet mutationOrigin = {origin:?}\n"),
    )
    .map_err(|error| error.to_string())?;
    let common = strings(&[
        "-project",
        project.to_str().unwrap(),
        "-scheme",
        "Observe",
        "-derivedDataPath",
        out.join("derived").to_str().unwrap(),
        "-parallel-testing-enabled",
        "NO",
        "ARCHS=arm64",
        "CODE_SIGNING_ALLOWED=NO",
    ]);
    let mut compile = common.clone();
    compile.extend(strings(&[
        "-destination",
        "generic/platform=iOS Simulator",
        "-quiet",
        "build-for-testing",
    ]));
    run("xcodebuild", &compile)?;
    Ok(common)
}

fn run_observer(mut args: Vec<String>, simulator: &str) -> Result<String> {
    use exact_apple_tool::{run, strings};
    args.extend(strings(&[
        "-destination",
        &format!("id={simulator}"),
        "test-without-building",
    ]));
    run("xcodebuild", &args)
}
