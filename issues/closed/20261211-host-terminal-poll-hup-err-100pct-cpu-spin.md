# `host/terminal` `run_interactive_with_driver` busy-spins at 100% CPU forever on `stdin`/`wake_fd` `POLLHUP`/`POLLERR`

**Status:** Closed
**Systems:** host/terminal (`src/term/unix.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Consolidated `poll()` handling in `poll_fds` (`host/terminal/src/term/unix.rs`) so `in_fd` checks `IN | HUP | ERR` (exiting cleanly on EOF/read error and restoring termios via `RawGuard`) and `wfd` stops being polled once `HUP | ERR` is reported. Added a unit regression using Unix socket pairs in `term/unix.rs`.
**Severity:** P1
**Related:** LLP 1184 (lost wakeups and stalled pumps; unbounded CPU spin; asymmetric pairs)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `host/terminal/src/term/unix.rs:527-595`, `fds[0]` (`in_fd`) and `fds[1]` (`wfd`) check only `.contains(PollFlags::IN)` (unlike `extra_fd` at lines `529, 573`, which checks `intersects(IN | HUP | ERR)`). On Linux, when a controlling PTY disconnects or a stdin pipe closes with no buffered bytes (or the wake pipe write end closes), `poll()` immediately returns `Ok(1)` with `POLLHUP` set and `POLLIN` clear.

### Reachable trigger
1. Run an interactive terminal app (`run_interactive_with_driver`) with stdin redirected from a closed pipe, or disconnect the controlling PTY / terminal emulator window while the app is idle.

### Actual vs. expected
- **Actual:** `stdin_ready` remains `false`, the `read() == 0` EOF exit at `unix.rs:619` is never reached, and the event loop spins `poll()` -> `settle()` at 100% CPU indefinitely without exiting or restoring termios.
- **Expected:** Check `intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)` on `in_fd` so EOF/hangup exits cleanly and restores termios, and handle `HUP`/`ERR` on `wfd`.
