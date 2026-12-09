//! `exact-tui-build` — single-file TypeScript + Contract TUI packager & live-reload dev runner
//! (`ibex3` LLP 0016.001, `LLP 1211.003`).
//!
//! Commands:
//! - `exact-tui-build [build] <terminal.contract> <app.ts> -o <out-bin> [--mode fullscreen|inline]
//!     [--profile auto|cli|net] [--target <triple>] [--stub <path>] [--embed <src>[=<mount>]]...
//!     [--emit-dts <app.contract.d.ts>] [--snapshot] [--no-gzip] [--no-minify] [--no-lockdown]`
//! - `exact-tui-build dev <terminal.contract> <app.ts> [--mode fullscreen|inline]
//!     [--profile auto|cli|net] [--stub <path>] [--emit-dts <path>]
//!     [--debounce-ms <ms>] [--reload auto|manual] [--overlay auto|errors-only|off]
//!     [--no-watch] [-- <app-args...>]`

use exact_tui_stub::OverlayMode;
#[cfg(unix)]
use exact_tui_stub::supervisor::{DevSupervisorOpts, emit_dts_atomic, run_dev_supervisor};
use ibex_standalone::bundler::{BundlerMode, StubProfile, compile_entry, detect_stub_format};
use ibex_standalone::cli_host::{CliHostHandle, install_cli_host_with_profile, set_embedded_vfs};
use ibex_standalone::trailer::{
    FLAG_CRYPTO, FLAG_NET, FLAG_NO_LOCKDOWN, FLAG_SNAPSHOT, FLAG_WEB_FETCH, append_payload_with_vfs,
};
use ibex_standalone::vfs::EmbeddedVfs;
use ibex_vm::object::put_own_prop_unchecked;
use ibex_vm::{Vm, VmConfig, save_snapshot};
use std::env;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

struct BuildOpts {
    dev_mode: bool,
    dev_args: Vec<String>,
    contract_path: PathBuf,
    ts_entry: PathBuf,
    output: Option<PathBuf>,
    mode: String,
    profile: StubProfile,
    target: Option<String>,
    bundler: BundlerMode,
    stub: Option<PathBuf>,
    embeds: Vec<(PathBuf, Option<String>)>,
    emit_dts: Option<PathBuf>,
    snapshot: bool,
    gzip: bool,
    minify: bool,
    no_lockdown: bool,
    debounce_ms: u64,
    auto_reload: bool,
    overlay: OverlayMode,
    watch: bool,
    extra_watch_paths: Vec<PathBuf>,
    kernels: Vec<(String, PathBuf)>,
}

fn usage() -> &'static str {
    "Usage:\n  exact-tui-build [build] <terminal.contract> <app.ts> -o <out-bin> [--mode fullscreen|inline] [--profile auto|cli|net] [--target <target>] [--stub <path>] [--embed <src>[=<mount>]]... [--emit-dts <path>] [--snapshot] [--no-gzip] [--no-minify] [--no-lockdown]\n  exact-tui-build dev <terminal.contract> <app.ts> [--mode fullscreen|inline] [--profile auto|cli|net] [--stub <path>] [--emit-dts <path>] [--debounce-ms <ms>] [--reload auto|manual] [--overlay auto|errors-only|off] [--watch <path>]... [--kernel <name>=<path.ibx.ts>]... [--no-watch] [-- <app-args...>]"
}

fn parse_embed_spec(raw: &str) -> (PathBuf, Option<String>) {
    if let Some((src, mount)) = raw.split_once('=') {
        (PathBuf::from(src), Some(mount.to_string()))
    } else {
        (PathBuf::from(raw), None)
    }
}

