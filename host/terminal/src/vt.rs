//! Headless virtual-terminal screen backed by `vt100` (LLP 1211 D6).
//!
//! Writes the exact ANSI escape bytes an interactive terminal would receive into an
//! in-memory `vt100::Parser`, then commits the presented frame, answers `ESC[6n`
//! cursor queries (inline mode), updates `exactSurface("terminal")` post-flush, and
//! acknowledges the scene revision *after* flush (post-flush arming, P12).

use crate::grid::Grid;
use crate::host::{CallHandler, Host, HttpHandler, Mode};
use crate::inline::Inline;
use exact_core_engine::{CoreEngine, DataPath};

const SCROLLBACK: usize = usize::MAX;

/// In-memory virtual terminal emulator verifying the real ANSI output stream.
pub struct Vt {
    parser: vt100::Parser,
    scrolled: Vec<String>,
    seen: usize,
    mode: Mode,
    shown: Option<Grid>,
    inline: Option<Inline>,
}

impl Vt {
    /// Create a blank virtual terminal matching `host.size()` and `host.mode`.
    pub fn new<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        host: &Host<C, H, DATA, EDITS, ROUTES, SELECT>,
    ) -> Self
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let (cols, rows) = host.size();
        Self {
            parser: vt100::Parser::new(
                (rows.max(1) as u16).try_into().unwrap(),
                (cols.max(1) as u16).try_into().unwrap(),
                SCROLLBACK,
            ),
            scrolled: Vec::new(),
            seen: 0,
            mode: host.mode,
            shown: None,
            inline: (host.mode == Mode::Inline).then(|| Inline::new(host.image_protocol)),
        }
    }

    /// Number of unanswered `ESC[6n` cursor-position queries in inline mode.
    pub fn unanswered(&self) -> usize {
        self.inline.as_ref().map_or(0, Inline::unanswered)
    }

    /// Rebind the inline writer after an in-place Contract `Plan` live reload (LLP 1211.003).
    pub fn rebind_inline_after_reload<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        &mut self,
        host: &Host<C, H, DATA, EDITS, ROUTES, SELECT>,
    ) where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        if let Some(inline) = self.inline.as_mut() {
            inline.rebind_after_reload(host);
        }
    }

    /// Stage the next frame, emit diffing ANSI bytes into `vt100`, answer any `ESC[6n`
    /// cursor-position query, activate the presented hit map, acknowledge the revision,
    /// and publish post-flush `exactSurface("terminal")` scrollback progress.
    pub fn render<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        &mut self,
        host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
    ) -> String
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let (cols, rows) = host.size();
        let size = (
            (rows.max(1) as u16).try_into().unwrap(),
            (cols.max(1) as u16).try_into().unwrap(),
        );
        if self.parser.screen().size() != size {
            self.parser.set_size(size.0, size.1);
            self.shown = None;
        }
        match self.mode {
            Mode::Fullscreen => {
                let mut out = String::new();
                for _ in 0..8 {
                    let staged = host.stage_frame();
                    let chunk = if self.shown.as_ref() != Some(&staged.grid) {
                        let bytes = staged.grid.diff(self.shown.as_ref());
                        self.shown = Some(staged.grid.clone());
                        bytes
                    } else {
                        String::new()
                    };
                    if !chunk.is_empty() {
                        self.feed(&chunk);
                        out.push_str(&chunk);
                    }
                    host.commit_presented(staged);
                    host.mark_surfaces_presented(0);
                    if !host.has_pending_ack() {
                        break;
                    }
                }
                out
            }
            Mode::Inline => {
                let mut total_out = String::new();
                for _ in 0..8 {
                    let mut out = String::new();
                    let result = {
                        let inline = self
                            .inline
                            .get_or_insert_with(|| Inline::new(host.image_protocol));
                        inline.frame(host, &mut out)
                    };
                    let Some((staged, surface_update)) = result else {
                        break;
                    };
                    if !out.is_empty() {
                        self.feed(&out);
                        total_out.push_str(&out);
                    }
                    // Answer any `ESC[6n` cursor-position query emitted in this frame.
                    let queries = out.matches("\x1b[6n").count();
                    if queries > 0 {
                        let (row0, _) = self.parser.screen().cursor_position();
                        let row1 = usize::from(row0) + 1;
                        if let Some(inline) = self.inline.as_mut() {
                            for _ in 0..queries {
                                inline.answered(host, row1);
                            }
                        }
                    }
                    let gen_before = host.generation;
                    host.commit_presented(staged);
                    host.mark_surfaces_presented(0);
                    let more_before_sync = host.generation != gen_before;
                    if let Some((log, printed)) = surface_update {
                        let _ = host.sync_surface_printed(log, printed);
                    }
                    if !more_before_sync {
                        break;
                    }
                }
                total_out
            }
        }
    }

    /// Feed raw ANSI bytes into the `vt100` emulator line-by-line so scrollback rows
    /// are never lost past `vt100`'s screen-height read window.
    pub fn feed(&mut self, bytes: &str) {
        for piece in bytes.as_bytes().split_inclusive(|b| *b == b'\n') {
            self.parser.process(piece);
            self.collect();
        }
    }

    fn collect(&mut self) {
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let len = self.parser.screen().scrollback();
        let (rows, cols) = self.parser.screen().size();
        let new = len.saturating_sub(self.seen);
        if new > 0 {
            let readable = new.min(rows.get() as usize);
            if new > readable {
                self.scrolled
                    .push(format!("[{} rows scrolled past unread]", new - readable));
            }
            self.parser.screen_mut().set_scrollback(readable);
            self.scrolled
                .extend(self.parser.screen().rows(0, cols.get()).take(readable));
        }
        self.parser.screen_mut().set_scrollback(0);
        self.seen = len;
    }

    pub fn scrolled(&self) -> usize {
        self.scrolled.len()
    }

    /// Current terminal cursor position `(row, col)` (0-indexed) as seen by `vt100`.
    pub fn cursor(&self) -> (u16, u16) {
        self.parser.screen().cursor_position()
    }

    /// Rendered text of scrollback from `from` followed by the visible screen.
    pub fn text_since(&self, from: usize) -> String {
        let (_, cols) = self.parser.screen().size();
        let mut out = String::new();
        let screen = self.parser.screen().rows(0, cols.get());
        for line in self.scrolled[from.min(self.scrolled.len())..]
            .iter()
            .cloned()
            .chain(screen)
        {
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    /// Visible screen text (`all = false`), or full scrollback + screen (`all = true`).
    pub fn text(&self, all: bool) -> String {
        self.text_since(if all { 0 } else { self.scrolled.len() })
    }

    /// Visible screen with SGR formatting intact.
    pub fn ansi(&self) -> String {
        match &self.shown {
            Some(grid) => grid.ansi(),
            None => self.parser.screen().contents_formatted(),
        }
    }
}
