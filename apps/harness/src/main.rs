//! Interactive `harness [--fullscreen]` coding-agent terminal binary (LLP 1211 D7).

use exact_terminal::Mode;
use harness_terminal::{terminal_links, HarnessData, Options};

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let fullscreen = std::env::args().any(|a| a == "--fullscreen" || a == "-f");
    let mode = if fullscreen {
        Mode::Fullscreen
    } else {
        Mode::Inline
    };
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES)
        .map_err(|err| format!("decode apps/harness/terminal.plan: {err:?}"))?;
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
        HarnessData::new(Options::default()),
        (),
        mode,
        cols,
        rows,
    )?;
    #[cfg(unix)]
    exact_terminal::term::run_interactive(&mut host)?;
    Ok(())
}
