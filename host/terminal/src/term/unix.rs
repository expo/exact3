//! Unix interactive raw-mode terminal loop over `rustix` + `signal-hook` (LLP 1211 D6).
//!
//! Guarantees clean terminal restoration (cooked mode, show cursor, disable mouse/paste,
//! leave alternate screen) on normal exit and panic via RAII guard.

use crate::color::ColorDepth;
use crate::grid::Grid;
use crate::host::{After, CallHandler, Host, HttpHandler, Mode};
use crate::image::Protocol;
use crate::inline::Inline;
use crate::keys::{Decoder, Key, TermInput};
use exact_core_engine::{CoreEngine, DataPath};
use rustix::event::{poll, PollFd, PollFlags};
use rustix::termios::{self, InputModes, LocalModes, OptionalActions, Termios};
use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsFd, BorrowedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Extension hook for `run_interactive_with_driver` (LLP 1211.003 D1, D4, D7, D8).
///
/// The shipping `()` implementation is a zero-cost no-op so production binaries link no
/// dev-reload code and install no `SIGUSR2` handler.
pub trait InteractiveDriver<
    C: CallHandler,
    H: HttpHandler,
    const DATA: bool = true,
    const EDITS: bool = true,
    const ROUTES: bool = true,
    const SELECT: u32 = { u32::MAX },
>
{
    /// Whether the terminal loop should register `SIGUSR2` for emergency rollback.
    fn wants_sigusr2(&self) -> bool {
        false
    }

    /// Optional extra non-blocking fd to multiplex into `poll()`, paired with `want_write`.
    fn extra_fd(&self) -> Option<(RawFd, bool)> {
        None
    }

    /// Invoked when `extra_fd` becomes readable, writable, or closed.
    fn on_extra_fd(
        &mut self,
        _host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        _readable: bool,
        _writable: bool,
        _inline: Option<&mut Inline>,
        _in_interaction: bool,
    ) {
    }

    /// Invoked each loop turn before painting (after `wake_fd` or timeout) so drivers can
    /// drain worker events, advance probation timers, and commit deferred reloads.
    fn on_tick(
        &mut self,
        _host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        _inline: Option<&mut Inline>,
        _in_interaction: bool,
    ) {
    }

    /// Intercept a decoded key before the application receives it. Return `true` to consume.
    fn intercept_key(
        &mut self,
        _host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        _key: &Key,
        _inline: Option<&mut Inline>,
    ) -> bool {
        false
    }

    /// Invoked when `SIGUSR2` arrives (only registered when `wants_sigusr2()` is `true`).
    fn on_sigusr2(
        &mut self,
        _host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        _inline: Option<&mut Inline>,
    ) {
    }

    /// Earliest wall-clock deadline the driver needs woken for, if any.
    fn next_deadline(&self) -> Option<Instant> {
        None
    }

    /// Optional host-rendered overlay grid and monotonic generation counter.
    fn overlay(&self, _cols: usize, _rows: usize, _mode: Mode) -> Option<(Grid, u64)> {
        None
    }
}

impl<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    > InteractiveDriver<C, H, DATA, EDITS, ROUTES, SELECT> for ()
{
}

/// RAII guard unregistering `signal_hook` handlers on exit (P12: zero leaked global hooks).
struct SigGuard {
    ids: Vec<signal_hook::SigId>,
}

impl SigGuard {
    fn new() -> Self {
        Self { ids: Vec::new() }
    }

    fn register(&mut self, sig: libc::c_int, flag: Arc<AtomicBool>) {
        if let Ok(id) = signal_hook::flag::register(sig, flag) {
            self.ids.push(id);
        }
    }
}

impl Drop for SigGuard {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

/// Terminal dimensions in cells and per-cell pixel metrics (`TIOCGWINSZ`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: usize,
    pub rows: usize,
    pub cell_px_w: u16,
    pub cell_px_h: u16,
}

impl TerminalSize {
    pub fn query() -> Self {
        let ws = rustix::termios::tcgetwinsize(io::stdout().as_fd()).ok();
        let cols = ws.map_or(80, |w| usize::from(w.ws_col).max(1));
        let rows = ws.map_or(24, |w| usize::from(w.ws_row).max(1));
        let (cell_px_w, cell_px_h) = ws
            .filter(|w| w.ws_xpixel > 0 && w.ws_ypixel > 0 && w.ws_col > 0 && w.ws_row > 0)
            .map_or((8, 16), |w| {
                (
                    (w.ws_xpixel / w.ws_col).max(1),
                    (w.ws_ypixel / w.ws_row).max(1),
                )
            });
        Self {
            cols,
            rows,
            cell_px_w,
            cell_px_h,
        }
    }
}

