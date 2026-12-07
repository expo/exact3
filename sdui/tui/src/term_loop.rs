//! Interactive Unix raw-mode runner (`run_tui_app`) and headless `vt100` emulator verifier
//! (`TuiSduiVt`) over `exact_terminal::{Grid, Decoder, Key, MouseEvent}` (`LLP 1211`).

use crate::theme::TuiSduiTheme;
use exact_terminal::{After, ColorDepth, Grid, Key, MouseEvent};

/// Trait implemented by full-screen interactive SDUI TUI applications.
pub trait TuiApp {
    /// Poll background tasks (e.g. `PushStreamSubscription` chunks or spinner ticks).
    /// Return `true` if the screen needs repainting.
    fn poll(&mut self) -> bool {
        false
    }

    /// Render the current application frame into `grid`.
    fn render(&mut self, grid: &mut Grid, theme: &TuiSduiTheme);

    /// Handle a decoded keyboard event.
    fn on_key(&mut self, key: Key) -> After;

    /// Handle a decoded SGR mouse event.
    fn on_mouse(&mut self, _mouse: MouseEvent) -> After {
        After::Continue
    }

    /// Handle bracketed-paste text.
    fn on_paste(&mut self, _text: &str) -> After {
        After::Continue
    }

    /// Poll interval in milliseconds for background push/spinner wakeup (default `40 ms`).
    fn poll_interval_ms(&self) -> u64 {
        40
    }
}

