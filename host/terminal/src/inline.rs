//! Inline scrollback writer (LLP 1211 D4/D6).
//!
//! Settled children of a `role="log"` container are printed once into the terminal's
//! native scrollback buffer (in bounded 128-row strips) while the live tail (streaming
//! output + prompt/input + modal layer) is redrawn in place below via relative cursor
//! moves and synchronized output (`\x1b[?2026h` / `\x1b[?2026l`).

use crate::grid::Grid;
use crate::host::{CallHandler, Host, HttpHandler, Mode};
use crate::image::{Images, Protocol};
use crate::paint::Painted;
use exact_core_engine::{CoreEngine, DataPath};
use std::collections::{HashSet, VecDeque};

const MAX_PRINTED_HISTORY: usize = 4096;
const MAX_PENDING_QUERIES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PrintedKey {
    Authored(String),
    Node(u32),
}

/// State of the inline scrollback writer across frames.
pub struct Inline {
    /// Settled `role="log"` entries already printed into scrollback (per log epoch;
    /// keyed by authored `id` when present so live reloads never reprint scrollback).
    printed: HashSet<PrintedKey>,
    printed_order: VecDeque<PrintedKey>,
    /// `id` attribute of the last settled child printed into scrollback.
    through: String,
    /// Monotonic counter incremented when a new `role="log"` node mounts (`/clear`).
    logs: u64,
    /// Last `(log, printed)` tuple published into `exactSurface("terminal")`.
    published: (u64, String),
    /// Active `role="log"` container node ID.
    log: Option<u32>,
    /// Whether any settled row has been printed in the current log epoch.
    printed_any: bool,
    /// Height in rows of the live region on the terminal.
    live: usize,
    /// Cursor row offset within the live region.
    cursor_row: usize,
    /// Last rendered `(generation, surface_generation, overlay_generation, cols, rows)`.
    shown: Option<(u64, u64, u64, usize, usize)>,
    protocol: Protocol,
    /// Last live-region grid written to the terminal (including any bottom overlay rows).
    last: Option<Grid>,
    /// Whether SGR mouse reporting is currently active (only while a modal is open).
    mouse: bool,
    /// Pending `ESC[6n` cursor-position queries (`cursor_row` at query time).
    queries: VecDeque<usize>,
}

impl Inline {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            printed: HashSet::new(),
            printed_order: VecDeque::new(),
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

    fn record_printed(&mut self, key: PrintedKey) {
        if self.printed.insert(key.clone()) {
            self.printed_order.push_back(key);
            while self.printed_order.len() > MAX_PRINTED_HISTORY {
                if let Some(evicted) = self.printed_order.pop_front() {
                    self.printed.remove(&evicted);
                }
            }
        }
    }

    /// Synchronize inline state after a live plan hot-reload (`Host::reload_plan`) so the
    /// live tail redraws cleanly without clearing terminal scrollback.
    pub fn on_hot_reload(&mut self, log_node: Option<u32>) {
        self.log = log_node;
        self.printed.clear();
        self.printed_order.clear();
        self.last = None;
        self.shown = None;
    }

