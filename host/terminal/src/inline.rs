//! Inline scrollback writer for `Mode::Inline` (LLP 1211 D6).
//!
//! Adapted from `exact2` (`host/terminal/src/term.rs`, commit
//! `c789d844475fdefb1223ad495f445928167cf934`, oracle: `vt100` inline scrollback
//! regression suite): prints settled `role="log"` entries once into terminal
//! scrollback without overlays, redraws the live tail below with relative cursor
//! diffs, anchors open modals downward without erasing scrollback, and queries
//! cursor position (`ESC[6n`) while mouse reporting is active.

use crate::grid::Grid;
use crate::host::{CallHandler, Host, HttpHandler, Mode};
use crate::image::{Images, Protocol};
use crate::paint::Painted;
use exact_core_engine::{CoreEngine, DataPath};
use std::collections::{HashSet, VecDeque};

/// State of the inline scrollback writer across frames.
pub struct Inline {
    /// Settled `role="log"` child node IDs already printed into scrollback.
    printed: HashSet<u32>,
    /// `id` attribute of the last settled child printed into scrollback.
    through: String,
    /// Monotonic counter incremented when a new `role="log"` node mounts (`/clear`).
    logs: u64,
    /// Last `(log, through)` published back into `exactSurface("terminal")`.
    published: (u64, String),
    /// Currently tracked `role="log"` node ID.
    log: Option<u32>,
    /// Whether the current log has printed at least one entry into scrollback.
    printed_any: bool,
    /// Height in rows of the live region as last drawn.
    live: usize,
    /// Cursor row offset within the live region.
    cursor_row: usize,
    /// Last rendered `(generation, cols, rows)`.
    shown: Option<(u64, usize, usize)>,
    protocol: Protocol,
    /// Last live-region grid written to the terminal.
    last: Option<Grid>,
    /// Whether SGR mouse reporting is currently active (only while a modal is open).
    mouse: bool,
    /// Pending `ESC[6n` cursor-position queries (storing `cursor_row` at query time).
    queries: VecDeque<usize>,
}

