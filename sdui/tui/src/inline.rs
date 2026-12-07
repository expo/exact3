//! Inline scrollback transcript host for agent/chat TUIs embedding interactive `X3WD` widgets
//! (`LLP 1211` `Mode::Inline`, `LLP 1210.000`).
//!
//! Settled chat messages flush once into native terminal scrollback via `Grid::row_sgr`, while
//! the active interactive `X3WD` widget updates in-place below via relative ANSI cursor moves
//! (`Grid::diff_relative`) without duplicating or erasing prior scrollback.

use crate::leaves::put_str;
use crate::session::TuiSduiSession;
use crate::surface::TerminalSduiSurface;
use crate::theme::TuiSduiTheme;
use exact_terminal::measure::wrap_text;
use exact_terminal::{CellRect, ColorDepth, Grid, Style};
use std::fmt::Write as _;

/// One settled transcript turn queued to print once into native scrollback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettledTurn {
    pub speaker: String,
    pub body: String,
}

/// Manages settled scrollback turns plus one live interactive SDUI widget tail in normal
/// terminal scrollback mode (no alternate screen).
pub struct InlineSduiTranscript {
    pending_settled: Vec<SettledTurn>,
    printed_count: usize,
    shown_tail: Option<Grid>,
    tail_rows: usize,
    colors: ColorDepth,
}

impl Default for InlineSduiTranscript {
    fn default() -> Self {
        Self::new(ColorDepth::TrueColor)
    }
}

impl InlineSduiTranscript {
    pub fn new(colors: ColorDepth) -> Self {
        Self {
            pending_settled: Vec::new(),
            printed_count: 0,
            shown_tail: None,
            tail_rows: 0,
            colors,
        }
    }

    /// Number of settled turns retired to native scrollback so far.
    pub fn printed_count(&self) -> usize {
        self.printed_count
    }

    /// Queue a settled message to retire once into scrollback on the next [`Self::render_frame`].
    pub fn push_settled(&mut self, speaker: impl Into<String>, body: impl Into<String>) {
        self.pending_settled.push(SettledTurn {
            speaker: speaker.into(),
            body: body.into(),
        });
    }

    /// Render any newly settled turns into scrollback and repaint the optional live interactive
    /// SDUI widget tail in-place below. Appends ANSI escape sequences to `out`.
    pub fn render_frame(
        &mut self,
        session: &TuiSduiSession,
        active_widget: Option<&mut TerminalSduiSurface>,
        cols: usize,
        max_tail_rows: usize,
        theme: &TuiSduiTheme,
        out: &mut String,
    ) {
        let cols = cols.max(16);
        let max_tail_rows = max_tail_rows.clamp(1, 64);

        // If new settled turns arrived, clear the previous live tail before printing them so
        // they land cleanly in scrollback above the live tail.
        if !self.pending_settled.is_empty() {
            self.clear_tail(out);
            let pending = std::mem::take(&mut self.pending_settled);
            for turn in pending {
                self.emit_settled_turn(&turn, cols, theme, out);
                self.printed_count += 1;
            }
        }

        // Paint the active live SDUI widget tail (if any).
        let Some(surface) = active_widget else {
            self.clear_tail(out);
            return;
        };

        let natural_h = surface.measure_height(session, cols as i32).max(1) as usize;
        let tail_h = natural_h.min(max_tail_rows);
        let mut grid = Grid::new(cols, tail_h);
        let rect = CellRect {
            x: 0,
            y: 0,
            w: cols as i32,
            h: tail_h as i32,
        };
        surface.render_into(session, rect, &mut grid, theme);
        grid.limit_colors(self.colors);

        out.push_str("\x1b[?2026h\x1b[?25l");
        match &self.shown_tail {
            Some(prev) if prev.cols == grid.cols && prev.rows == grid.rows => {
                if *prev != grid {
                    if self.tail_rows > 1 {
                        let _ = write!(out, "\x1b[{}A", self.tail_rows - 1);
                    }
                    out.push('\r');
                    let at = grid.diff_relative(prev, out);
                    let down = (grid.rows - 1).saturating_sub(at);
                    if down > 0 {
                        let _ = write!(out, "\x1b[{down}B");
                    }
                    out.push('\r');
                }
            }
            _ => {
                self.clear_tail_inner(out);
                for y in 0..grid.rows {
                    if y > 0 {
                        out.push_str("\r\n");
                    }
                    out.push_str(&grid.row_sgr(y));
                }
                out.push('\r');
            }
        }
        out.push_str("\x1b[?25h\x1b[?2026l");
        self.tail_rows = grid.rows;
        self.shown_tail = Some(grid);
    }