struct RawGuard {
    tty_fd: Option<File>,
    orig: Termios,
    alt_screen: bool,
}

impl RawGuard {
    fn enter(mode: Mode, tty_file: Option<&File>) -> io::Result<Self> {
        let stdin = io::stdin();
        let fd = match tty_file {
            Some(f) => f.as_fd(),
            None => stdin.as_fd(),
        };
        let orig = termios::tcgetattr(fd)?;
        let mut raw = orig.clone();
        raw.input_modes &= !(InputModes::IXON | InputModes::ICRNL);
        raw.local_modes &=
            !(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG | LocalModes::IEXTEN);
        termios::tcsetattr(fd, OptionalActions::Now, &raw)?;

        let alt_screen = mode == Mode::Fullscreen;
        let mut out = io::stdout().lock();
        if alt_screen {
            out.write_all(b"\x1b[?1049h\x1b[2J\x1b[H")?;
        }
        if alt_screen {
            out.write_all(b"\x1b[?2004h\x1b[?1000h\x1b[?1006h\x1b[>1u")?;
        } else {
            out.write_all(b"\x1b[?2004h\x1b[>1u")?;
        }
        out.flush()?;
        let tty_fd = tty_file.and_then(|f| f.try_clone().ok());
        Ok(Self {
            tty_fd,
            orig,
            alt_screen,
        })
    }
}

impl Drop for RawGuard {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[<u\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[0 q\x1b[?25h\x1b[0m");
        if self.alt_screen {
            let _ = out.write_all(b"\x1b[?1049l");
        }
        let _ = out.flush();
        let stdin = io::stdin();
        let fd = match &self.tty_fd {
            Some(f) => f.as_fd(),
            None => stdin.as_fd(),
        };
        let _ = termios::tcsetattr(fd, OptionalActions::Now, &self.orig);
    }
}

/// Parse an `OSC 11` background color reply (`\x1b]11;rgb:RRRR/GGGG/BBBB(\x07|\x1b\\)`).
/// Returns `(is_dark, start_byte, end_byte)` for the matched reply so surrounding early
/// keypresses can be preserved intact.
fn parse_osc11_dark(buf: &[u8]) -> Option<(bool, usize, usize)> {
    let text = std::str::from_utf8(buf).ok()?;
    let start = text.find("\x1b]11;rgb:")?;
    let body_start = start + "\x1b]11;rgb:".len();
    let rest = &text[body_start..];
    let (end_rel, term_len) = if let Some(bel) = rest.find('\x07') {
        (bel, 1)
    } else {
        let st = rest.find("\x1b\\")?;
        (st, 2)
    };
    let parts: Vec<&str> = rest[..end_rel].split('/').collect();
    if parts.len() != 3 {
        return None;
    }
    let parse_chan = |s: &str| -> Option<f32> {
        let val = u32::from_str_radix(s, 16).ok()?;
        let max = (1u32 << (s.len().min(4) * 4)).saturating_sub(1).max(1);
        Some(val as f32 / max as f32)
    };
    let r = parse_chan(parts[0])?;
    let g = parse_chan(parts[1])?;
    let b = parse_chan(parts[2])?;
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    Some((luma < 0.5, start, body_start + end_rel + term_len))
}

/// Best-effort `OSC 11` dark/light background probe with 100 ms timeout; preserves any
/// early keystrokes typed during startup.
fn detect_dark_background() -> (bool, Vec<u8>) {
    let mut out = io::stdout().lock();
    if out.write_all(b"\x1b]11;?\x07").is_err() || out.flush().is_err() {
        return (true, Vec::new());
    }
    drop(out);

    let mut stdin = io::stdin();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 256];
    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        let ts = rustix::event::Timespec {
            tv_sec: rem.as_secs() as _,
            tv_nsec: rem.subsec_nanos() as _,
        };
        let fd = stdin.as_fd();
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, Some(&ts)) {
            Ok(n) if n > 0 => match stdin.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(k) => {
                    buf.extend_from_slice(&chunk[..k]);
                    if let Some((dark, start, end)) = parse_osc11_dark(&buf) {
                        buf.drain(start..end);
                        return (dark, buf);
                    }
                }
            },
            _ => break,
        }
    }
    (true, buf)
}

