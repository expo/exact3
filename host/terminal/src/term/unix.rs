//! Unix interactive raw-mode terminal loop over `rustix` + `signal-hook` (LLP 1211 D6).
//!
//! Guarantees clean terminal restoration (cooked mode, show cursor, disable mouse/paste,
//! leave alternate screen) on normal exit and panic via RAII guard.

use crate::color::ColorDepth;
use crate::grid::Grid;
use crate::host::{After, CallHandler, Host, HttpHandler, Mode};
use crate::image::Protocol;
use crate::inline::Inline;
use crate::keys::{Decoder, TermInput};
use exact_core_engine::{CoreEngine, DataPath};
use rustix::event::{poll, PollFd, PollFlags};
use rustix::termios::{self, InputModes, LocalModes, OptionalActions, Termios};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Terminal dimensions in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: usize,
    pub rows: usize,
}

impl TerminalSize {
    pub fn query() -> Self {
        let ws = rustix::termios::tcgetwinsize(io::stdout().as_fd()).ok();
        let cols = ws.map_or(80, |w| usize::from(w.ws_col).max(1));
        let rows = ws.map_or(24, |w| usize::from(w.ws_row).max(1));
        Self { cols, rows }
    }
}

struct RawGuard {
    orig: Termios,
    alt_screen: bool,
}

impl RawGuard {
    fn enter(mode: Mode) -> io::Result<Self> {
        let stdin = io::stdin();
        let orig = termios::tcgetattr(stdin.as_fd())?;
        let mut raw = orig.clone();
        raw.input_modes &= !(InputModes::IXON | InputModes::ICRNL);
        raw.local_modes &=
            !(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG | LocalModes::IEXTEN);
        termios::tcsetattr(stdin.as_fd(), OptionalActions::Now, &raw)?;

        let alt_screen = mode == Mode::Fullscreen;
        let mut out = io::stdout().lock();
        if alt_screen {
            out.write_all(b"\x1b[?1049h\x1b[2J\x1b[H")?;
        }
        // Enable bracketed paste and kitty keyboard; mouse is enabled upfront only in
        // fullscreen mode (inline mode enables mouse only while a modal is open).
        if alt_screen {
            out.write_all(b"\x1b[?2004h\x1b[?1000h\x1b[?1006h\x1b[>1u")?;
        } else {
            out.write_all(b"\x1b[?2004h\x1b[>1u")?;
        }
        out.flush()?;
        Ok(Self { orig, alt_screen })
    }
}

impl Drop for RawGuard {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[<u\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?25h\x1b[0m");
        if self.alt_screen {
            let _ = out.write_all(b"\x1b[?1049l");
        }
        let _ = out.flush();
        let _ = termios::tcsetattr(io::stdin().as_fd(), OptionalActions::Now, &self.orig);
    }
}

/// Parse an `OSC 11;rgb:rrrr/gggg/bbbb` reply (once its BEL or ST terminator has
/// arrived) and return `Some((is_dark, osc_start, osc_end))` so any keystrokes read
/// before or after the OSC reply can be preserved and fed to the normal decoder.
fn parse_osc11_dark(buf: &[u8]) -> Option<(bool, usize, usize)> {
    let text = std::str::from_utf8(buf).ok()?;
    let rgb_idx = text.find("rgb:")?;
    let osc_start = text[..rgb_idx].rfind("\x1b]").unwrap_or(rgb_idx);
    let rest = &text[rgb_idx + 4..];
    let (end_rel, term_len) = if let Some(bel) = rest.find('\x07') {
        (bel, 1)
    } else if let Some(st) = rest.find("\x1b\\") {
        (st, 2)
    } else {
        return None;
    };
    let mut parts = rest[..end_rel].split('/');
    let parse_chan = |s: &str| -> Option<f32> {
        let s = s.trim();
        if s.is_empty() || s.len() > 4 {
            return None;
        }
        let val = u32::from_str_radix(s, 16).ok()? as f32;
        let max = ((1u32 << (s.len() * 4)) - 1) as f32;
        Some(val / max)
    };
    let r = parse_chan(parts.next()?)?;
    let g = parse_chan(parts.next()?)?;
    let b = parse_chan(parts.next()?)?;
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let osc_end = rgb_idx + 4 + end_rel + term_len;
    Some((lum < 0.5, osc_start, osc_end))
}

/// Detect whether the terminal background is dark via `$EXACT_TERM_SCHEME`, an `OSC 11;?`
/// query in raw mode, or `$COLORFGBG`. Returns `(is_dark, leftover_bytes)` so early
/// user keystrokes arriving during the probe are never lost.
fn detect_dark_background() -> (bool, Vec<u8>) {
    if let Ok(scheme) = std::env::var("EXACT_TERM_SCHEME") {
        if scheme.eq_ignore_ascii_case("light") {
            return (false, Vec::new());
        }
        if scheme.eq_ignore_ascii_case("dark") {
            return (true, Vec::new());
        }
    }
    // Probe actual terminal background colour via OSC 11 (must be in raw mode).
    {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b]11;?\x07");
        let _ = out.flush();
    }
    let mut stdin = io::stdin();
    let mut resp = Vec::new();
    let mut tmp = [0u8; 256];
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(80);
    while std::time::Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        let ts = rustix::event::Timespec {
            tv_sec: rem.as_secs() as _,
            tv_nsec: rem.subsec_nanos() as _,
        };
        let fd = stdin.as_fd();
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, Some(&ts)) {
            Ok(n) if n > 0 => {
                if let Ok(read) = stdin.read(&mut tmp) {
                    if read == 0 {
                        break;
                    }
                    resp.extend_from_slice(&tmp[..read]);
                    if let Some((dark, start, end)) = parse_osc11_dark(&resp) {
                        let mut leftover =
                            Vec::with_capacity(resp.len().saturating_sub(end - start));
                        leftover.extend_from_slice(&resp[..start]);
                        if end < resp.len() {
                            leftover.extend_from_slice(&resp[end..]);
                        }
                        return (dark, leftover);
                    }
                }
            }
            _ => break,
        }
    }
    // Fallback to `$COLORFGBG` (e.g. `0;15` or `0;7` => light, `15;0` => dark).
    if let Ok(cfgbg) = std::env::var("COLORFGBG") {
        if let Some(bg_str) = cfgbg.rsplit(';').next() {
            if let Ok(bg) = bg_str.trim().parse::<u8>() {
                return (bg < 7 || bg == 8, resp);
            }
        }
    }
    (true, resp)
}

