//! `tui-git [repo-path]` — interactive split-pane Git status, diff, and log TUI.

use exact_terminal::Mode;
use tui_git::{terminal_links, GitTui};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let target = std::env::args().nth(1).unwrap_or_else(|| {
        std::env::current_dir()
            .unwrap_or_else(|_| ".".into())
            .to_string_lossy()
            .into_owned()
    });
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES)
        .map_err(|err| format!("decode apps/tui-git/terminal.plan: {err:?}"))?;
    #[cfg(unix)]
    let (cols, rows) = {
        let sz = exact_terminal::term::TerminalSize::query();
        (sz.cols, sz.rows)
    };
    #[cfg(not(unix))]
    let (cols, rows) = (100, 30);
    let mut host = terminal_links::boot(
        plan,
        "/",
        GitTui::starting_at(target),
        (),
        Mode::Fullscreen,
        cols,
        rows,
    )?;
    #[cfg(unix)]
    exact_terminal::term::run_interactive(&mut host)?;
    Ok(())
}