/// Interactive Unix raw-mode alternate-screen runner with RAII restoration on exit or panic.
#[cfg(unix)]
pub fn run_tui_app<A: TuiApp>(app: &mut A) -> std::io::Result<()> {
    use exact_terminal::keys::{Decoder, TermInput};
    use exact_terminal::term::TerminalSize;
    use rustix::event::{poll, PollFd, PollFlags};
    use rustix::termios::{self, InputModes, LocalModes, OptionalActions, Termios};
    use std::io::{self, Read, Write};
    use std::os::fd::AsFd;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    struct RawGuard {
        orig: Termios,
    }
    impl RawGuard {
        fn enter() -> io::Result<Self> {
            let stdin = io::stdin();
            let orig = termios::tcgetattr(stdin.as_fd())?;
            let mut raw = orig.clone();
            raw.input_modes &= !(InputModes::IXON | InputModes::ICRNL);
            raw.local_modes &=
                !(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG | LocalModes::IEXTEN);
            termios::tcsetattr(stdin.as_fd(), OptionalActions::Now, &raw)?;
            let mut out = io::stdout().lock();
            out.write_all(b"\x1b[?1049h\x1b[2J\x1b[H\x1b[?2004h\x1b[?1000h\x1b[?1006h\x1b[>1u")?;
            out.flush()?;
            Ok(Self { orig })
        }
    }
    impl Drop for RawGuard {
        fn drop(&mut self) {
            let mut out = io::stdout().lock();
            let _ = out
                .write_all(b"\x1b[<u\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?25h\x1b[0m\x1b[?1049l");
            let _ = out.flush();
            let _ = termios::tcsetattr(io::stdin().as_fd(), OptionalActions::Now, &self.orig);
        }
    }

    let colors = ColorDepth::detect();
    let dark = std::env::var("EXACT_TERM_SCHEME")
        .map(|s| !s.eq_ignore_ascii_case("light"))
        .unwrap_or(true);
    let theme = TuiSduiTheme::for_scheme(dark);
    let _guard = RawGuard::enter()?;

    let resized = Arc::new(AtomicBool::new(false));
    let terminate = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGWINCH, resized.clone());
    let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, terminate.clone());
    let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, terminate.clone());
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, terminate.clone());

    let mut sz = TerminalSize::query();
    let mut decoder = Decoder::new();
    let mut shown: Option<Grid> = None;
    let mut dirty = true;
    let mut stdin = io::stdin();
    let mut buf = [0u8; 4096];
    let period = Duration::from_millis(app.poll_interval_ms().clamp(10, 250));
    let mut next_tick = Instant::now() + period;

    loop {
        if terminate.load(Ordering::SeqCst) {
            break;
        }
        if resized.swap(false, Ordering::SeqCst) {
            sz = TerminalSize::query();
            shown = None;
            dirty = true;
        }
        if app.poll() {
            dirty = true;
        }
        if dirty {
            let mut grid = Grid::new(sz.cols.max(20), sz.rows.max(8));
            app.render(&mut grid, &theme);
            grid.limit_colors(colors);
            if shown.as_ref() != Some(&grid) {
                let bytes = grid.diff(shown.as_ref());
                if !bytes.is_empty() {
                    let mut out = io::stdout().lock();
                    out.write_all(bytes.as_bytes())?;
                    out.flush()?;
                }
                shown = Some(grid);
            }
            dirty = false;
        }

        let fd = stdin.as_fd();
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        let now = Instant::now();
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
        let events = match poll(&mut fds, Some(&ts)) {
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
                    next_tick = now + period;
                }
                if let Some(esc) = decoder.flush_escape() {
                    vec![esc]
                } else {
                    Vec::new()
                }
            }
            Err(e) if e == rustix::io::Errno::INTR => continue,
            Err(e) => return Err(io::Error::from(e)),
        };

        for ev in events {
            let after = match ev {
                TermInput::Key(Key::Ctrl('c')) => After::Quit,
                TermInput::Key(k) => app.on_key(k),
                TermInput::Mouse(m) => app.on_mouse(m),
                TermInput::Paste(s) => app.on_paste(&s),
                TermInput::CursorPos { .. } => After::Continue,
            };
            dirty = true;
            if after == After::Quit {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Headless in-memory `vt100` terminal verifier for deterministic ANSI diff and scrollback tests.
#[cfg(feature = "vt")]
pub struct TuiSduiVt {
    parser: vt100::Parser,
    scrolled: Vec<String>,
    seen: usize,
    shown: Option<Grid>,
    cols: usize,
    rows: usize,
}

#[cfg(feature = "vt")]
impl TuiSduiVt {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            parser: vt100::Parser::new(rows as u16, cols as u16, usize::MAX),
            scrolled: Vec::new(),
            seen: 0,
            shown: None,
            cols,
            rows,
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.parser.set_size(rows as u16, cols as u16);
        self.shown = None;
    }

    /// Render a `TuiApp` frame into a `Grid`, emit minimal ANSI `Grid::diff` bytes into `vt100`,
    /// and return the emitted ANSI escape string.
    pub fn render_app<A: TuiApp>(&mut self, app: &mut A, theme: &TuiSduiTheme) -> String {
        let mut grid = Grid::new(self.cols, self.rows);
        app.render(&mut grid, theme);
        self.present_grid(grid)
    }

    /// Emit minimal ANSI `Grid::diff` bytes for `grid` into `vt100`.
    pub fn present_grid(&mut self, grid: Grid) -> String {
        if self.shown.as_ref() == Some(&grid) {
            return String::new();
        }
        let bytes = grid.diff(self.shown.as_ref());
        self.feed(&bytes);
        self.shown = Some(grid);
        bytes
    }

    /// Feed raw ANSI bytes (e.g. from `InlineSduiTranscript`) line-by-line while capturing scrollback.
    pub fn feed(&mut self, bytes: &str) {
        for piece in bytes.as_bytes().split_inclusive(|b| *b == b'\n') {
            self.parser.process(piece);
            self.collect_scrollback();
        }
    }

    fn collect_scrollback(&mut self) {
        self.parser.set_scrollback(usize::MAX);
        let len = self.parser.screen().scrollback();
        let (rows, cols) = self.parser.screen().size();
        let new = len.saturating_sub(self.seen);
        if new > 0 {
            let readable = new.min(rows as usize);
            self.parser.set_scrollback(readable);
            self.scrolled
                .extend(self.parser.screen().rows(0, cols).take(readable));
        }
        self.parser.set_scrollback(0);
        self.seen = len;
    }

    pub fn scrolled_lines(&self) -> &[String] {
        &self.scrolled
    }

    /// Visible screen text (`include_scrollback = false`) or full scrollback + screen (`true`).
    pub fn text(&self, include_scrollback: bool) -> String {
        let (_, cols) = self.parser.screen().size();
        let mut out = String::new();
        if include_scrollback {
            for line in &self.scrolled {
                out.push_str(line.trim_end());
                out.push('\n');
            }
        }
        for line in self.parser.screen().rows(0, cols) {
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    /// Current terminal cursor position `(row, col)` (0-indexed).
    pub fn cursor(&self) -> (u16, u16) {
        self.parser.screen().cursor_position()
    }
}