    /// Freeze the currently mounted live widget's final frame into scrollback and reset the tail.
    pub fn retire_active_widget(
        &mut self,
        session: &TuiSduiSession,
        surface: &mut TerminalSduiSurface,
        cols: usize,
        max_rows: usize,
        theme: &TuiSduiTheme,
        out: &mut String,
    ) {
        self.clear_tail(out);
        let cols = cols.max(16);
        let natural_h = surface.measure_height(session, cols as i32).max(1) as usize;
        let h = natural_h.min(max_rows.max(1));
        let mut grid = Grid::new(cols, h);
        surface.render_into(
            session,
            CellRect {
                x: 0,
                y: 0,
                w: cols as i32,
                h: h as i32,
            },
            &mut grid,
            theme,
        );
        grid.limit_colors(self.colors);
        for y in 0..grid.rows {
            out.push_str(&grid.row_sgr(y));
            out.push_str("\r\n");
        }
        self.printed_count += 1;
    }

    /// Move cursor cleanly below any live tail before process exit.
    pub fn finish(&mut self, out: &mut String) {
        if self.tail_rows > 0 {
            out.push_str("\r\n");
            self.tail_rows = 0;
            self.shown_tail = None;
        }
    }

    fn clear_tail(&mut self, out: &mut String) {
        if self.tail_rows == 0 {
            return;
        }
        out.push_str("\x1b[?2026h");
        self.clear_tail_inner(out);
        out.push_str("\x1b[?2026l");
    }

    fn clear_tail_inner(&mut self, out: &mut String) {
        if self.tail_rows > 1 {
            let _ = write!(out, "\x1b[{}A", self.tail_rows - 1);
        }
        if self.tail_rows > 0 {
            out.push_str("\r\x1b[J");
        }
        self.tail_rows = 0;
        self.shown_tail = None;
    }

    fn emit_settled_turn(
        &self,
        turn: &SettledTurn,
        cols: usize,
        theme: &TuiSduiTheme,
        out: &mut String,
    ) {
        let prefix = format!("{}: ", turn.speaker);
        let body_lines = wrap_text(&turn.body, Some(cols.saturating_sub(2).max(8)), false);
        let rows = (1 + body_lines.len()).max(2);
        let mut grid = Grid::new(cols, rows);
        let clip = grid.bounds();
        put_str(
            &mut grid,
            0,
            0,
            &prefix,
            Style {
                fg: Some(theme.fg_accent),
                bold: true,
                ..Style::default()
            },
            clip,
        );
        let body_style = Style {
            fg: Some(theme.fg),
            ..Style::default()
        };
        for (i, line) in body_lines.iter().enumerate() {
            let mut x = 2i32;
            for g in &line.glyphs {
                if x + g.cols as i32 > cols as i32 {
                    break;
                }
                grid.put(x, 1 + i as i32, &g.text, g.cols, body_style, clip);
                x += g.cols as i32;
            }
        }
        grid.limit_colors(self.colors);
        for y in 0..grid.rows {
            out.push_str(&grid.row_sgr(y));
            out.push_str("\r\n");
        }
    }
}