fn parse_args() -> Result<BuildOpts, String> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mut dev_mode = false;
    match args.first().map(String::as_str) {
        Some("dev") => {
            dev_mode = true;
            args.remove(0);
        }
        Some("build") => {
            args.remove(0);
        }
        _ => {}
    }

    let mut positional: Vec<PathBuf> = Vec::new();
    let mut dev_args: Vec<String> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut mode = "fullscreen".to_string();
    let mut profile = StubProfile::Auto;
    let mut target: Option<String> = None;
    let mut bundler = BundlerMode::Auto;
    let mut stub: Option<PathBuf> = None;
    let mut embeds = Vec::new();
    let mut emit_dts: Option<PathBuf> = None;
    let mut snapshot = false;
    let mut gzip = true;
    let mut minify = !dev_mode;
    let mut no_lockdown = false;
    let mut debounce_ms: u64 = 80;
    let mut auto_reload = true;
    let mut overlay = OverlayMode::Auto;
    let mut watch = true;
    let mut extra_watch_paths = Vec::new();
    let mut kernels: Vec<(String, PathBuf)> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if dev_mode && arg == "--" {
            dev_args.extend(args[i + 1..].iter().cloned());
            break;
        }
        match arg {
            "-h" | "--help" => {
                println!("{}", usage());
                process::exit(0);
            }
            "-o" | "--outfile" => {
                i += 1;
                let v = args.get(i).ok_or("-o requires a path")?;
                output = Some(PathBuf::from(v));
            }
            "--mode" => {
                i += 1;
                let v = args.get(i).ok_or("--mode requires fullscreen or inline")?;
                if v != "fullscreen" && v != "inline" {
                    return Err(format!(
                        "invalid --mode {v:?}: expected fullscreen or inline"
                    ));
                }
                mode = v.clone();
            }
            "--profile" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--profile requires auto|cli|crypto|net")?;
                profile = StubProfile::parse(v)?;
            }
            "--target" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--target requires a target name (e.g. linux-x64, macos-arm64)")?;
                target = Some(v.clone());
            }
            "--bundler" => {
                i += 1;
                let v = args.get(i).ok_or("--bundler requires auto|native|bun")?;
                bundler = BundlerMode::parse(v)?;
            }
            "--stub" => {
                i += 1;
                let v = args.get(i).ok_or("--stub requires a path")?;
                stub = Some(PathBuf::from(v));
            }
            "--embed" => {
                i += 1;
                let v = args.get(i).ok_or("--embed requires <src>[=<mount>]")?;
                embeds.push(parse_embed_spec(v));
            }
            "--emit-dts" => {
                i += 1;
                let v = args.get(i).ok_or("--emit-dts requires a path")?;
                emit_dts = Some(PathBuf::from(v));
            }
            "--debounce-ms" => {
                i += 1;
                let v = args.get(i).ok_or("--debounce-ms requires an integer")?;
                debounce_ms = v
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --debounce-ms {v:?}"))?;
            }
            "--reload" => {
                i += 1;
                let v = args.get(i).ok_or("--reload requires auto or manual")?;
                match v.as_str() {
                    "auto" => auto_reload = true,
                    "manual" => auto_reload = false,
                    _ => return Err(format!("invalid --reload {v:?}: expected auto or manual")),
                }
            }
            "--overlay" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--overlay requires auto, errors-only, or off")?;
                overlay = OverlayMode::parse_strict(v)?;
            }
            "--watch" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--watch requires a file or directory path")?;
                extra_watch_paths.push(PathBuf::from(v));
            }
            "--kernel" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or("--kernel requires <name>=<path.ibx.ts>")?;
                let (name, path_str) = raw.split_once('=').ok_or_else(|| {
                    format!("invalid --kernel {raw:?}: expected <name>=<path.ibx.ts>")
                })?;
                let name = name.trim();
                if name.is_empty() {
                    return Err(format!(
                        "invalid --kernel {raw:?}: kernel name cannot be empty"
                    ));
                }
                if kernels.iter().any(|(n, _)| n == name) {
                    return Err(format!("duplicate --kernel name `{name}`"));
                }
                let p = PathBuf::from(path_str);
                if !p.is_file() {
                    return Err(format!(
                        "--kernel `{name}` file does not exist: {}",
                        p.display()
                    ));
                }
                kernels.push((name.to_string(), p));
            }
            "--no-watch" => watch = false,
            "--snapshot" => snapshot = true,
            "--no-gzip" => gzip = false,
            "--no-minify" => minify = false,
            "--no-lockdown" => no_lockdown = true,
            flag if flag.starts_with('-') => return Err(format!("unknown flag {flag:?}")),
            pos => positional.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if positional.len() != 2 {
        return Err("expected <terminal.contract> and <app.ts>".into());
    }
    if !dev_mode && output.is_none() {
        return Err("missing -o <out-bin>".into());
    }
    if !dev_mode && !kernels.is_empty() {
        return Err("--kernel is only supported in `exact-tui-build dev` mode".into());
    }
    if dev_mode && !watch && !kernels.is_empty() {
        return Err("--kernel cannot be combined with --no-watch".into());
    }
    Ok(BuildOpts {
        dev_mode,
        dev_args,
        contract_path: positional.remove(0),
        ts_entry: positional.remove(0),
        output,
        mode,
        profile,
        target,
        bundler,
        stub,
        embeds,
        emit_dts,
        snapshot,
        gzip,
        minify,
        no_lockdown,
        debounce_ms,
        auto_reload,
        overlay,
        watch,
        extra_watch_paths,
        kernels,
    })
}