    /// Rebind log tracking after an in-place Contract `Plan` live reload (LLP 1211.003 D4).
    ///
    /// Keeps native scrollback, `through`, `logs`, `live`, `cursor_row`, and pending `ESC[6n]`
    /// `queries` intact while dropping anonymous `PrintedKey::Node(_)` entries that cannot
    /// match across a fresh `CoreEngine` and forcing a clean redraw of the live tail.
    pub fn rebind_after_reload<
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
        self.printed
            .retain(|k| matches!(k, PrintedKey::Authored(_)));
        self.printed_order
            .retain(|k| matches!(k, PrintedKey::Authored(_)));
        self.log = host.log_node();
        self.last = None;
        self.shown = None;
    }

    /// Pending unanswered `ESC[6n` cursor-position queries.
    pub fn unanswered(&self) -> usize {
        self.queries.len()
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
        self.frame_with_overlay(host, None, 0, out)
    }

    /// Render the next inline frame into `out`, optionally compositing a bottom-anchored
    /// host diagnostic overlay `overlay` inside the live region without shifting `anchor_row`
    /// or corrupting scrollback (LLP 1211.003 D4).
    pub fn frame_with_overlay<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    >(
        &mut self,
        host: &Host<C, H, DATA, EDITS, ROUTES, SELECT>,
        overlay: Option<&Grid>,
        overlay_gen: u64,
        out: &mut String,
    ) -> Option<(Painted, Option<(u64, String)>)>
    where
        CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
    {
        let (cols, rows) = host.size();
        let key = (
            host.generation,
            host.surface_generation(),
            overlay_gen,
            cols,
            rows,
        );
        if self.shown == Some(key) {
            return None;
        }
        let resized = self
            .shown
            .is_some_and(|(_, _, _, c, r)| (c, r) != (cols, rows));
        self.shown = Some(key);
        let total = host.document_rows();
        let log = host.log_node();
        let cleared = self.log.is_some() && log.is_some() && log != self.log && self.printed_any;
        if log.is_some() && log != self.log {
            self.printed_any = false;
            self.through.clear();
            self.logs += 1;
        }
        if log.is_some() {
            self.log = log;
        }
        if cleared {
            if self.cursor_row > 0 {
                out.push_str(&format!("\x1b[{}A", self.cursor_row));
            }
            // Clear only the visible screen so the user's prior shell scrollback stays intact.
            out.push_str("\x1b[H\x1b[2J");
            self.printed.clear();
            self.printed_order.clear();
            self.cursor_row = 0;
            self.last = None;
        }

        let children = host.transcript();
        let entry_key = |c: &crate::host::TranscriptEntry| -> PrintedKey {
            match &c.authored_id {
                Some(aid) => PrintedKey::Authored(aid.clone()),
                None => PrintedKey::Node(c.node),
            }
        };
        let settled = children
            .iter()
            .position(|c| c.busy)
            .unwrap_or(children.len());
        let lead = children
            .iter()
            .take_while(|c| self.printed.contains(&entry_key(c)))
            .count();
        let bottom_of = |n: usize| if n == 0 { 0 } else { children[n - 1].bottom };

        out.push_str("\x1b[?2026h\x1b[?25l");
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
            for top in (from..to).step_by(128) {
                let h = (to - top).min(128);
                let painted = host.stage_slice(top, h, false);
                self.print_rows(&painted, &host.images, out);
            }
            for c in &children[lead..settled] {
                self.record_printed(entry_key(c));
            }
            self.printed_any = true;
            through = settled;
            self.through = children[settled - 1].id.clone();
        }

        let overlay_rows = overlay.map_or(0, |g| g.rows.min(rows.saturating_sub(2)));
        let top = bottom_of(through);
        let live_total = total.saturating_sub(top);
        let layer = host.layer_rows().unwrap_or(0);
        let max_app_rows = rows.saturating_sub(1 + overlay_rows).max(1);
        let show = (live_total + layer).min(max_app_rows).max(1);
        let content = show.saturating_sub(layer);
        let from = total.saturating_sub(content).max(top);
        let painted = host.stage_slice(from, show, true);
        let combined_grid = if let Some(ov) = overlay.filter(|_| overlay_rows > 0) {
            let mut g = Grid::new(cols, show + overlay_rows);
            g.blit_rows(0, &painted.grid);
            g.blit_rows(show, ov);
            g.limit_colors(host.colors);
            g.cursor = painted.grid.cursor;
            g
        } else {
            painted.grid.clone()
        };
        let total_show = combined_grid.rows;

        let row = match self
            .last
            .as_ref()
            .filter(|last| !fresh && last.rows == total_show && last.cols == cols)
        {
            Some(last) => combined_grid.diff_relative(last, out),
            None => {
                out.push_str("\x1b[J");
                for y in 0..total_show {
                    out.push_str(&combined_grid.row_sgr(y));
                    if y + 1 < total_show {
                        out.push_str("\r\n");
                    }
                }
                out.push('\r');
                total_show - 1
            }
        };

        self.live = total_show;
        let (target_row, col) = match combined_grid.cursor {
            Some((cx, cy)) => (cy.min(total_show - 1), Some(cx)),
            None => (total_show - 1, None),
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
        self.last = Some(combined_grid);

        let want_mouse = host.mode == Mode::Inline && host.has_layer();
        if want_mouse != self.mouse {
            out.push_str(if want_mouse {
                "\x1b[?1000h\x1b[?1006h"
            } else {
                "\x1b[?1006l\x1b[?1000l"
            });
            self.mouse = want_mouse;
        }
        if self.mouse && self.queries.len() < MAX_PENDING_QUERIES {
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
        let bounds = painted.grid.bounds();
        for y in 0..rows {
            out.push_str(&painted.grid.row_sgr(y));
            if self.protocol != Protocol::Blocks {
                for (id, r) in &painted.images {
                    let r = r.intersect(bounds);
                    if r.w > 0 && r.h > 0 && r.y + r.h - 1 == y as i32 {
                        if let Some(image) = images.get(*id) {
                            let mut bytes = String::new();
                            self.protocol
                                .write(&mut bytes, image, r.w as usize, r.h as usize);
                            out.push_str("\x1b7");
                            let up = (r.h - 1).min(y as i32);
                            if up > 0 {
                                out.push_str(&format!("\x1b[{up}A"));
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
