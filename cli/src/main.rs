//! `exact`: the one command. Everything it does is a row of
//! `tables/operations.toml`.

mod dev_preflight;
mod session;
mod static_web;
mod tui;

fn main() {
    if let Err(error) = parts() {
        std::process::exit(refused(error));
    }
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(|s| s.to_str())
    {
        Some("--session") => return session::main(),
        Some("--static-web") => return static_web::main(),
        Some("dev-preflight") => return dev_preflight::main(),
        Some("tui") => return tui::main(),
        _ => {}
    }
    std::process::exit(exact_cli::main(std::env::args_os().skip(1).collect()));
}

// This is executable composition; operation handlers retain their existing inputs.
fn parts() -> exact_toolchain::Result<()> {
    use exact_toolchain::{Fetch, Use, TARGET};
    let args = match std::env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<std::result::Result<Vec<_>, _>>()
    {
        Ok(args) => args,
        Err(_) => return Ok(()),
    };
    if !args.first().is_some_and(|s| s == "--static-web")
        && !args
            .iter()
            .find(|s| !s.starts_with('-'))
            .is_some_and(|s| ["open", "studio", "verify", "dev", "build"].contains(&s.as_str()))
    {
        return Ok(());
    }
    let opening = std::env::current_dir()
        .ok()
        .and_then(|cwd| exact_cli::parse::parse(&exact_cli::grammar(), &args, &cwd).ok())
        .filter(|(_, r)| {
            ["open", "studio declare", "verify", "dev", "build"].contains(&r.verb)
                && (r.verb != "build" || !r.flag("plan"))
                && r.cwd.join("app.contract").is_file()
        });
    let Some(root) = std::env::var_os("EXACT_TOOLCHAIN_ROOT") else {
        return Ok(());
    };
    let root = std::path::PathBuf::from(root);
    let core = exact_toolchain::manifest(&root)?;
    // A bootstrap that names no app launched this command in its app: the command's own
    // directory is the one a part is separated from and whose record admits a complete one
    // (a command that opens nothing asks for no part, and its app is not read).
    let own = opening.as_ref().map(|(_, r)| r.cwd.clone());
    let usage = if (args.first().is_some_and(|s| s == "--static-web")
        && static_web::parse(&args[1..]).is_ok())
        || opening.as_ref().is_some_and(|(_, r)| {
            (r.verb == "dev" && r.host != Some("macos"))
                || (r.verb == "build" && matches!(r.host, None | Some("web")))
        }) {
        Use::WebBuild
    } else if opening.is_some_and(|(_, r)| r.host == Some("web")) {
        Use::Browser
    } else {
        Use::Hostless
    };
    if usage == Use::Browser {
        let unset = "set CHROME to an installed Chrome or Chromium executable";
        let missing = |why: &str| exact_toolchain::Refusal::new("toolchain.browser-missing", why);
        let chrome = std::env::var_os("CHROME").ok_or_else(|| missing(unset))?;
        use std::os::unix::fs::PermissionsExt;
        let candidates = if std::path::Path::new(&chrome).components().count() > 1 {
            vec![std::path::PathBuf::from(&chrome)]
        } else {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|p| p.join(&chrome))
                .collect()
        };
        if !candidates.iter().any(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        }) {
            let none = "CHROME names no executable; set it to an installed Chrome or Chromium";
            return Err(missing(none));
        }
    }
    let f = Fetch {
        hash: root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        cache: root.parent().unwrap().into(),
        origin: std::env::var("EXACT_TOOLCHAIN_ORIGIN").unwrap_or_default(),
        target: TARGET.into(),
    };
    let parts = exact_toolchain::parts_for(usage);
    exact_toolchain::install_parts(&f, &core, usage, parts, &own.unwrap_or_default())?;
    Ok(())
}

fn refused(error: exact_toolchain::Refusal) -> i32 {
    use exact_op::{Envelope, Outcome, Receipt};
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let parsed = std::env::current_dir()
        .ok()
        .and_then(|cwd| exact_cli::parse::parse(&exact_cli::grammar(), &args, &cwd).ok());
    let diagnostic = if error.code == "toolchain.browser-missing" {
        exact_diag::Diagnostic::new(exact_diag::ids::CLI_HOST_UNSUPPORTED, error.to_string())
            .lost("No browser started.")
            .host_fact("web", "an installed browser is required")
    } else {
        exact_cli::internal(&error.to_string(), None)
    };
    let envelope = Envelope::new(
        parsed.as_ref().map(|(op, _)| op.verb),
        Outcome::refused(vec![diagnostic]),
        Receipt {
            tool: "exact".into(),
            version: exact_cli::VERSION.into(),
            argv: exact_cli::parse::CommandLine::new(&args).argv,
            input: parsed
                .as_ref()
                .map(|(_, r)| r.input())
                .unwrap_or(serde_json::Value::Null),
            elapsed_ms: 0,
        },
        false,
    );
    exact_cli::emit(
        &envelope,
        args.iter().any(|s| s == "--json"),
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    )
}