fn locate_tui_stub(
    explicit: Option<PathBuf>,
    profile: StubProfile,
    target: Option<&str>,
    prefer_dev: bool,
) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("specified --stub does not exist: {}", p.display()));
    }
    if let Ok(env_p) = env::var("EXACT_TUI_STUB") {
        let p = PathBuf::from(env_p);
        if p.is_file() {
            return Ok(p);
        }
    }
    let want_net = profile == StubProfile::Net;
    let (preferred, fallbacks): (&str, &[&str]) = if prefer_dev {
        if want_net {
            (
                "exact-tui-stub-dev-net",
                &[
                    "exact-tui-stub-dev-net",
                    "exact-tui-stub-dev",
                    "exact-tui-stub-net",
                    "exact-tui-stub",
                ],
            )
        } else {
            (
                "exact-tui-stub-dev",
                &[
                    "exact-tui-stub-dev",
                    "exact-tui-stub-dev-net",
                    "exact-tui-stub",
                    "exact-tui-stub-net",
                ],
            )
        }
    } else if want_net {
        (
            "exact-tui-stub-net",
            &["exact-tui-stub-net", "exact-tui-stub"],
        )
    } else {
        ("exact-tui-stub", &["exact-tui-stub", "exact-tui-stub-net"])
    };

    let mut dirs = Vec::new();
    if let Ok(stubs_dir) = env::var("EXACT_TUI_STUBS_DIR").or_else(|_| env::var("IBEX_STUBS_DIR")) {
        let base = PathBuf::from(stubs_dir);
        if let Some(t) = target {
            dirs.push(base.join(t));
        }
        dirs.push(base);
    }
    if let Ok(home) = env::var("HOME") {
        let base = PathBuf::from(home).join(".ibex").join("stubs");
        if let Some(t) = target {
            dirs.push(base.join(t));
        }
    }
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if let Some(t) = target {
            dirs.push(dir.join("stubs").join(t));
            if let Some(target_dir) = dir.parent() {
                dirs.push(target_dir.join(t).join("release-size"));
                dirs.push(target_dir.join("release-size").join(t));
            }
        } else {
            dirs.push(dir.to_path_buf());
            if let Some(target_dir) = dir.parent() {
                dirs.push(target_dir.join("release-size"));
                dirs.push(target_dir.join("release"));
                dirs.push(target_dir.join("debug"));
            }
        }
    }
    if let Some(t) = target {
        dirs.push(PathBuf::from("target/release-size").join(t));
        dirs.push(PathBuf::from("host/tui-stub/target/release-size").join(t));
    } else {
        dirs.push(PathBuf::from("target/release-size"));
        dirs.push(PathBuf::from("target/release"));
        dirs.push(PathBuf::from("host/tui-stub/target/release-size"));
        dirs.push(PathBuf::from("host/tui-stub/target/release"));
    }

    for name in fallbacks {
        for dir in &dirs {
            let cand = dir.join(name);
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    let hint = match target {
        Some(t) => format!(
            "could not locate prebuilt `{preferred}` for target `{t}`; place it under `$EXACT_TUI_STUBS_DIR/{t}/{preferred}` or pass `--stub <path>`"
        ),
        None => format!(
            "could not locate prebuilt `{preferred}`; run `./host/tui-stub/build-stubs.sh` or pass `--stub <path>`"
        ),
    };
    Err(hint)
}

fn emit_dts_file(plan: &exact_plan::Plan, path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        emit_dts_atomic(plan, path)
    }
    #[cfg(not(unix))]
    {
        let dts = contract::typescript(plan)?;
        std::fs::write(path, dts).map_err(|e| format!("failed to write {}: {e}", path.display()))
    }
}

