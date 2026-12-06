//! Interactive PSX DOOM Fire full-screen terminal app over `exact-terminal`.

use exact_terminal::Mode;
use tui_fire::{terminal_links, FireHost};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES)
        .map_err(|err| format!("decode apps/tui-fire/terminal.plan: {err:?}"))?;
    #[cfg(unix)]
    let (cols, rows) = {
        let sz = exact_terminal::term::TerminalSize::query();
        (sz.cols, sz.rows)
    };
    #[cfg(not(unix))]
    let (cols, rows) = (100, 30);

    let data = FireHost::live(cols, rows);
    let mut host = terminal_links::boot(plan, "/", data, (), Mode::Fullscreen, cols, rows)?;
    #[cfg(unix)]
    exact_terminal::term::run_interactive(&mut host)?;
    Ok(())
}
