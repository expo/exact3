//! `exact-tui-stub` — prebuilt standalone TypeScript + Contract TUI runtime (`ibex3` LLP 0016.001).
//!
//! Zero `contract` compiler and zero `ibex-compile` linked.
//! `exact-terminal` owns the TTY, signals, and frame painting; `ibex-standalone` runs in
//! embedded mode on a dedicated serial worker thread.

use exact_plan::Plan;
use exact_terminal::term::run_interactive;
#[cfg(all(unix, feature = "dev-reload"))]
use exact_terminal::term::run_interactive_with_driver;
use exact_terminal::{Host, Mode};
#[cfg(all(unix, feature = "dev-reload"))]
use exact_tui_stub::{DevReloadDriver, OverlayMode, ipc::ReloadSocket};
use exact_tui_stub::{TsWorkerBridge, WorkerConfig, wait_for_async_settle};
use ibex_standalone::trailer::{
    FLAG_NO_LOCKDOWN, FLAG_SNAPSHOT, FLAG_WEB_FETCH, read_embedded_payload,
};
use ibex_standalone::vfs::EmbeddedVfs;
use std::env;
use std::fs;
#[cfg(all(unix, feature = "dev-reload"))]
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::process;
use std::time::Duration;

fn parse_mode(s: &str) -> Mode {
    if s.trim().eq_ignore_ascii_case("inline") {
        Mode::Inline
    } else {
        Mode::Fullscreen
    }
}

#[cfg(all(unix, feature = "dev-reload"))]
struct DevReloadOpts {
    fd: RawFd,
    auto_reload: bool,
    overlay: OverlayMode,
}

#[cfg(not(all(unix, feature = "dev-reload")))]
struct DevReloadOpts;

#[allow(clippy::too_many_arguments)]
fn run_tui(
    plan_bytes: &[u8],
    ibc_bytes: Vec<u8>,
    is_snapshot: bool,
    vfs: EmbeddedVfs,
    mode: Mode,
    argv: Vec<String>,
    web_fetch: bool,
    lockdown: bool,
    headless_print: Option<(usize, usize)>,
    debug_log: bool,
    dev_reload: Option<DevReloadOpts>,
) -> i32 {
    let plan = match Plan::decode_terminal(plan_bytes) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("exact-tui-stub: invalid terminal.plan: {e:?}");
            return 2;
        }
    };

    #[cfg(all(unix, feature = "dev-reload"))]
    let hot_reload_enabled = dev_reload.is_some();
    #[cfg(not(all(unix, feature = "dev-reload")))]
    let hot_reload_enabled = {
        let _ = &dev_reload;
        false
    };

    #[cfg(all(unix, feature = "dev-reload"))]
    let initial_ibc_for_ring = if hot_reload_enabled {
        Some(ibc_bytes.clone())
    } else {
        None
    };

    let bridge = match TsWorkerBridge::spawn(WorkerConfig {
        plan: plan.clone(),
        ibc_bytes,
        is_snapshot,
        vfs,
        argv,
        web_fetch,
        lockdown,
        allow_piped_stdin: true,
        hot_reload_enabled,
        aot: None,
    }) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("exact-tui-stub: {e}");
            return 1;
        }
    };

    let (init_cols, init_rows) = headless_print.unwrap_or((80, 24));
    let mut host = match Host::boot(plan, "/", bridge, (), mode, init_cols, init_rows) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("exact-tui-stub: host init failed: {e}");
            return 1;
        }
    };

    if let Some((cols, rows)) = headless_print {
        if let Err(e) = wait_for_async_settle(&mut host, Duration::from_secs(5)) {
            eprintln!("exact-tui-stub: {e}");
            return 1;
        }
        let _ = host.resize(cols, rows);
        let _ = wait_for_async_settle(&mut host, Duration::from_secs(2));
        let staged = host.stage_frame();
        let text = staged.grid.text();
        print!("{text}");
        if !text.ends_with('\n') {
            println!();
        }
        if debug_log {
            for (is_err, line) in host.calls().take_captured_logs() {
                if is_err {
                    eprint!("[ts:err] {line}");
                } else {
                    eprint!("[ts:out] {line}");
                }
            }
        }
        return host.calls().exit_code();
    }

    #[cfg(all(unix, feature = "dev-reload"))]
    let loop_res = if let Some(opts) = dev_reload {
        match ReloadSocket::from_inherited_fd(opts.fd) {
            Ok(sock) => {
                let mut driver = DevReloadDriver::new(
                    sock,
                    plan_bytes.to_vec(),
                    initial_ibc_for_ring.unwrap_or_default(),
                    mode,
                    opts.auto_reload,
                    opts.overlay,
                );
                run_interactive_with_driver(&mut host, &mut driver)
            }
            Err(e) => {
                eprintln!("exact-tui-stub: invalid --reload-fd {}: {e}", opts.fd);
                return 2;
            }
        }
    } else {
        run_interactive(&mut host)
    };

    #[cfg(not(all(unix, feature = "dev-reload")))]
    let loop_res = run_interactive(&mut host);

    if let Err(e) = loop_res {
        eprintln!("exact-tui-stub: terminal loop error: {e}");
        return 1;
    }

    let code = host.calls().exit_code();
    if debug_log || code != 0 {
        for (is_err, line) in host.calls().take_captured_logs() {
            if is_err {
                eprint!("{line}");
            } else if debug_log {
                eprint!("[stdout] {line}");
            }
        }
    }
    code
}

