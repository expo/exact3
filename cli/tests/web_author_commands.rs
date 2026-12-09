#[allow(dead_code)]
#[path = "../src/static_web.rs"]
mod static_web;

fn check(command: &str) -> Option<Result<(), String>> {
    // Strip shell redirection (`> file`, `2>&1`, `| ...`) before validating CLI argv.
    let command = command.split(['>', '|']).next().unwrap_or(command);
    let words: Vec<_> = command.split_whitespace().collect();
    let exact = match words.as_slice() {
        ["exact", args @ ..]
            if words.contains(&"--static-web")
                || words.contains(&"build")
                    && (words.contains(&"web") || words.contains(&"--out")) =>
        {
            args
        }
        ["cargo", "run", wrapper @ ..]
            if wrapper.iter().any(|arg| {
                arg.starts_with("exact-static-web")
                    || *arg == "--static-web"
                    || words.contains(&"build") && *arg == "--out"
            }) =>
        {
            let Some((at, _)) = wrapper.iter().enumerate().find(|(_, word)| **word == "--") else {
                return Some(Err("Add -- before the arguments to exact".into()));
            };
            let launcher = &wrapper[..at];
            if !launcher.windows(2).any(|w| w == ["-p", "exact-cli"])
                || (launcher.contains(&"--bin")
                    && !launcher.windows(2).any(|w| w == ["--bin", "exact"]))
            {
                return Some(Err("Run the exact binary from package exact-cli".into()));
            }
            &wrapper[at + 1..]
        }
        _ => return None,
    };
    let Some(("--static-web", args)) = exact.split_first().map(|(mode, args)| (*mode, args)) else {
        return Some(Err(
            "Use exact --static-web build APP --out DIRECTORY".into()
        ));
    };
    Some(static_web::parse(&args.iter().copied().map(String::from).collect::<Vec<_>>()).map(|_| ()))
}

#[test]
fn documented_web_builds_parse() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let mut failures = Vec::new();
    for file in [
        "README.md",
        "web/README.md",
        "web/AUTHORING.md",
        "cli/REFERENCE.md",
        "toolchain/README.md",
        "toolchain/INTERFACE.md",
    ] {
        let markdown = match std::fs::read_to_string(root.join(file)) {
            Ok(markdown) => markdown,
            Err(error) => {
                failures.push(format!("{file}: {error}"));
                continue;
            }
        };
        let mut found = false;
        for (line, text) in markdown.lines().enumerate() {
            for command in text.split('`') {
                if let Some(result) = check(command.trim()) {
                    found = true;
                    if let Err(why) = result {
                        failures.push(format!("{file}:{}: {why}", line + 1));
                    }
                }
            }
        }
        if !found {
            failures.push(format!("{file}: no web build command found"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_web_build_spellings_are_refused() {
    for (command, expected) in [
        ("exact build web APP", "Use exact --static-web"),
        (
            "cargo run -p exact-static-web -- build APP",
            "package exact-cli",
        ),
        ("exact --static-web build APP", "Expected --out"),
        (
            "exact --static-web buidl APP --out DIRECTORY",
            "Expected build",
        ),
        (
            "exact --static-web build APP --out dist --bogus > dist.json",
            "Unexpected argument",
        ),
    ] {
        assert!(check(command).unwrap().unwrap_err().contains(expected));
    }
}

#[test]
fn web_refusal_points_to_a_command_the_cli_parses() {
    let result = exact_static_web::usage("Missing output directory");
    let [finding] = result.findings.as_slice() else {
        panic!("Expected one usage finding");
    };
    let [fix] = finding.fixes.as_slice() else {
        panic!("Expected one usage command");
    };
    let exact_diag::Action::Command { argv } = &fix.action else {
        panic!("The web build fix must be a command");
    };
    check(&argv.join(" ")).expect("web build command").unwrap();
}
