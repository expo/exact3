//! `contract build` compiles a source, prints a summary and writes the plan.
//! Baking needs the app's data crate and happens in the app's own build
//! (see `apps/caltrain`).
//! `contract types <file.contract> [-o <app.d.ts>] [--check]` — generate TypeScript's
//! data-source signatures from the same plan tables the executor reads.
//! `contract rust <file.contract> [-o <shapes.rs>]` — the same shapes as Rust
//! structs with their `Value` conversions, for a data crate's `build.rs`.
//! `contract verify` searches the app on the runner and checks it against
//! the Lean semantics when available (`verify.rs`).
//! `contract gallery <app> -o <dir>` — the design tool's variant gallery of the
//! app's library components, written into `<dir>` (`contract::gallery`).

use std::process::ExitCode;

// These macros cover stdout in this binary's modules. Internal pipes keep
// Rust's ignored SIGPIPE so their callers can handle write errors.
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::print_stdout(format_args!($($arg)*))
    };
}

macro_rules! println {
    () => { print!("\n") };
    ($($arg:tt)*) => { print!("{}\n", format_args!($($arg)*)) };
}

fn print_stdout(args: std::fmt::Arguments<'_>) {
    use std::io::Write as _;

    let result = {
        let mut out = std::io::stdout().lock();
        out.write_fmt(args).and_then(|()| out.flush())
    };
    if let Err(error) = result {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("contract: stdout: {error}");
        std::process::exit(1);
    }
}

mod build;
mod diff;
mod forma;
mod forma_contract;
mod forma_explain;
mod forma_export;
mod forma_gen;
mod forma_history;
mod forma_import;
mod forma_import_css;
mod forma_ops;
mod forma_packages;
mod forma_param_lines;
mod forma_rows;
mod forma_serve;
mod migrate;
mod verify;
mod vocab;