fn main() {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("exact-tui-build: {e}\n{}", usage());
            process::exit(2);
        }
    };

    // Live-reloading dev supervisor mode (`LLP 1211.003` D1, D2).
    #[cfg(unix)]
    if opts.dev_mode {
        // Default dev `--profile auto` to `Net` so adding `fetch`/`WebSocket` live never
        // requires restarting the stub.
        let dev_profile = match opts.profile {
            StubProfile::Auto => StubProfile::Net,
            other => other,
        };
        let stub_path = match locate_tui_stub(opts.stub, dev_profile, opts.target.as_deref(), true)
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("exact-tui-build dev: {e}");
                process::exit(2);
            }
        };
        let code = run_dev_supervisor(DevSupervisorOpts {
            contract_path: opts.contract_path,
            ts_entry: opts.ts_entry,
            stub_path,
            mode: opts.mode,
            bundler: opts.bundler,
            minify: opts.minify,
            emit_dts: opts.emit_dts,
            debounce_ms: opts.debounce_ms,
            auto_reload: opts.auto_reload,
            overlay: opts.overlay,
            watch: opts.watch,
            extra_watch_paths: opts.extra_watch_paths,
            kernels: opts.kernels,
            dev_args: opts.dev_args,
        });
        process::exit(code);
    }

    let t_total = Instant::now();

    // 1. Compile terminal.contract -> Format 6 Plan
    let t_contract = Instant::now();
    let plan = match contract::compile_path_terminal(&opts.contract_path) {
        Ok(p) => p,
        Err(errs) => {
            eprintln!(
                "exact-tui-build: failed to compile {}:",
                opts.contract_path.display()
            );
            for err in errs {
                eprintln!("  {err:?}");
            }
            process::exit(1);
        }
    };
    let plan_bytes = plan.encode();
    if let Some(ref dts_path) = opts.emit_dts
        && let Err(e) = emit_dts_file(&plan, dts_path)
    {
        eprintln!("exact-tui-build: {e}");
        process::exit(1);
    }
    let contract_ms = t_contract.elapsed().as_secs_f64() * 1000.0;

    // 2. Bundle & compile TS -> .ibc (multi-file zero-bun Oxc resolver first, Bun.build fallback for npm)
    let compiled = match compile_entry(&opts.ts_entry, opts.minify, opts.bundler, true) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("exact-tui-build: {e}");
            process::exit(1);
        }
    };
    let bundle_ms = compiled.bundle_ms;
    let bundler_used = compiled.bundler_used;
    let used_node = compiled.used_node;
    let ibc_bytes = compiled.ibc_bytes;
    let mut compile_ms = compiled.compile_ms;

    let uses_tui_serve =
        std::fs::read_to_string(&opts.ts_entry).is_ok_and(|src| src.contains("tui.serve"));
    let chosen_profile = match opts.profile {
        StubProfile::Auto => {
            if uses_tui_serve
                || matches!(
                    compiled.required_profile,
                    StubProfile::Net | StubProfile::Sqlite
                )
            {
                StubProfile::Net
            } else {
                StubProfile::Crypto
            }
        }
        other => other,
    };

    let stub_path = match locate_tui_stub(opts.stub, chosen_profile, opts.target.as_deref(), false)
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("exact-tui-build: {e}");
            process::exit(2);
        }
    };
    let stub_fmt = detect_stub_format(&stub_path);

    let t_snap = Instant::now();

    // 4. Pack terminal.plan + tui.mode + user --embed files into EmbeddedVfs
    let mut vfs = EmbeddedVfs::new();
    vfs.insert_file("/$ibex/terminal.plan", plan_bytes);
    vfs.insert_file("/$ibex/tui.mode", opts.mode.as_bytes().to_vec());
    for (src_path, mount_opt) in &opts.embeds {
        let mount = match mount_opt {
            Some(m) if m.starts_with('/') => m.clone(),
            Some(m) => format!("/$ibex/{m}"),
            None => {
                let base = src_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "assets".to_string());
                format!("/$ibex/{base}")
            }
        };
        if let Err(e) = vfs.add_host_path(src_path, &mount) {
            eprintln!("exact-tui-build: {e}");
            process::exit(1);
        }
    }

    // Optional --snapshot: capture post-init IBS0 heap snapshot with module namespace preserved
    let payload_bytes = if opts.snapshot {
        set_embedded_vfs(vfs.clone());
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap_or_else(|e| {
            eprintln!("exact-tui-build: snapshot VM init failed: {e}");
            process::exit(1);
        });
        if let Err(e) =
            install_cli_host_with_profile(&mut vm, Vec::new(), true, true, !opts.no_lockdown)
        {
            eprintln!("exact-tui-build: snapshot host init failed: {e}");
            process::exit(1);
        }
        let a_snap = vm.roots.atoms.intern("__ibex_snapshotting");
        let g = vm.roots.intrinsics.global_obj;
        let _ = put_own_prop_unchecked(&mut vm, g, a_snap, ibex_value::Value::from_bool(true));
        let ns = vm.run_module(ibc_bytes).unwrap_or_else(|e| {
            eprintln!("exact-tui-build: snapshot module init failed: {e}");
            process::exit(1);
        });
        let r_ns = vm.push_root(ns);
        let g = vm.roots.intrinsics.global_obj;
        let _ = put_own_prop_unchecked(&mut vm, g, a_snap, ibex_value::Value::from_bool(false));
        let a_ns = vm.roots.atoms.intern("__ibex_tui_ns");
        let ns_live = vm.root_at(r_ns);
        if put_own_prop_unchecked(&mut vm, g, a_ns, ns_live).is_err() {
            eprintln!("exact-tui-build: OOM registering __ibex_tui_ns");
            process::exit(1);
        }
        vm.pop_roots(r_ns);
        if let Err(e) = CliHostHandle::check_snapshot_clean() {
            eprintln!("exact-tui-build: {e}");
            process::exit(1);
        }
        save_snapshot(&mut vm).unwrap_or_else(|e| {
            eprintln!("exact-tui-build: save_snapshot failed: {e}");
            process::exit(1);
        })
    } else {
        ibc_bytes
    };
    if opts.snapshot {
        compile_ms += t_snap.elapsed().as_secs_f64() * 1000.0;
    }

    let t_pkg = Instant::now();
    let mut flags = FLAG_WEB_FETCH | FLAG_CRYPTO;
    if opts.no_lockdown {
        flags |= FLAG_NO_LOCKDOWN;
    }
    if opts.snapshot {
        flags |= FLAG_SNAPSHOT;
    }
    if chosen_profile == StubProfile::Net {
        flags |= FLAG_NET;
    }

    let output_path = opts.output.unwrap();
    let stats = match append_payload_with_vfs(
        &stub_path,
        &output_path,
        &payload_bytes,
        Some(&vfs),
        opts.gzip,
        flags,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("exact-tui-build: {e}");
            process::exit(1);
        }
    };
    let pkg_ms = t_pkg.elapsed().as_secs_f64() * 1000.0;
    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;

    println!(
        "Built {} ({:.2} MiB, {}, mode={}, profile={}, bundler={}{}) in {:.0} ms [contract {:.0} ms, bundle {:.0} ms, compile {:.0} ms, package {:.0} ms]",
        output_path.display(),
        stats.final_binary_bytes as f64 / (1024.0 * 1024.0),
        stub_fmt,
        opts.mode,
        chosen_profile.as_str(),
        bundler_used,
        if opts.snapshot { ", snapshot" } else { "" },
        total_ms,
        contract_ms,
        bundle_ms,
        compile_ms,
        pkg_ms
    );
    println!(
        "  stub: {} ({:.2} MiB) | bundle: {:.1} KiB | vfs: {} file(s) | stored: {:.1} KiB ({})",
        stub_path.file_name().unwrap_or_default().to_string_lossy(),
        stats.stub_bytes as f64 / (1024.0 * 1024.0),
        compiled.total_source_bytes as f64 / 1024.0,
        vfs.len(),
        stats.stored_payload_bytes as f64 / 1024.0,
        if stats.gzip { "gzip" } else { "raw" },
    );
    if !used_node.is_empty() {
        println!("  node:* imports: {}", used_node.join(", "));
    }
}