fn parse_dims(raw: &str) -> Option<(usize, usize)> {
    let (c, r) = raw.split_once('x')?;
    Some((c.parse().ok()?, r.parse().ok()?))
}

fn main() {
    let exe_path = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("exact-tui-stub: cannot resolve current_exe: {e}");
            process::exit(2);
        }
    };
    let raw_args: Vec<String> = env::args().collect();

    // Check internal diagnostic flags (`--headless-print [CxR]`, `--debug-log`)
    let mut headless_print: Option<(usize, usize)> = None;
    let mut debug_log = false;
    let mut app_args: Vec<String> = Vec::new();
    let mut i = 1;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--headless-print" => {
                let dims = raw_args
                    .get(i + 1)
                    .and_then(|s| parse_dims(s))
                    .inspect(|_| {
                        i += 1;
                    })
                    .unwrap_or((80, 24));
                headless_print = Some(dims);
            }
            "--debug-log" => debug_log = true,
            _ => app_args.push(raw_args[i].clone()),
        }
        i += 1;
    }

    match read_embedded_payload(&exe_path) {
        Ok(Some(embedded)) => {
            let Some(plan_bytes) = embedded
                .vfs
                .read_file("/$ibex/terminal.plan")
                .map(|b| b.to_vec())
            else {
                eprintln!("exact-tui-stub: embedded binary missing `/$ibex/terminal.plan`");
                process::exit(2);
            };
            let mode = embedded
                .vfs
                .read_file("/$ibex/tui.mode")
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(parse_mode)
                .unwrap_or(Mode::Fullscreen);

            let exe_abs = exe_path.to_string_lossy().into_owned();
            let exe_argv0 = raw_args.first().cloned().unwrap_or_else(|| exe_abs.clone());
            let mut argv = Vec::with_capacity(app_args.len() + 2);
            argv.push(exe_argv0);
            argv.push(exe_abs);
            argv.extend(app_args);

            let no_lockdown = (embedded.flags & FLAG_NO_LOCKDOWN) != 0;
            let web_fetch = (embedded.flags & FLAG_WEB_FETCH) != 0;
            let is_snapshot = (embedded.flags & FLAG_SNAPSHOT) != 0;
            process::exit(run_tui(
                &plan_bytes,
                embedded.ibc_bytes,
                is_snapshot,
                embedded.vfs,
                mode,
                argv,
                web_fetch,
                !no_lockdown,
                headless_print,
                debug_log,
                None,
            ));
        }
        Ok(None) => {}
        Err(e) => {
            eprintln!("exact-tui-stub: {e}");
            process::exit(2);
        }
    }

    // Direct dev invocation: exact-tui-stub [--mode fullscreen|inline] [--reload-fd <fd>] [--reload auto|manual] [--overlay auto|errors-only|off] <terminal.plan> <app.ibc> [args...]
    let mut mode = Mode::Fullscreen;
    #[cfg(all(unix, feature = "dev-reload"))]
    let mut reload_fd: Option<RawFd> = None;
    #[cfg(all(unix, feature = "dev-reload"))]
    let mut auto_reload = true;
    #[cfg(all(unix, feature = "dev-reload"))]
    let mut overlay = OverlayMode::Auto;
    let mut idx = 0;
    while idx < app_args.len() {
        match app_args[idx].as_str() {
            "--mode" => {
                idx += 1;
                if let Some(m) = app_args.get(idx) {
                    mode = parse_mode(m);
                }
                idx += 1;
            }
            #[cfg(all(unix, feature = "dev-reload"))]
            "--reload-fd" => {
                idx += 1;
                match app_args.get(idx).and_then(|s| s.parse::<RawFd>().ok()) {
                    Some(fd) => reload_fd = Some(fd),
                    None => {
                        eprintln!(
                            "exact-tui-stub: --reload-fd requires an integer file descriptor"
                        );
                        process::exit(2);
                    }
                }
                idx += 1;
            }
            #[cfg(all(unix, feature = "dev-reload"))]
            "--reload" => {
                idx += 1;
                if let Some(m) = app_args.get(idx) {
                    auto_reload = !m.trim().eq_ignore_ascii_case("manual");
                }
                idx += 1;
            }
            #[cfg(all(unix, feature = "dev-reload"))]
            "--overlay" => {
                idx += 1;
                match app_args.get(idx).map(|s| OverlayMode::parse_strict(s)) {
                    Some(Ok(m)) => overlay = m,
                    Some(Err(e)) => {
                        eprintln!("exact-tui-stub: {e}");
                        process::exit(2);
                    }
                    None => {
                        eprintln!("exact-tui-stub: --overlay requires auto, errors-only, or off");
                        process::exit(2);
                    }
                }
                idx += 1;
            }
            "-h" | "--help" => {
                eprintln!(
                    "Usage: exact-tui-stub [--mode fullscreen|inline] [--headless-print [CxR]] [--debug-log] <terminal.plan> <app.ibc> [args...]"
                );
                process::exit(0);
            }
            _ => break,
        }
    }
    if idx + 1 >= app_args.len() {
        eprintln!(
            "Usage: exact-tui-stub [--mode fullscreen|inline] [--headless-print [CxR]] <terminal.plan> <app.ibc> [args...]"
        );
        process::exit(2);
    }
    let plan_path = PathBuf::from(&app_args[idx]);
    let ibc_path = PathBuf::from(&app_args[idx + 1]);
    let plan_bytes = match fs::read(&plan_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("exact-tui-stub: read {}: {e}", plan_path.display());
            process::exit(2);
        }
    };
    let ibc_bytes = match fs::read(&ibc_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("exact-tui-stub: read {}: {e}", ibc_path.display());
            process::exit(2);
        }
    };
    let mut argv = vec![raw_args[0].clone(), ibc_path.to_string_lossy().into_owned()];
    argv.extend(app_args.into_iter().skip(idx + 2));

    #[cfg(all(unix, feature = "dev-reload"))]
    let dev_reload = reload_fd.map(|fd| DevReloadOpts {
        fd,
        auto_reload,
        overlay,
    });
    #[cfg(not(all(unix, feature = "dev-reload")))]
    let dev_reload: Option<DevReloadOpts> = None;

    process::exit(run_tui(
        &plan_bytes,
        ibc_bytes,
        false,
        EmbeddedVfs::new(),
        mode,
        argv,
        true,
        true,
        headless_print,
        debug_log,
        dev_reload,
    ));
}
