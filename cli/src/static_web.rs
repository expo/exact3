use std::path::PathBuf;

pub fn main() {
    let given: Result<Vec<String>, _> = std::env::args_os()
        .skip(2)
        .map(|s| s.into_string())
        .collect();
    let (args, mut envelope) = match given {
        Ok(args) => {
            let envelope = match parse(&args) {
                Ok(options) => match exact_cli::build_why::revision() {
                    Ok(revision) => {
                        let recording = exact_static_web::build_record::Recording {
                            toolchain: &revision,
                            previous: options.previous.as_deref(),
                        };
                        if options.agent_manifest {
                            exact_static_web::build_recorded_with_agent_manifest(
                                &options.build,
                                Some(&recording),
                            )
                        } else {
                            exact_static_web::build_recorded(&options.build, Some(&recording))
                        }
                    }
                    Err(message) => exact_static_web::usage(message),
                },
                Err(message) => exact_static_web::usage(message),
            };
            (args, envelope)
        }
        Err(_) => (
            Vec::new(),
            exact_static_web::usage("Arguments must be UTF-8"),
        ),
    };
    envelope.receipt.argv = args.clone();
    let output = if args.iter().any(|s| s == "--json") {
        serde_json::to_string(&envelope).expect("An operation envelope serializes")
    } else {
        let mut text = format!("{}: {}", envelope.verdict.word(), envelope.text);
        for finding in &envelope.findings {
            text.push_str(&format!("\n{}", exact_diag::render(finding)));
        }
        text
    };
    use std::io::Write;
    if let Err(error) = writeln!(std::io::stdout().lock(), "{output}") {
        eprintln!("Cannot write the build result: {error}");
        std::process::exit(3);
    }
    std::process::exit(envelope.exit_code);
}

pub(super) struct Options {
    build: exact_static_web::Build,
    previous: Option<PathBuf>,
    agent_manifest: bool,
}

pub(super) fn parse(args: &[String]) -> Result<Options, String> {
    if args.first().map(String::as_str) != Some("build") {
        return Err("Expected build APP --out DIRECTORY".into());
    }
    let app = args
        .get(1)
        .filter(|s| !s.starts_with('-'))
        .ok_or("Expected an app directory")?;
    let mut out = None;
    let mut fragment = None;
    let mut previous = None;
    let mut development = false;
    let mut json = false;
    let mut agent_manifest = false;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--dev" if !development => development = true,
            "--json" if !json => json = true,
            "--agent-manifest" if !agent_manifest => agent_manifest = true,
            flag @ ("--out" | "--fragment" | "--previous") => {
                i += 1;
                let value = args
                    .get(i)
                    .filter(|s| !s.starts_with('-'))
                    .ok_or_else(|| format!("{flag} needs a value"))?;
                let slot = match flag {
                    "--out" => &mut out,
                    "--fragment" => &mut fragment,
                    _ => &mut previous,
                };
                if slot.replace(value.clone()).is_some() {
                    return Err(format!("{flag} is repeated"));
                }
            }
            flag => return Err(format!("Unexpected argument {flag}")),
        }
        i += 1;
    }
    if agent_manifest && fragment.is_some() {
        return Err("--agent-manifest cannot be combined with --fragment".into());
    }
    Ok(Options {
        build: exact_static_web::Build {
            app: PathBuf::from(app),
            out: PathBuf::from(out.ok_or("Expected --out DIRECTORY")?),
            development,
            fragment,
        },
        previous: previous.map(PathBuf::from),
        agent_manifest,
    })
}