/// Run an interactive terminal session until the user quits (`Ctrl-C`, `Ctrl-\`,
/// `SIGTERM`/`SIGHUP`, or app `close()`).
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
    host.colors = ColorDepth::detect();
    host.image_protocol = Protocol::detect();
    let sz = TerminalSize::query();
    let _ = host.resize(sz.cols, sz.rows);

    let _guard = RawGuard::enter(host.mode)?;
    let (is_dark, early_bytes) = detect_dark_background();
    host.dark = is_dark;
    host.generation = host.generation.wrapping_add(1);
    let resized = Arc::new(AtomicBool::new(false));
    let terminate = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGWINCH, resized.clone());
    let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, terminate.clone());
    let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, terminate.clone());
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, terminate.clone());

    let mut decoder = Decoder::new();
    let mut pending_early = if early_bytes.is_empty() {
        Vec::new()
    } else {
        decoder.feed(&early_bytes)
    };
    let mut shown: Option<Grid> = None;
    let mut last_fullscreen: Option<(u64, usize, usize)> = None;
    let mut inline = (host.mode == Mode::Inline).then(|| Inline::new(host.image_protocol));
    let mut stdin = io::stdin();
    let mut buf = [0u8; 4096];
    let mut next_tick =
        Instant::now() + Duration::from_millis(host.calls().poll_interval_ms().clamp(8, 250));

    loop {
        if terminate.load(Ordering::SeqCst) {
            break;
        }
        if resized.swap(false, Ordering::SeqCst) {
            let next = TerminalSize::query();
            let _ = host.resize(next.cols, next.rows);
            shown = None;
            last_fullscreen = None;
        }

        if let Some(next_plan) = host.calls_mut().take_hot_reload() {
            if host.reload_plan(next_plan, "/").is_ok() {
                shown = None;
                last_fullscreen = None;
                if let Some(writer) = inline.as_mut() {
                    writer.on_hot_reload(host.log_node());
                }
            }
        }

        if host.calls_mut().poll_changed() {
            let _ = host.bump_seq();
        }

        if let Some(writer) = inline.as_mut() {
            let mut out_str = String::new();
            if let Some((staged, surface_update)) = writer.frame(host, &mut out_str) {
                if !out_str.is_empty() {
                    let mut out = io::stdout().lock();
                    out.write_all(out_str.as_bytes())?;
                    out.flush()?;
                }
                host.commit_presented(staged);
                if let Some((log, printed)) = surface_update {
                    let _ = host.sync_surface_printed(log, printed);
                }
            }
        } else {
            let (cols, rows) = host.size();
            let key = (host.generation, cols, rows);
            if last_fullscreen != Some(key) {
                let staged = host.stage_frame();
                if shown.as_ref() != Some(&staged.grid) {
                    let bytes = staged.grid.diff(shown.as_ref());
                    if !bytes.is_empty() {
                        let mut out = io::stdout().lock();
                        out.write_all(bytes.as_bytes())?;
                        out.flush()?;
                    }
                    shown = Some(staged.grid.clone());
                }
                host.commit_presented(staged);
                last_fullscreen = Some(key);
            }
        }

        let events = if !pending_early.is_empty() {
            std::mem::take(&mut pending_early)
        } else {
            let fd = stdin.as_fd();
            let mut fds = [PollFd::new(&fd, PollFlags::IN)];
            let period = Duration::from_millis(host.calls().poll_interval_ms().clamp(8, 250));
            let now = Instant::now();
            if next_tick > now + period {
                next_tick = now + period;
            }
            let wait = next_tick.saturating_duration_since(now);
            let wait = if decoder.has_pending_escape() {
                wait.min(Duration::from_millis(25))
            } else {
                wait
            };
            let ts = rustix::event::Timespec {
                tv_sec: wait.as_secs() as _,
                tv_nsec: wait.subsec_nanos() as _,
            };
            match poll(&mut fds, Some(&ts)) {
                Ok(n) if n > 0 => {
                    let read = stdin.read(&mut buf)?;
                    if read == 0 {
                        break;
                    }
                    decoder.feed(&buf[..read])
                }
                Ok(_) => {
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
                        let _ = host.settle();
                        Vec::new()
                    }
                }
                Err(e) if e == rustix::io::Errno::INTR => continue,
                Err(e) => return Err(io::Error::from(e)),
            }
        };

        for ev in events {
            let after = match ev {
                TermInput::Key(k) => host.handle_key(k).unwrap_or(After::Continue),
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
