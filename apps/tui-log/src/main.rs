//! Interactive `tui-log [--fullscreen] [file.log]` structured log tailer.

use exact_terminal::Mode;
use std::path::PathBuf;
use tui_log::{terminal_links, LogData, Options};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fullscreen = args.iter().any(|a| a == "--fullscreen" || a == "-f");
    let file = args.iter().find(|a| !a.starts_with('-')).map(PathBuf::from);
    let mode = if fullscreen {
        Mode::Fullscreen
    } else {
        Mode::Inline
    };
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES)
        .map_err(|err| format!("decode apps/tui-log/terminal.plan: {err:?}"))?;
    #[cfg(unix)]
    let (cols, rows) = {
        let sz = exact_terminal::term::TerminalSize::query();
        (sz.cols, sz.rows)
    };
    #[cfg(not(unix))]
    let (cols, rows) = (100, 30);
    let tick = file.is_none();
    let options = Options { file, tick: false };
    let data = LogData::new(options);
    data.set_viewport(cols, rows);
    data.set_auto_tick(tick);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), mode, cols, rows)?;
    #[cfg(unix)]
    exact_terminal::term::run_interactive(&mut host)?;
    Ok(())
}