impl Inline {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            printed: HashSet::new(),
            through: String::new(),
            logs: 0,
            published: (0, String::new()),
            log: None,
            printed_any: false,
            live: 0,
            cursor_row: 0,
            shown: None,
            protocol,
            last: None,
            mouse: false,
            queries: VecDeque::new(),
        }
    }

    /// Pending unanswered `ESC[6n` cursor-position queries.
    pub fn unanswered(&self) -> usize {
        self.queries.len()
    }

    /// Synchronize inline state after a live plan hot-reload so the live tail
    /// redraws cleanly without clearing terminal scrollback.
    pub fn on_hot_reload(&mut self, log_node: Option<u32>) {
        self.log = log_node;
        self.printed.clear();
        self.last = None;
        self.shown = None;
    }

    /// Record a cursor-position answer (`ESC[row;colR`, 1-based) to anchor inline mouse hits.
    pub fn answered<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        &mut self,
        host: &mut Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        row: usize,
    ) where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        if let Some(in_region) = self.queries.pop_front() {
            host.set_anchor((row as i32 - 1 - in_region as i32).max(0));
        }
    }

    /// Render the next inline frame into `out`, returning the staged live-tail painting
    /// to commit after `out` is flushed, plus any updated `(log, printed)` surface tuple
    /// to publish post-flush.
    pub fn frame<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        &mut self,
        host: &Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        out: &mut String,
    ) -> Option<(Painted, Option<(u64, String)>)>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let (cols, rows) = host.size();
        if self.shown == Some((host.generation, cols, rows)) {
            return None;
        }
        let resized = self.shown.is_some_and(|(_, c, r)| (c, r) != (cols, rows));
        self.shown = Some((host.generation, cols, rows));
        let total = host.document_rows();
        let log = host.log_node();
        let cleared = self.log.is_some() && log != self.log && self.printed_any;
        if log != self.log {
            self.printed_any = false;
            self.through.clear();
            self.logs += 1;
        }
        self.log = log;
        if cleared {
            if self.cursor_row > 0 {
                out.push_str(&format!("\x1b[{}A", self.cursor_row));
            }
            // Clear only the visible screen so the user's prior shell scrollback stays intact.
            out.push_str("\x1b[H\x1b[2J");
            self.printed.clear();
            self.cursor_row = 0;
            self.last = None;
        }

        let children = host.transcript();
        self.printed
            .retain(|nid| children.iter().any(|c| c.node == *nid));
        let settled = children
            .iter()
            .position(|c| c.busy)
            .unwrap_or(children.len());
        let lead = children
            .iter()
            .take_while(|c| self.printed.contains(&c.node))
            .count();
        let bottom_of = |n: usize| if n == 0 { 0 } else { children[n - 1].bottom };

        out.push_str("\x1b[?2026h\x1b[?25l");
        // Only reduce the upward move by rows of the live region that were actually
        // pushed off the top when the viewport shrank shorter than `self.live`.
        let lost = self.live.saturating_sub(rows);
        let move_up = self
            .cursor_row
            .saturating_sub(lost)
            .min(rows.saturating_sub(1));
        if move_up > 0 {
            out.push_str(&format!("\x1b[{move_up}A"));
        }
        out.push('\r');

        let mut fresh = resized || cleared;
        let mut through = lead;
        if settled > lead {
            fresh = true;
            out.push_str("\x1b[J");
            let (from, to) = (bottom_of(lead), bottom_of(settled));
            // Print newly settled rows in bounded 128-row strips without overlays.
            for top in (from..to).step_by(128) {
                let h = (to - top).min(128);
                let painted = host.stage_slice(top, h, false);
                self.print_rows(&painted, &host.images, out);
            }
            self.printed
                .extend(children[lead..settled].iter().map(|c| c.node));
            self.printed_any = true;
            through = settled;
            self.through = children[settled - 1].id.clone();
        }

        let top = bottom_of(through);
        let live_total = total.saturating_sub(top);
        let layer = host.layer_rows().unwrap_or(0);
        let show = (live_total + layer).min(rows.saturating_sub(1)).max(1);
        let content = show.saturating_sub(layer);
        let from = total.saturating_sub(content).max(top);
        let painted = host.stage_slice(from, show, true);

        let row = match self
            .last
            .as_ref()
            .filter(|last| !fresh && last.rows == show && last.cols == cols)
        {
            Some(last) => painted.grid.diff_relative(last, out),
            None => {
                out.push_str("\x1b[J");
                for y in 0..show {
                    out.push_str(&painted.grid.row_sgr(y));
                    if y + 1 < show {
                        out.push_str("\r\n");
                    }
                }
                out.push('\r');
                show - 1
            }
        };

        self.live = show;
        let (target_row, col) = match painted.grid.cursor {
            Some((cx, cy)) => (cy.min(show - 1), Some(cx)),
            None => (show - 1, None),
        };
        if target_row > row {
            out.push_str(&format!("\x1b[{}B", target_row - row));
        } else if row > target_row {
            out.push_str(&format!("\x1b[{}A", row - target_row));
        }
        if let Some(cx) = col {
            out.push_str(&format!("\x1b[{}G\x1b[5 q\x1b[?25h", cx + 1));
        }
        self.cursor_row = target_row;
        self.last = Some(painted.grid.clone());

        // Enable mouse reporting only while a modal dialog is open; otherwise leave
        // native terminal scrolling and text selection untouched.
        let want_mouse = host.mode == Mode::Inline && host.has_layer();
        if want_mouse != self.mouse {
            out.push_str(if want_mouse {
                "\x1b[?1000h\x1b[?1006h"
            } else {
                "\x1b[?1006l\x1b[?1000l"
            });
            self.mouse = want_mouse;
        }
        if self.mouse {
            out.push_str("\x1b[6n");
            self.queries.push_back(self.cursor_row);
        }
        out.push_str("\x1b[?2026l");

        let surface_update = {
            let now = (self.logs, self.through.clone());
            if now != self.published {
                self.published = now.clone();
                Some(now)
            } else {
                None
            }
        };
        Some((painted, surface_update))
    }

    /// Leave the screen cleanly with the last inline frame intact and cursor below it.
    pub fn finish(&self, out: &mut String) {
        let down = self.live.saturating_sub(1 + self.cursor_row);
        if down > 0 {
            out.push_str(&format!("\x1b[{down}B"));
        }
        out.push_str("\r\n");
    }

    fn print_rows(&self, painted: &Painted, images: &Images, out: &mut String) {
        let rows = painted.grid.rows;
        for y in 0..rows {
            out.push_str(&painted.grid.row_sgr(y));
            if self.protocol != Protocol::Blocks {
                for (id, r) in &painted.images {
                    if r.y + r.h - 1 == y as i32 && r.h > 0 {
                        if let Some(image) = images.get(*id) {
                            let mut bytes = String::new();
                            self.protocol
                                .write(&mut bytes, image, r.w as usize, r.h as usize);
                            out.push_str("\x1b7");
                            if r.h > 1 {
                                out.push_str(&format!("\x1b[{}A", r.h - 1));
                            }
                            out.push_str(&format!("\x1b[{}G", r.x + 1));
                            out.push_str(&bytes);
                            out.push_str("\x1b8");
                        }
                    }
                }
            }
            out.push_str("\r\n");
        }
    }
}