/// Run an interactive terminal session until the user quits (`Ctrl+C`, `q`, `close()`)
/// or `SIGTERM`/`SIGHUP` arrives.
pub fn run_interactive<
    C: CallHandler,
    H: HttpHandler,
    const DATA: bool,
    const EDITS: bool,
    const ROUTES: bool,
    const SELECT: u32,
>(
    host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
) -> io::Result<()>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    run_interactive_with_driver(host, &mut ())
}

/// Run an interactive terminal session with an optional [`InteractiveDriver`] (e.g. dev
/// live-reload control socket, rollback hotkeys, and diagnostic overlay).
pub fn run_interactive_with_driver<
    C: CallHandler,
    H: HttpHandler,
    D: InteractiveDriver<C, H, DATA, EDITS, ROUTES, SELECT>,
    const DATA: bool,
    const EDITS: bool,
    const ROUTES: bool,
    const SELECT: u32,
>(
    host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
    driver: &mut D,
) -> io::Result<()>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    let colors = ColorDepth::detect();
    let image_protocol = Protocol::detect();
    let sz = TerminalSize::query();
    let _ = host.resize(sz.cols, sz.rows);

    let mut tty_input: Option<File> = if !io::stdin().is_terminal() {
        File::open("/dev/tty").ok()
    } else {
        None
    };

    let _guard = RawGuard::enter(host.mode, tty_input.as_ref())?;
    let (is_dark, early_bytes) = if tty_input.is_some() {
        (true, Vec::new())
    } else {
        detect_dark_background()
    };
    host.set_capabilities(
        colors,
        image_protocol,
        (sz.cell_px_w, sz.cell_px_h),
        is_dark,
    );
    host.sync_surface_layout();
    host.generation = host.generation.wrapping_add(1);

    let resized = Arc::new(AtomicBool::new(false));
    let terminate = Arc::new(AtomicBool::new(false));
    let usr2 = Arc::new(AtomicBool::new(false));
    let mut sig_guard = SigGuard::new();
    sig_guard.register(signal_hook::consts::SIGWINCH, resized.clone());
    sig_guard.register(signal_hook::consts::SIGTERM, terminate.clone());
    sig_guard.register(signal_hook::consts::SIGHUP, terminate.clone());
    sig_guard.register(signal_hook::consts::SIGINT, terminate.clone());
    if driver.wants_sigusr2() {
        sig_guard.register(signal_hook::consts::SIGUSR2, usr2.clone());
    }

    let mut decoder = Decoder::new();
    let mut pending_early = if early_bytes.is_empty() {
        Vec::new()
    } else {
        decoder.feed(&early_bytes)
    };
    let mut shown: Option<Grid> = None;
    let mut last_fullscreen: Option<(u64, u64, u64, usize, usize)> = None;
    let mut inline = (host.mode == Mode::Inline).then(|| Inline::new(host.image_protocol));
    let mut stdin = io::stdin();
    let mut buf = [0u8; 4096];
    let mut next_tick =
        Instant::now() + Duration::from_millis(host.calls().poll_interval_ms().clamp(8, 250));

    loop {
        if terminate.load(Ordering::SeqCst) || host.calls().should_quit() {
            break;
        }
        if usr2.swap(false, Ordering::SeqCst) {
            driver.on_sigusr2(host, inline.as_mut());
        }
        if resized.swap(false, Ordering::SeqCst) {
            let next = TerminalSize::query();
            host.set_capabilities(
                host.colors,
                host.image_protocol,
                (next.cell_px_w, next.cell_px_h),
                host.dark,
            );
            let _ = host.resize(next.cols, next.rows);
            shown = None;
            last_fullscreen = None;
        }

        if let Some(new_plan) = host.calls_mut().take_hot_reload() {
            if host.reload_plan(new_plan, "/").is_ok() {
                if let Some(writer) = inline.as_mut() {
                    writer.on_hot_reload(host.log_node());
                }
                shown = None;
                last_fullscreen = None;
            }
        }

        driver.on_tick(host, inline.as_mut(), decoder.is_in_interaction());

        if host.calls().is_async() {
            if host.calls().has_engine_work() {
                let _ = host.settle();
            }
            host.sync_surface_layout_if_needed();
        } else if host.calls_mut().poll_changed() {
            let _ = host.bump_seq();
        }

        let (cols, rows) = host.size();
        let overlay_opt = driver.overlay(cols, rows, host.mode);

        if let Some(writer) = inline.as_mut() {
            let mut out_str = String::new();
            let (ov_grid, ov_gen) = match &overlay_opt {
                Some((g, gen)) => (Some(g), *gen),
                None => (None, 0),
            };
            if let Some((staged, surface_update)) =
                writer.frame_with_overlay(host, ov_grid, ov_gen, &mut out_str)
            {
                let t0 = Instant::now();
                if !out_str.is_empty() {
                    let mut out = io::stdout().lock();
                    out.write_all(out_str.as_bytes())?;
                    out.flush()?;
                }
                let flush_ms = t0.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
                host.commit_presented(staged);
                host.mark_surfaces_presented(flush_ms);
                if let Some((log, printed)) = surface_update {
                    let _ = host.sync_surface_printed(log, printed);
                }
            }
        } else {
            let sgen = host.surface_generation();
            let ov_gen = overlay_opt.as_ref().map_or(0, |(_, g)| *g);
            let key = (host.generation, sgen, ov_gen, cols, rows);
            if last_fullscreen != Some(key) {
                let mut staged = host.stage_frame();
                if let Some((ov, _)) = &overlay_opt {
                    let y = staged.grid.rows.saturating_sub(ov.rows);
                    staged.grid.blit_rows(y, ov);
                    staged.grid.limit_colors(host.colors);
                }
                let t0 = Instant::now();
                if shown.as_ref() != Some(&staged.grid) {
                    let bytes = staged.grid.diff(shown.as_ref());
                    if !bytes.is_empty() {
                        let mut out = io::stdout().lock();
                        out.write_all(b"\x1b[?2026h")?;
                        out.write_all(bytes.as_bytes())?;
                        out.write_all(b"\x1b[?2026l")?;
                        out.flush()?;
                    }
                    shown = Some(staged.grid.clone());
                }
                let flush_ms = t0.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
                host.commit_presented(staged);
                host.mark_surfaces_presented(flush_ms);
                last_fullscreen = Some(key);
            }
        }

        let events = if !pending_early.is_empty() {
            std::mem::take(&mut pending_early)
        } else {
            let wake_raw = host.calls().wake_fd();
            let extra = driver.extra_fd();

            let now = Instant::now();
            let period = Duration::from_millis(host.calls().poll_interval_ms().clamp(8, 250));
            let mut deadline: Option<Instant> = driver.next_deadline();
            if decoder.has_pending_escape() {
                let d = now + Duration::from_millis(25);
                deadline = Some(deadline.map_or(d, |cur| cur.min(d)));
            }
            if !host.calls().is_async() || wake_raw.is_none() {
                if next_tick > now + period {
                    next_tick = now + period;
                }
                deadline = Some(deadline.map_or(next_tick, |cur| cur.min(next_tick)));
            } else if host.calls().has_engine_work()
                || (host.mode == Mode::Fullscreen
                    && last_fullscreen
                        .map(|k| k.1)
                        .is_some_and(|g| g != host.surface_generation()))
            {
                deadline = Some(now);
            }
            let ts_opt = deadline.map(|d| {
                let dur = d.saturating_duration_since(now);
                rustix::event::Timespec {
                    tv_sec: dur.as_secs() as _,
                    tv_nsec: dur.subsec_nanos() as _,
                }
            });

            let (stdin_ready, wake_ready, extra_r, extra_w) = {
                let in_fd = match &tty_input {
                    Some(f) => f.as_fd(),
                    None => stdin.as_fd(),
                };
                match (wake_raw, extra) {
                    (Some(raw_wfd), Some((raw_efd, want_w))) => {
                        let wfd = unsafe { BorrowedFd::borrow_raw(raw_wfd) };
                        let efd = unsafe { BorrowedFd::borrow_raw(raw_efd) };
                        let eflags = if want_w {
                            PollFlags::IN | PollFlags::OUT
                        } else {
                            PollFlags::IN
                        };
                        let mut fds = [
                            PollFd::new(&in_fd, PollFlags::IN),
                            PollFd::new(&wfd, PollFlags::IN),
                            PollFd::new(&efd, eflags),
                        ];
                        match poll(&mut fds, ts_opt.as_ref()) {
                            Ok(n) if n > 0 => {
                                let er = fds[2].revents();
                                (
                                    fds[0].revents().contains(PollFlags::IN),
                                    fds[1].revents().contains(PollFlags::IN),
                                    er.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR),
                                    er.contains(PollFlags::OUT),
                                )
                            }
                            Ok(_) => (false, false, false, false),
                            Err(e) if e == rustix::io::Errno::INTR => continue,
                            Err(e) => return Err(io::Error::from(e)),
                        }
                    }
                    (Some(raw_wfd), None) => {
                        let wfd = unsafe { BorrowedFd::borrow_raw(raw_wfd) };
                        let mut fds = [
                            PollFd::new(&in_fd, PollFlags::IN),
                            PollFd::new(&wfd, PollFlags::IN),
                        ];
                        match poll(&mut fds, ts_opt.as_ref()) {
                            Ok(n) if n > 0 => (
                                fds[0].revents().contains(PollFlags::IN),
                                fds[1].revents().contains(PollFlags::IN),
                                false,
                                false,
                            ),
                            Ok(_) => (false, false, false, false),
                            Err(e) if e == rustix::io::Errno::INTR => continue,
                            Err(e) => return Err(io::Error::from(e)),
                        }
                    }
                    (None, Some((raw_efd, want_w))) => {
                        let efd = unsafe { BorrowedFd::borrow_raw(raw_efd) };
                        let eflags = if want_w {
                            PollFlags::IN | PollFlags::OUT
                        } else {
                            PollFlags::IN
                        };
                        let mut fds = [
                            PollFd::new(&in_fd, PollFlags::IN),
                            PollFd::new(&efd, eflags),
                        ];
                        match poll(&mut fds, ts_opt.as_ref()) {
                            Ok(n) if n > 0 => {
                                let er = fds[1].revents();
                                (
                                    fds[0].revents().contains(PollFlags::IN),
                                    false,
                                    er.intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR),
                                    er.contains(PollFlags::OUT),
                                )
                            }
                            Ok(_) => (false, false, false, false),
                            Err(e) if e == rustix::io::Errno::INTR => continue,
                            Err(e) => return Err(io::Error::from(e)),
                        }
                    }
                    (None, None) => {
                        let mut fds = [PollFd::new(&in_fd, PollFlags::IN)];
                        match poll(&mut fds, ts_opt.as_ref()) {
                            Ok(n) if n > 0 => (
                                fds[0].revents().contains(PollFlags::IN),
                                false,
                                false,
                                false,
                            ),
                            Ok(_) => (false, false, false, false),
                            Err(e) if e == rustix::io::Errno::INTR => continue,
                            Err(e) => return Err(io::Error::from(e)),
                        }
                    }
                }
            };
            if extra_r || extra_w {
                driver.on_extra_fd(
                    host,
                    extra_r,
                    extra_w,
                    inline.as_mut(),
                    decoder.is_in_interaction(),
                );
            }
            if wake_ready {
                host.calls_mut().clear_wake();
                if !host.calls().is_async() || host.calls().has_engine_work() {
                    let _ = host.settle();
                }
                driver.on_tick(host, inline.as_mut(), decoder.is_in_interaction());
            }
            if stdin_ready {
                let read = match &mut tty_input {
                    Some(f) => f.read(&mut buf)?,
                    None => stdin.read(&mut buf)?,
                };
                if read == 0 {
                    break;
                }
                decoder.feed(&buf[..read])
            } else if !wake_ready && !extra_r && !extra_w {
                let now = Instant::now();
                if now >= next_tick {
                    next_tick += period;
                    if next_tick <= now {
                        next_tick = now + period;
                    }
                }
                if let Some(esc) = decoder.flush_escape() {
                    vec![esc]
                } else {
                    if !host.calls().is_async() || host.calls().has_engine_work() {
                        let _ = host.settle();
                    }
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        };

        for ev in events {
            let after = match ev {
                TermInput::Key(k) => {
                    if driver.intercept_key(host, &k, inline.as_mut()) {
                        After::Continue
                    } else {
                        host.handle_key(k).unwrap_or(After::Continue)
                    }
                }
                TermInput::Mouse(m) => host.handle_mouse(m).unwrap_or(After::Continue),
                TermInput::Paste(s) => host.handle_paste(&s).unwrap_or(After::Continue),
                TermInput::CursorPos { row, .. } => {
                    if let Some(writer) = inline.as_mut() {
                        writer.answered(host, row);
                    }
                    After::Continue
                }
            };
            if after == After::Quit {
                if let Some(writer) = inline.as_ref() {
                    let mut tail = String::new();
                    writer.finish(&mut tail);
                    let mut out = io::stdout().lock();
                    let _ = out.write_all(tail.as_bytes());
                    let _ = out.flush();
                }
                return Ok(());
            }
        }
    }
    if let Some(writer) = inline.as_ref() {
        let mut tail = String::new();
        writer.finish(&mut tail);
        let mut out = io::stdout().lock();
        let _ = out.write_all(tail.as_bytes());
        let _ = out.flush();
    }
    Ok(())
}
