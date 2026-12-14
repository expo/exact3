//! The native bootstrap verifies a pin before executing its toolchain.
use exact_toolchain::*;
use std::{path::Path, process::Command};
fn run() -> Result<i32> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| {
            Refusal::new(
                "toolchain.argument-encoding",
                "use UTF-8 bootstrap arguments",
            )
        })?;
    if TARGET.is_empty() {
        return Err(Refusal::new(
            "toolchain.unsupported-host",
            format!(
                "use a pack host supported by Exact; found {} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        ));
    }
    if args == ["target"] {
        println!("{TARGET}");
        return Ok(0);
    }
    if args.first().is_some_and(|s| s == "verify-payload") && args.len() == 4 {
        let component: Component = serde_json::from_str(&format!("\"{}\"", args[1]))
            .map_err(|e| Refusal::new("toolchain.usage", e))?;
        payload::verify_directory(component, Path::new(&args[3]), &args[2], true)?;
        return Ok(0);
    }
    if args.first().is_some_and(|s| s == "pack") && matches!(args.len(), 7 | 8) {
        let (verified, base) = if args.len() == 8 && args[1] == "--verify-payload" {
            (true, 2)
        } else if args.len() == 8 && args[7] == "--verify-payload" {
            (true, 1)
        } else if args.len() == 7 {
            (false, 1)
        } else {
            return Err(Refusal::new(
                "toolchain.usage",
                "use pack [--verify-payload] DIRECTORY COMMIT TARGET ORIGIN COMPONENT PARTS_JSON [--verify-payload]",
            ));
        };
        let component: Component = serde_json::from_str(&format!("\"{}\"", args[base + 4]))
            .map_err(|e| Refusal::new("toolchain.usage", e))?;
        let parts = serde_json::from_str(
            &std::fs::read_to_string(&args[base + 5])
                .map_err(|e| Refusal::new("toolchain.io", e))?,
        )
        .map_err(|e| Refusal::new("toolchain.manifest-mismatch", e))?;
        let req = Pack {
            directory: args[base].clone().into(),
            commit: args[base + 1].clone(),
            target: args[base + 2].clone(),
            origin: args[base + 3].clone().into(),
        };
        let packed = if verified {
            pack_component_verified(&req, component, parts)?
        } else {
            pack_component(&req, component, parts)?
        };
        println!("{}", serde_json::to_string(&packed).unwrap());
        return Ok(0);
    }
    if args.first().is_some_and(|s| s == "--releases") {
        let mut all_pages = false;
        let mut airgapped = false;
        let mut as_json = false;
        let mut positional = Vec::new();
        for arg in &args[1..] {
            match arg.as_str() {
                "--all-pages" if !all_pages => all_pages = true,
                "--airgapped-origin" if !airgapped => airgapped = true,
                "--json" if !as_json => as_json = true,
                other if other.starts_with('-') => {
                    return Err(Refusal::new(
                        "toolchain.usage",
                        "use --releases [--all-pages] [--airgapped-origin] [--json] ORIGIN TRUST_ROOT_OR_APP",
                    ));
                }
                _ => positional.push(arg.as_str()),
            }
        }
        let [origin, anchor] = positional.as_slice() else {
            return Err(Refusal::new(
                "toolchain.usage",
                "use --releases [--all-pages] [--airgapped-origin] [--json] ORIGIN TRUST_ROOT_OR_APP",
            ));
        };
        let verified =
            catalog::list_releases(Path::new(origin), Path::new(anchor), all_pages, airgapped)?;
        if as_json {
            println!("{}", serde_json::to_string_pretty(&verified).unwrap());
        } else {
            println!("{}", verified.text());
        }
        return Ok(0);
    }
    #[cfg(windows)]
    if matches!(args.as_slice(), [verb, _, _] if verb == "trust-root") {
        return Err(Refusal::new(
            "toolchain.unsupported-host",
            "Enroll the app on Linux or macOS",
        ));
    }
    #[cfg(unix)]
    if let [verb, app, root] = args.as_slice() {
        if verb == "trust-root" {
            let app = Path::new(app);
            let bytes = release::read_initial_root(Path::new(root))?;
            let state = trust_bridge::enroll_trust(app, &bytes)?;
            println!(
                "Enrolled trust root v{} for {}/{}",
                state.root_version, state.domain, state.channel
            );
            return Ok(0);
        }
    }
    let usage = || {
        Refusal::new(
            "toolchain.usage",
            "use target, verify-payload COMPONENT TARGET DIRECTORY, trust-root APP ROOT_FILE, --releases [--all-pages] [--airgapped-origin] [--json] ORIGIN TRUST_ROOT_OR_APP, APP ORIGIN CACHE [--airgapped-origin] [--verify] -- ARGS, \
             or pack [--verify-payload] DIRECTORY COMMIT TARGET ORIGIN COMPONENT PARTS_JSON",
        )
    };
    let split = args.iter().position(|arg| arg == "--").ok_or_else(usage)?;
    if split < 3 || args.len() <= split + 1 {
        return Err(usage());
    }
    let (mut airgapped, mut verify_requested) = (false, false);
    for option in &args[3..split] {
        match option.as_str() {
            "--airgapped-origin" if !airgapped => airgapped = true,
            "--verify" if !verify_requested => verify_requested = true,
            _ => return Err(usage()),
        }
    }
    let location = local::located(&args[1]);
    local::require_origin(Path::new(&args[1]), airgapped)?;
    // The app is resolved once and run from there; the separation is given its spelling, so
    // one that passes through the origin is refused.
    let spelt = Path::new(&args[0]);
    let app = spelt
        .canonicalize()
        .map_err(|e| Refusal::new("toolchain.io", e))?;
    let origin = if location {
        args[1].clone()
    } else {
        std::path::absolute(&args[1])
            .map_err(|e| Refusal::new("toolchain.io", e))?
            .into_os_string()
            .into_string()
            .map_err(|_| Refusal::new("toolchain.argument-encoding", "use a UTF-8 origin path"))?
    };
    if args[split + 1] == "update" {
        let cache = Path::new(&args[2]);
        let origin = Path::new(&origin);
        let (update, check) = match &args[split + 2..] {
            [] => (
                update_in_cache_with_airgap(spelt, origin, cache, false, airgapped)?,
                false,
            ),
            [flag] if flag == "--check" => (
                update_in_cache_with_airgap(spelt, origin, cache, true, airgapped)?,
                true,
            ),
            [flag] if flag == "--core-only" => (
                update_core_in_cache_with_airgap(spelt, origin, cache, airgapped)?,
                false,
            ),
            _ => {
                return Err(Refusal::new(
                    "toolchain.usage",
                    "use APP ORIGIN CACHE -- update [--check | --core-only]",
                ))
            }
        };
        println!("{}", update.text());
        return Ok(i32::from(check && update.head_age_warning));
    }
    let f = Fetch {
        hash: pin(&app)?,
        origin,
        cache: std::path::absolute(&args[2])
            .map_err(|e| Refusal::new("toolchain.cache-invalid", e))?,
        target: TARGET.into(),
    };
    // Under `--verify` the one call compares the bytes, whatever the marker says.
    let installed = install_pinned(&f, spelt, verify_requested, airgapped)?;
    // The directories that were checked are the ones run from: the cache is named from
    // here on by the resolved path the entry was found or installed under.
    let directory = installed.directory;
    let f = Fetch {
        cache: directory.parent().expect("an entry is in its cache").into(),
        ..f
    };
    eprintln!("toolchain: fetched_bytes={}", installed.fetched_bytes);
    if installed.fetched_bytes == 0 {
        eprintln!("toolchain: using cached pin sha256:{}", f.hash);
    }
    let original_path = std::env::var_os("PATH").unwrap_or_default();
    let core = manifest(&directory)?;
    if core.component != Component::Core {
        return Err(Refusal::new(
            "toolchain.manifest-mismatch",
            "app.json must pin a core archive",
        ));
    }
    if verify_requested {
        for part in core.parts.values() {
            if f.cache
                .join(&part.sha256)
                .try_exists()
                .map_err(|e| Refusal::new("toolchain.io", e))?
            {
                let part = Fetch {
                    hash: part.sha256.clone(),
                    ..f.clone()
                };
                verify_part(&part, spelt)?;
            }
        }
    }
    let part_bins = part_directories(&f, &core).into_iter().map(|(name, root)| {
        let bin = match Component::from_part_name(&name) {
            Some(part @ (Component::Javascript | Component::ManagedRust)) => {
                Path::new(component_entry(part, TARGET))
                    .parent()
                    .expect("a host tool has a command directory")
            }
            _ => Path::new("bin"),
        };
        root.join(bin)
    });
    let paths = std::iter::once(directory.join("bin"))
        .chain(part_bins)
        .chain(std::env::split_paths(&original_path));
    let path = std::env::join_paths(paths).map_err(|e| Refusal::new("toolchain.io", e))?;
    let entry = directory.join(component_entry(Component::Core, TARGET));
    let mut command = Command::new(entry);
    if airgapped && !location {
        command.env(AIRGAPPED_ORIGIN, &f.origin);
    } else {
        command.env_remove(AIRGAPPED_ORIGIN);
    }
    command
        .args(&args[split + 1..])
        .env("EXACT_TOOLCHAIN_APP", &app)
        .current_dir(app)
        .env("PATH", path)
        .env("EXACT_TOOLCHAIN_ROOT", &directory)
        .env("EXACT_TOOLCHAIN_CACHE", &f.cache)
        .env("EXACT_TOOLCHAIN_ORIGIN", &f.origin);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(Refusal::new("toolchain.execute", command.exec()))
    }
    #[cfg(windows)]
    {
        let status = command
            .status()
            .map_err(|e| Refusal::new("toolchain.execute", e))?;
        status
            .code()
            .ok_or_else(|| Refusal::new("toolchain.execute", status))
    }
}
fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(3);
        }
    }
}
