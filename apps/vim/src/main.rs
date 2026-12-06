//! Interactive `exact-vim [file]` binary (LLP 1211 D9).

use exact_terminal::Mode;
use exact_vim::{buffer::Buffer, terminal_links, VimHost};
use std::path::PathBuf;

const PLAN_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/terminal.plan"));

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).map(PathBuf::from);
    let plan = exact_plan::Plan::decode_terminal(PLAN_BYTES)
        .map_err(|err| format!("decode apps/vim/terminal.plan: {err:?}"))?;
    #[cfg(unix)]
    let (cols, rows) = {
        let sz = exact_terminal::term::TerminalSize::query();
        (sz.cols, sz.rows)
    };
    #[cfg(not(unix))]
    let (cols, rows) = (100, 30);
    let vim = match path {
        Some(ref p) => VimHost::open_file(p, cols, rows)?,
        None => VimHost::new(Buffer::default(), cols, rows)?,
    };
    let mut host = terminal_links::boot(plan, "/", vim, (), Mode::Fullscreen, cols, rows)?;
    #[cfg(unix)]
    exact_terminal::term::run_interactive(&mut host)?;
    Ok(())
}