fn usage() -> String {
    let build = build::USAGE.trim_start_matches("usage: ");
    let preflight = build::PREFLIGHT_USAGE;
    let verify = verify::USAGE
        .lines()
        .next()
        .unwrap()
        .trim_start_matches("usage: ");
    format!("usage:
  {build}
  {preflight}
  contract check <file.contract> [--json] [--fix] [--stdin] [--stdin-as <path>]
  contract migrate <file.contract>
  contract symbols <file.contract> [--stdin] [--editor] [--name <exact-name>]
  contract sources <file.contract>
  contract fmt [--canonical] [--check | --stdout] <file.contract>
  contract fmt --uses <file.contract>
  contract types <file.contract> [-o <app.d.ts>] [--check]
  contract rust <file.contract> [-o <shapes.rs>]
  contract test <file.test.contract>
  contract lean <file.contract> [--components] [--name <ident>] [-o <file.lean>]
  {verify}
  contract vocab [--json] [--all] [<name> …]
  contract previews <file.contract>
  contract why <file.contract> <name>
  contract gallery <app> -o <dir>  (<app>: a directory or app.contract; <dir>: a build cache, never the app's tree)
  contract forma check <app> | eval <app> [--mode <axis>=<value>] | ir <app> [-o <forma.json>] | fmt <app> [--check]  (<app>: a directory, app.contract or file.forma; a flag before or after it)")
}

#[cfg(windows)]
fn main() -> ExitCode {
    // @ref LLP 1035.005 D2 — the Windows executable's default 1 MiB stack
    // cannot compile the supported 256-site depth in a debug build.
    std::thread::Builder::new()
        .name("contract-cli".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(run)
        .expect("cannot start compiler worker")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    run()
}

fn run() -> ExitCode {
    if let Err(e) = contract::root::find_for_executable() {
        eprintln!("contract: {e}");
        return ExitCode::from(2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help" | "-h") if args.len() == 1 => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Some("build") => build::run(&args[1..]),
        Some("check") => check_cmd(&args[1..]),
        Some("preflight") => build::preflight(&args[1..]),
        Some("migrate") => migrate::run(&args[1..]),
        Some("symbols") => symbols(&args[1..]),
        Some("sources") => sources(&args[1..]),
        Some("fmt") => fmt(&args[1..]),
        Some("test") => tests(&args[1..]),
        Some("lean") => lean(&args[1..]),
        Some("verify") => verify::run(&args[1..]),
        Some("vocab") => vocab::run(&args[1..]),
        Some("previews") => previews_cmd(&args[1..]),
        Some("why") => why_cmd(&args[1..]),
        Some("gallery") => gallery(&args[1..]),
        Some("forma") => forma::run(&args[1..]),
        // The union of tokens a binding may name follows the design's `exports` (LLP 1121 D7).
        Some("types") => types(&args[1..], "types", "app.d.ts", |path| {
            let (plan, _) = contract::compile_path_all_unchecked(path, false)
                .map_err(|mut all| all.swap_remove(0).to_string())?;
            contract::typescript_exporting(&plan, contract::design_exports(path).as_deref(), &[])
                .map_err(|e| format!("{}: {e}", path.display()))
        }),
        Some("rust") => types(&args[1..], "rust", "shapes.rs", |path| {
            let (plan, call_records) = contract::compile_path_for_rust(path)
                .map_err(|mut all| all.swap_remove(0).to_string())?;
            contract::rust(&plan, &call_records).map_err(|e| format!("{}: {e}", path.display()))
        }),
        _ => {
            eprintln!("{}", usage());
            ExitCode::from(2)
        }
    }
}

/// `contract previews <file.contract> [--verify] [--json] [--filter <name>] [--stdin] [--stdin-as <path>]`:
/// multi-file `preview` discovery and optional hostless layout + a11y verification (`LLP 1223.003` D3).
fn previews_cmd(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: contract previews <file.contract> [--verify] [--json] [--filter <name>] [--stdin] [--stdin-as <path>]";
    if args.iter().any(|a| matches!(a.as_str(), "--help" | "-h")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let mut verify = false;
    let mut json_flag = false;
    let mut stdin = false;
    let mut stdin_as: Option<String> = None;
    let mut filter: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--verify" => verify = true,
            "--json" => json_flag = true,
            "--stdin" => stdin = true,
            "--stdin-as" => {
                i += 1;
                let Some(p) = args.get(i) else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                stdin_as = Some(p.clone());
                stdin = true;
            }
            "--filter" => {
                i += 1;
                let Some(f) = args.get(i) else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                filter = Some(f.clone());
            }
            other if other.starts_with('-') => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            other => positionals.push(other.to_string()),
        }
        i += 1;
    }
    let path_str = match (positionals.as_slice(), stdin_as.as_deref()) {
        ([p], _) => p.as_str(),
        ([], Some(p)) => p,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let path = std::path::Path::new(path_str);
    let stdin_buf = if stdin {
        let mut s = String::new();
        if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut s) {
            eprintln!("contract previews: stdin: {e}");
            return ExitCode::from(1);
        }
        Some(s)
    } else {
        None
    };
    let result = if verify {
        contract::verify_previews_path_json(path, filter.as_deref(), stdin_buf.as_deref())
    } else {
        contract::previews_path_json(path, filter.as_deref(), stdin_buf.as_deref())
    };
    match result {
        Ok(val) => {
            if json_flag || !verify {
                println!("{}", serde_json::to_string_pretty(&val).unwrap());
            } else {
                for p in val["previews"].as_array().into_iter().flatten() {
                    let name = p["name"].as_str().unwrap_or("");
                    let status = p["status"].as_str().unwrap_or("error");
                    let nodes = p["node_count"].as_u64().unwrap_or(0);
                    println!("{status}: {name} ({nodes} nodes)");
                    for d in p["diagnostics"].as_array().into_iter().flatten() {
                        eprintln!(
                            "  [{}] {}",
                            d["id"].as_str().unwrap_or(""),
                            d["message"].as_str().unwrap_or("")
                        );
                    }
                }
            }
            if verify && val["ok"].as_bool() != Some(true) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(errs) => {
            for e in errs {
                eprintln!("{e}");
            }
            ExitCode::from(1)
        }
    }
}

/// `contract why <file.contract> <name> [--json] [--stdin] [--stdin-as <path>]`:
/// multi-file structured dependency provenance (`LLP 1223.003` D3).
fn why_cmd(args: &[String]) -> ExitCode {
    const USAGE: &str =
        "usage: contract why <file.contract> <name> [--json] [--stdin] [--stdin-as <path>]";
    if args.iter().any(|a| matches!(a.as_str(), "--help" | "-h")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let mut stdin = false;
    let mut stdin_as: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {}
            "--stdin" => stdin = true,
            "--stdin-as" => {
                i += 1;
                let Some(p) = args.get(i) else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                stdin_as = Some(p.clone());
                stdin = true;
            }
            other if other.starts_with('-') => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            other => positionals.push(other.to_string()),
        }
        i += 1;
    }
    let (path_str, query) = match (positionals.as_slice(), stdin_as.as_deref()) {
        ([p, q], _) => (p.as_str(), q.as_str()),
        ([q], Some(p)) => (p, q.as_str()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let stdin_buf = if stdin {
        let mut s = String::new();
        if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut s) {
            eprintln!("contract why: stdin: {e}");
            return ExitCode::from(1);
        }
        Some(s)
    } else {
        None
    };
    let val = contract::why_path_json(std::path::Path::new(path_str), query, stdin_buf.as_deref());
    println!("{}", serde_json::to_string_pretty(&val).unwrap());
    ExitCode::SUCCESS
}

/// `contract gallery <app> -o <dir>`: a line per cell refused, and a summary.
fn gallery(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: contract gallery <app> -o <dir>";
    let (input, out) = match args {
        [flag] if matches!(flag.as_str(), "--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [input, o, out] if o == "-o" => (input, out),
        [o, out, input] if o == "-o" => (input, out),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let input = std::path::Path::new(input);
    let app = if input.is_dir() {
        input.join("app.contract")
    } else {
        input.to_path_buf()
    };
    match contract::gallery::generate(&app, std::path::Path::new(out)) {
        Ok(g) => {
            for c in g.cells.iter().filter(|c| c.refused.is_some()) {
                let what = c
                    .varied
                    .as_ref()
                    .map(|(p, v)| format!("{p}={v}"))
                    .unwrap_or_else(|| "first values".into());
                println!(
                    "gallery: {} · {what}: can't place: {}",
                    c.component,
                    c.refused.as_deref().unwrap_or("")
                );
            }
            let components = g
                .cells
                .iter()
                .map(|c| &c.identity)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let refused = g.cells.iter().filter(|c| c.refused.is_some()).count();
            println!(
                "gallery: {components} components, {} cells ({refused} refused) -> {}",
                g.cells.len(),
                g.source.display()
            );
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("gallery: {why}");
            ExitCode::FAILURE
        }
    }
}

fn symbols(args: &[String]) -> ExitCode {
    const USAGE: &str =
        "usage: contract symbols <file.contract> [--stdin] [--editor] [--name <exact-name>]
  --stdin: the file's text is stdin's, read as if saved at <file.contract>
  --editor: also each definition's `type`, `shapes`, and each view element (`elements`)";
    // `--stdin` and `--editor`, anywhere once but as `--name`'s value (a
    // literal ID may be spelled so): the rest is matched without them.
    let (mut stdin, mut editor, mut rest) = (0, 0, Vec::new());
    for (i, arg) in args.iter().enumerate() {
        let flag = i == 0 || args[i - 1] != "--name";
        if flag && arg == "--stdin" {
            stdin += 1;
        } else if flag && arg == "--editor" {
            editor += 1;
        } else {
            rest.push(arg.clone());
        }
    }
    let args = rest;
    let (input, name) = match args.as_slice() {
        [flag] if matches!(flag.as_str(), "--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [input] if !input.starts_with('-') => (input, None),
        [input, flag, name] if !input.starts_with('-') && flag == "--name" => {
            (input, Some(name.as_str()))
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if stdin > 1 || editor > 1 {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let path = std::path::Path::new(input);
    let query = match editor {
        0 => contract::symbols_json,
        _ => contract::editor_symbols_json,
    };
    let symbols = if stdin == 1 {
        let mut text = String::new();
        if let Err(cause) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text) {
            eprintln!("contract symbols: stdin: {cause}");
            return ExitCode::from(1);
        }
        let ctx = contract::CompileCtx::default().with_contract_texts(vec![(path.into(), text)]);
        match editor {
            0 => ctx.symbols_json(path, name),
            _ => ctx.editor_symbols_json(path, name),
        }
    } else {
        query(path, name)
    };
    match symbols {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        // What it found still prints, as `sources` prints a graph whose
        // loading stopped (LLP 1091 D10); `errors` and the exit say why.
        Err(partial) => {
            println!("{}", partial.json);
            for error in &partial.errors {
                eprintln!("{error}");
            }
            ExitCode::from(1)
        }
    }
}

/// `contract sources`: every file compiling the root reads, as JSON, even
/// when loading stops (LLP 1091 D10) — what a capture, a watch and a deploy
/// take with the app. Exits 1 when the loader refused.
fn sources(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: contract sources <file.contract>";
    let input = match args {
        [flag] if matches!(flag.as_str(), "--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        [input] if !input.starts_with('-') => input,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let graph = contract::source_graph(std::path::Path::new(input));
    let sources: Vec<_> = graph
        .sources
        .iter()
        .map(|source| {
            let path = source.path.display().to_string();
            match &source.origin {
                contract::Origin::App => serde_json::json!({"path": path, "origin": "app"}),
                contract::Origin::Pinned(_) => {
                    serde_json::json!({"path": path, "origin": "pinned"})
                }
                contract::Origin::Builtin => {
                    serde_json::json!({"path": path, "origin": "builtin"})
                }
                contract::Origin::Package {
                    name,
                    version,
                    root,
                    manifest,
                } => serde_json::json!({
                    "path": path,
                    "origin": "package",
                    "package": name,
                    "version": version,
                    "root": root.display().to_string(),
                    "manifest": manifest.display().to_string(),
                }),
            }
        })
        .collect();
    let errors: Vec<serde_json::Value> = graph
        .errors
        .iter()
        .map(|e| serde_json::from_str(&e.to_json()).unwrap_or_default())
        .collect();
    let packages: Vec<_> = graph
        .packages
        .iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "version": p.version,
                "root": p.root.display().to_string(),
                "manifest": p.manifest.display().to_string(),
            })
        })
        .collect();
    let consulted: Vec<_> = graph
        .consulted
        .iter()
        .map(|m| m.display().to_string())
        .collect();
    println!(
        "{}",
        serde_json::json!({"sources": sources, "packages": packages, "consulted": consulted, "errors": errors})
    );
    if graph.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// `contract types` (TypeScript) or `contract rust` (Rust structs): the
/// data seam's shapes, derived from the plan.
fn types(
    args: &[String],
    command: &str,
    out: &str,
    generate: fn(&std::path::Path) -> Result<String, String>,
) -> ExitCode {
    let usage = format!(
        "usage: contract {command} <file.contract> [-o <{out}>]{}",
        if command == "types" { " [--check]" } else { "" }
    );
    let checks = args.iter().filter(|a| a.as_str() == "--check").count();
    if checks > 1 || (checks > 0 && command != "types") {
        eprintln!("{usage}");
        return ExitCode::from(2);
    }
    let check = checks == 1;
    let args: Vec<_> = args
        .iter()
        .filter(|a| a.as_str() != "--check")
        .cloned()
        .collect();
    let args = args.as_slice();
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{usage}");
        return ExitCode::SUCCESS;
    }
    let valid = matches!(args, [input] if !input.starts_with('-'))
        || matches!(args, [input, flag, output] if !input.starts_with('-') && flag == "-o" && !output.starts_with('-'));
    if !valid {
        eprintln!("{usage}");
        return ExitCode::from(2);
    }
    // Shapes are all a declaration file needs: a game's surface arguments never stop it, and
    // are named as warnings.
    let path = std::path::Path::new(&args[0]);
    if let Ok(surfaces) = contract::surface_findings(path) {
        surface_warnings(&surfaces);
    }
    if let Ok(warnings) = contract::resource_clock_warnings(path) {
        for finding in warnings {
            eprintln!("{}", warning(finding));
        }
    }
    let result = generate(path);
    match result {
        Ok(declarations) => {
            if check {
                let default = format!("{}.d.ts", args[0]);
                let output = args.get(2).unwrap_or(&default);
                if std::fs::read(output).ok().as_deref() != Some(declarations.as_bytes()) {
                    eprintln!(
                        "types: {output} is missing or stale; run contract types {} -o {output}",
                        args[0]
                    );
                    return ExitCode::from(1);
                }
                eprintln!("types: {output} is current");
                return ExitCode::SUCCESS;
            }
            if let Some(output) = args.get(2) {
                if let Err(error) = std::fs::write(output, declarations) {
                    eprintln!("{output}: {error}");
                    return ExitCode::from(1);
                }
                // Silence read as "did it run?"; stdout stays empty.
                eprintln!("{command}: wrote {output}");
            } else {
                print!("{declarations}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

/// A game's surface-argument findings on stderr, as warnings: the
/// declaration is the last GPU build's, which a bake rewrites and checks.
fn surface_warnings(surfaces: &contract::SurfaceFindings) {
    for finding in &surfaces.findings {
        eprintln!("{}", warning(finding.clone()));
    }
    if let (false, Some(newer)) = (surfaces.findings.is_empty(), &surfaces.newer) {
        let stale = contract::CompileError {
            pass: "warning",
            id: "surface-declaration-stale".into(),
            message: ".shells/surfaces.json is older than this file: it names the arguments of the game's last GPU build; a web or native build rewrites it".into(),
            span: contract_syntax::Span::at(1, 1, 1, 0),
            file: Some(newer.as_path().into()),
            related: Box::new([]),
        };
        eprintln!("{stale}");
    }
}

/// `finding` as a warning, which prints as a lowering warning does
/// (`file:line:col warning [id] message`), the shape the editor's problem
/// matcher reads (editors/vscode, `$exact-contract`).
fn warning(finding: contract::CompileError) -> contract::CompileError {
    contract::CompileError {
        pass: "warning",
        ..finding
    }
}

/// `contract test <file.test.contract>`: the tests as JSON for the agent
/// driver (`bun scripts/agent.mjs <host> --test <file>` runs them).
fn tests(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: contract test <file.test.contract>";
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let input = match args {
        [input] if !input.is_empty() && !input.starts_with('-') => input,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let src = match std::fs::read_to_string(input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{input}: {e}");
            return ExitCode::from(1);
        }
    };
    match contract::tests(&src).and_then(|t| contract::properties(&src).map(|p| (t, p))) {
        Ok((t, p)) => {
            if !p.is_empty() {
                let test = std::path::Path::new(input);
                let paired = test.with_file_name(
                    test.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .replace(".test.contract", ".contract"),
                );
                let app = test.with_file_name("app.contract");
                let app = if app.is_file() { app } else { paired };
                if let Err(errors) = contract::check_properties_path(&app, &p) {
                    for e in errors {
                        if e.file.is_some() {
                            eprintln!("{e}");
                        } else {
                            eprintln!("{input}:{e}");
                        }
                    }
                    return ExitCode::from(1);
                }
            }
            println!("{}", contract::authored_json(&t, &p));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{input}:{e}");
            ExitCode::from(1)
        }
    }
}

/// Explicit formatting, with read-only preview and check modes; `--uses` writes the `use`
/// lines each file of the program lacks (LLP 1091 D1).
fn fmt(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: contract fmt [--canonical] [--check | --stdout] <file.contract>\n       contract fmt --uses <file.contract>";
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match args {
        [flag, input] | [input, flag] if flag == "--uses" && !input.starts_with('-') => {
            return fix_uses(input)
        }
        _ => {}
    }
    let mut input: Option<&String> = None;
    let mut mode = "";
    let mut canonical = false;
    for arg in args {
        match arg.as_str() {
            "--canonical" => canonical = true,
            "--check" | "--stdout" if mode.is_empty() => mode = arg.as_str(),
            s if !s.starts_with('-') && input.is_none() => input = Some(arg),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(input) = input else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = std::fs::read_to_string(input)
        .map_err(|e| e.to_string())
        .and_then(|before| {
            let after = if let Some(slate_res) =
                contract::format_if_slate(std::path::Path::new(input), &before)
            {
                slate_res.map_err(|e| e.to_string())?
            } else if canonical {
                contract_syntax::fmt::format_canonical(&before).map_err(|e| e.to_string())?
            } else {
                contract_syntax::fmt::format_checked(&before, |file| {
                    contract_lower::check_collection_port(file)
                        .map_err(contract::CompileError::from)
                })
                .map_err(|e| e.to_string())?
            };
            Ok((before, after))
        });
    match result {
        Ok((before, after)) => match mode {
            "--stdout" => {
                print!("{after}");
                ExitCode::SUCCESS
            }
            "--check" if before != after => {
                print!("{}", diff::unified(input, &before, &after));
                ExitCode::from(1)
            }
            "--check" => ExitCode::SUCCESS,
            _ if before == after => ExitCode::SUCCESS,
            _ => match std::fs::write(input, after) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{input}: {error}");
                    ExitCode::from(1)
                }
            },
        },
        Err(error) => {
            eprintln!("{input}:{error}");
            ExitCode::from(1)
        }
    }
}

/// `contract fmt --uses <root.contract>`: each file written and its lines,
/// then whatever no line answers, refused as the build refuses it.
fn fix_uses(input: &str) -> ExitCode {
    match contract::fix_uses(std::path::Path::new(input)) {
        Ok((written, refused)) => {
            for (path, lines) in &written {
                println!("{}:", path.display());
                for line in lines {
                    println!("  {line}");
                }
            }
            // A file no `use` reaches is no part of this program, so its
            // names were not checked: say which.
            let unreached = contract::unreached(std::path::Path::new(input));
            let names: Vec<String> = unreached
                .iter()
                .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
                .collect();
            if written.is_empty() && refused.is_empty() && names.is_empty() {
                println!("{input}: every file names what it uses");
            } else if refused.is_empty() && !names.is_empty() {
                let are = if names.len() == 1 { "is" } else { "are" };
                println!("{input}: every file it reaches names what it uses; {} beside it {are} not reached from it (another entry, or a file it uses nothing from)", names.join(", "));
            }
            for e in &refused {
                eprintln!("{e}");
            }
            if refused.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(all) => {
            for e in &all {
                eprintln!("{e}");
            }
            ExitCode::from(1)
        }
    }
}

/// `contract lean <file.contract>`: the program as a `Contract.Program`
/// term of the Lean semantics (`semantics/`), after the whole compiler
/// accepts it.
fn lean(args: &[String]) -> ExitCode {
    const USAGE: &str =
        "usage: contract lean <file.contract> [--components] [--name <ident>] [-o <file.lean>]";
    let mut input = None;
    let mut name = "program".to_string();
    let mut output = None;
    let mut components = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--components" => components = true,
            "--name" => match it.next() {
                Some(n) => name = n.clone(),
                None => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-o" => match it.next() {
                Some(o) => output = Some(o.clone()),
                None => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            },
            other if !other.starts_with('-') && input.is_none() => input = Some(other.to_string()),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(input) = input else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let path = std::path::Path::new(&input);
    let emitted = if components {
        contract::lean::lean_components_path(path, &name)
    } else {
        contract::lean::lean_path(path, &name)
    };
    match emitted {
        Ok(text) => {
            let text = format!("import Contract\n\n{text}");
            match output {
                Some(o) => {
                    if let Err(e) = std::fs::write(&o, text) {
                        eprintln!("{o}: {e}");
                        return ExitCode::from(1);
                    }
                }
                None => print!("{text}"),
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

/// `contract check <file.contract> [--json] [--fix] [--stdin] [--stdin-as <path>]` (`LLP 1223.003` D2).
fn check_cmd(args: &[String]) -> ExitCode {
    const USAGE: &str =
        "usage: contract check <file.contract> [--json] [--fix] [--stdin] [--stdin-as <path>]";
    let mut input: Option<String> = None;
    let mut json_mode = false;
    let mut fix_mode = false;
    let mut stdin_mode = false;
    let mut stdin_as: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--json" => json_mode = true,
            "--fix" => fix_mode = true,
            "--stdin" => stdin_mode = true,
            "--stdin-as" => match it.next() {
                Some(p) => stdin_as = Some(p.clone()),
                None => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            },
            s if !s.starts_with('-') && input.is_none() => input = Some(s.to_string()),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let report = if stdin_mode {
        if fix_mode {
            eprintln!("contract check: `--fix` cannot be combined with `--stdin`");
            return ExitCode::from(2);
        }
        use std::io::Read as _;
        let mut buf = String::new();
        if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
            eprintln!("contract check: stdin: {e}");
            return ExitCode::from(2);
        }
        let target = stdin_as
            .or(input)
            .unwrap_or_else(|| "app.contract".to_string());
        contract::check_path_source(std::path::Path::new(&target), &buf)
    } else {
        let Some(target) = input else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        };
        let path = std::path::Path::new(&target);
        if fix_mode {
            match contract::check_and_fix_path(path) {
                Ok((rep, _)) => rep,
                Err(e) => {
                    eprintln!("contract check --fix: {e}");
                    return ExitCode::from(1);
                }
            }
        } else {
            contract::check_path(path)
        }
    };

    if json_mode {
        println!("{}", report.to_json_value());
    } else if report.ok && report.diagnostics.is_empty() {
        println!("{}: ok", report.file);
    } else {
        for d in &report.diagnostics {
            eprintln!("{}{}", d.error, contract::excerpt(&d.error));
        }
    }
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
