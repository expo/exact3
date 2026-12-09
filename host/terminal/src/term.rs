//! Interactive terminal loop, synchronized output, and Unix raw-mode lifecycle
//! (LLP 1211 D6).

#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::{run_interactive, run_interactive_with_driver, InteractiveDriver, TerminalSize};
