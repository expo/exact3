//! Focus traversal, scroll synchronization, keyboard, mouse, and paste handling
//! for [`Host`] (`LLP 1211` D3/D5).

use crate::host::{After, CallHandler, Host, HttpHandler, Mode};
use crate::keys::{Key, MouseEvent, MouseKind};
use crate::pointer::{hit_test, primary_scroller, scroller_at, Hit};
use crate::ROW;
use exact_core_engine::{CoreEngine, DataPath};
use exact_engine_api::{Engine, Event, ScrollMotion, ScrollPosition};
use exact_scene::Kind;
use unicode_segmentation::UnicodeSegmentation;

impl<
        C: CallHandler,
        H: HttpHandler,
        const DATA: bool,
        const EDITS: bool,
        const ROUTES: bool,
        const SELECT: u32,
    > Host<C, H, DATA, EDITS, ROUTES, SELECT>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    /// Handle a decoded keyboard input against the presented frame (LLP 1211 D5).
    pub fn handle_key(&mut self, key: Key) -> Result<After, String> {
        // Hard exit on Ctrl-\.
        if key == Key::Ctrl('\\') {
            return Ok(After::Quit);
        }

        // First let any bound Contract `key=` handler observe the chord.
        // On an editable field, normal text-editing keys (printable chars, Backspace,
        // Delete, Left/Right/Home/End) still fall through to field editing so a field
        // can bind `key=` for Tab/Enter/ArrowUp/ArrowDown without losing typing.
        let chord = key.chord();
        let editing_focused = self.focus.is_some_and(|f| self.is_editable(f));
        let is_field_edit_key = matches!(
            key,
            Key::Char(_)
                | Key::Named("Backspace" | "Delete" | "ArrowLeft" | "ArrowRight" | "Home" | "End")
        );
        let active_modal = self
            .companion
            .open_modals
            .last()
            .and_then(|id| self.find_by_id(id));
        if !(editing_focused && is_field_edit_key)
            && self
                .engine
                .dispatch_terminal_key(self.focus, active_modal, &chord)?
        {
            self.settle()?;
            return Ok(if self.closed {
                After::Quit
            } else {
                After::Continue
            });
        }

        // Unhandled Ctrl-C exits cleanly.
        if key == Key::Ctrl('c') {
            return Ok(After::Quit);
        }

        // Tab / Shift+Tab traverse focusable controls in modal scope.
        if key == Key::Named("Tab") || key == Key::BackTab {
            let order = self.focusable_order();
            if !order.is_empty() {
                let next = match self.focus.and_then(|f| order.iter().position(|&x| x == f)) {
                    Some(idx) if key == Key::BackTab => {
                        if idx == 0 {
                            order.len() - 1
                        } else {
                            idx - 1
                        }
                    }
                    Some(idx) => (idx + 1) % order.len(),
                    None => 0,
                };
                self.focus = Some(order[next]);
                self.sync_caret_to_end(order[next]);
                self.scroll_node_into_view(order[next], "nearest");
                self.generation = self.generation.wrapping_add(1);
            }
            return Ok(After::Continue);
        }

        // Check `aria-keyshortcuts` when not typing printable chars into an editable field.
        // Only armed controls (already flushed to screen in `commit_presented`) can fire,
        // preventing typed-ahead keys from prematurely activating newly mounted UI (LLP 1211 D3).
        let editing = self.focus.is_some_and(|f| self.is_editable(f));
        if !editing || matches!(key, Key::Ctrl(_) | Key::Named("Escape")) {
            if let Some(target) = self.match_shortcut(&chord) {
                if self.is_armed(target) {
                    self.press_node(target)?;
                    return Ok(if self.closed {
                        After::Quit
                    } else {
                        After::Continue
                    });
                }
            }
        }

        // Escape closes the topmost open modal (firing `cancel`), or navigates Back.
        if key == Key::Named("Escape") {
            if let Some(top_modal) = self.companion.open_modals.last().cloned() {
                let dlg = self.find_by_id(&top_modal);
                if dlg.is_some_and(|d| self.is_armed(d)) {
                    self.engine.dismiss_terminal_modal(&top_modal, dlg)?;
                    self.settle()?;
                }
                return Ok(if self.closed {
                    After::Quit
                } else {
                    After::Continue
                });
            }
            self.engine.post(Event::Back);
            self.settle()?;
            return Ok(After::Continue);
        }

        // Editable field typing & caret motion (gated on post-flush arming).
        if let Some(node) = self
            .focus
            .filter(|&f| self.is_editable(f) && self.is_armed(f))
        {
            if let Some(after) = self.handle_field_key(node, &key)? {
                return Ok(after);
            }
        }

        // Focused pressable activation on Enter/Space (gated on post-flush arming).
        if matches!(key, Key::Named("Enter") | Key::Char(' ')) {
            if let Some(node) = self.focus.filter(|&n| self.is_armed(n)) {
                self.press_node(node)?;
                return Ok(if self.closed {
                    After::Quit
                } else {
                    After::Continue
                });
            }
        }

        // Arrow navigation among controls or scrolling the primary scroller.
        // Inside an open modal dialog, ArrowUp/ArrowDown (and j/k when not editing)
        // step focus across modal controls and keep the focused control scrolled into view.
        let in_modal = self.has_layer() && self.focusable_order().len() > 1;
        match key {
            Key::Named("ArrowDown") | Key::Char('j') => {
                if in_modal {
                    self.move_focus(1);
                } else if !self.scroll_primary(ROW) {
                    self.move_focus(1);
                }
            }
            Key::Named("ArrowUp") | Key::Char('k') => {
                if in_modal {
                    self.move_focus(-1);
                } else if !self.scroll_primary(-ROW) {
                    self.move_focus(-1);
                }
            }
            Key::Named("PageDown") => {
                let step = (self.rows.saturating_sub(2).max(1)) as f32 * ROW;
                self.scroll_primary(step);
            }
            Key::Named("PageUp") => {
                let step = (self.rows.saturating_sub(2).max(1)) as f32 * ROW;
                self.scroll_primary(-step);
            }
            Key::Named("Home") | Key::Char('g') => {
                self.scroll_primary_to(0.0);
            }
            Key::Named("End") | Key::Char('G') => {
                self.scroll_primary_to(f32::INFINITY);
            }
            _ => {}
        }
        Ok(After::Continue)
    }

    fn handle_field_key(&mut self, node: u32, key: &Key) -> Result<Option<After>, String> {
        let multiline = self.is_multiline(node);
        let mut text = self.current_field_text(node);
        let mut clusters: Vec<String> = text.graphemes(true).map(str::to_string).collect();
        let pos = self.caret.min(clusters.len());
        let has_key_handler = self.companion.nodes.get(&node).is_some_and(|m| m.has_key);
        let is_eol = |g: &String| g == "\n" || g == "\r" || g == "\r\n";
        let insert_newline = multiline
            && match key {
                Key::Ctrl('j') => true,
                Key::Named("Enter") => !has_key_handler,
                Key::Chord(c) => c == "Shift+Enter" || c == "Alt+Enter",
                _ => false,
            };
        if insert_newline {
            clusters.insert(pos, "\n".to_string());
            text = clusters.concat();
            self.caret = pos + 1;
            self.field_text.insert(node, text.clone());
            self.engine.post(Event::Text { node, text });
            self.settle()?;
            return Ok(Some(After::Continue));
        }
        if multiline && *key == Key::Named("Enter") && has_key_handler {
            return Ok(Some(After::Continue));
        }
        match *key {
            Key::Char(c) if !c.is_control() => {
                clusters.insert(pos, c.to_string());
                text = clusters.concat();
                self.caret = pos + 1;
                self.field_text.insert(node, text.clone());
                self.engine.post(Event::Text { node, text });
                self.settle()?;
                return Ok(Some(After::Continue));
            }
            Key::Named("Backspace") => {
                if pos > 0 {
                    clusters.remove(pos - 1);
                    text = clusters.concat();
                    self.caret = pos - 1;
                    self.field_text.insert(node, text.clone());
                    self.engine.post(Event::Text { node, text });
                    self.settle()?;
                }
                return Ok(Some(After::Continue));
            }
            Key::Named("Delete") => {
                if pos < clusters.len() {
                    clusters.remove(pos);
                    text = clusters.concat();
                    self.field_text.insert(node, text.clone());
                    self.engine.post(Event::Text { node, text });
                    self.settle()?;
                }
                return Ok(Some(After::Continue));
            }
            Key::Named("ArrowLeft") => {
                self.caret = pos.saturating_sub(1);
                self.generation = self.generation.wrapping_add(1);
                return Ok(Some(After::Continue));
            }
            Key::Named("ArrowRight") => {
                self.caret = (pos + 1).min(clusters.len());
                self.generation = self.generation.wrapping_add(1);
                return Ok(Some(After::Continue));
            }
            Key::Named("ArrowUp") if multiline => {
                let line_start = clusters[..pos]
                    .iter()
                    .rposition(is_eol)
                    .map_or(0, |idx| idx + 1);
                if line_start > 0 {
                    let col = pos - line_start;
                    let prev_end = line_start - 1;
                    let prev_start = clusters[..prev_end]
                        .iter()
                        .rposition(is_eol)
                        .map_or(0, |idx| idx + 1);
                    let prev_len = prev_end - prev_start;
                    self.caret = prev_start + col.min(prev_len);
                    self.generation = self.generation.wrapping_add(1);
                    return Ok(Some(After::Continue));
                }
            }
            Key::Named("ArrowDown") if multiline => {
                if let Some(rel_nl) = clusters[pos..].iter().position(is_eol) {
                    let line_start = clusters[..pos]
                        .iter()
                        .rposition(is_eol)
                        .map_or(0, |idx| idx + 1);
                    let col = pos - line_start;
                    let next_start = pos + rel_nl + 1;
                    let next_end = clusters[next_start..]
                        .iter()
                        .position(is_eol)
                        .map_or(clusters.len(), |r| next_start + r);
                    let next_len = next_end - next_start;
                    self.caret = next_start + col.min(next_len);
                    self.generation = self.generation.wrapping_add(1);
                    return Ok(Some(After::Continue));
                }
            }
            Key::Named("Home") => {
                self.caret = if multiline {
                    clusters[..pos]
                        .iter()
                        .rposition(is_eol)
                        .map_or(0, |idx| idx + 1)
                } else {
                    0
                };
                self.generation = self.generation.wrapping_add(1);
                return Ok(Some(After::Continue));
            }
            Key::Named("End") => {
                self.caret = if multiline {
                    clusters[pos..]
                        .iter()
                        .position(is_eol)
                        .map_or(clusters.len(), |r| pos + r)
                } else {
                    clusters.len()
                };
                self.generation = self.generation.wrapping_add(1);
                return Ok(Some(After::Continue));
            }
            Key::Named("Enter") => {
                // Activate the next armed pressable button (including `appearance="none"` buttons
                // whose scene kind is `Box` with `PRESSABLE` / `has_press`).
                let order = self.focusable_order();
                if let Some(pos_idx) = order.iter().position(|&x| x == node) {
                    if let Some(&btn) = order[pos_idx + 1..].iter().find(|&&id| {
                        let item_pressable = self.snapshot.item(id).is_some_and(|i| {
                            Kind::of(i.node.kind) == Some(Kind::Button)
                                || i.node.flags & exact_scene::flag::PRESSABLE != 0
                        });
                        let meta_pressable =
                            self.companion.nodes.get(&id).is_some_and(|m| m.has_press);
                        item_pressable || meta_pressable
                    }) {
                        if self.is_armed(btn) {
                            self.press_node(btn)?;
                        }
                    }
                }
                return Ok(Some(if self.closed {
                    After::Quit
                } else {
                    After::Continue
                }));
            }
            _ => {}
        }
        Ok(None)
    }

    fn move_focus(&mut self, delta: isize) {
        let order = self.focusable_order();
        if order.is_empty() {
            return;
        }
        let cur = self
            .focus
            .and_then(|f| order.iter().position(|&x| x == f))
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(order.len() as isize) as usize;
        self.focus = Some(order[next]);
        self.sync_caret_to_end(order[next]);
        self.scroll_node_into_view(order[next], "nearest");
        self.generation = self.generation.wrapping_add(1);
    }

    fn match_shortcut(&self, chord: &str) -> Option<u32> {
        for nid in self.focusable_order() {
            if let Some(sc) = self
                .companion
                .nodes
                .get(&nid)
                .and_then(|m| m.aria_keyshortcuts.as_deref())
            {
                if sc.split_ascii_whitespace().any(|tok| tok == chord) {
                    return Some(nid);
                }
            }
        }
        None
    }

    fn apply_scroll_offset(&mut self, node: u32, next: f32, max_off: f32) -> bool {
        let cur = self.scroll.get(&node).copied().unwrap_or(0.0);
        let next = next.clamp(0.0, max_off);
        if (next - cur).abs() < 0.01 {
            return false;
        }
        self.scroll.insert(node, next);
        self.generation = self.generation.wrapping_add(1);
        self.engine.post(Event::Scroll {
            node,
            motion: ScrollMotion::Offset(f64::from(next)),
            position: Some(ScrollPosition {
                offset: f64::from(next),
                maximum: f64::from(max_off),
            }),
        });
        let _ = self.settle();
        true
    }

    /// Scroll the primary presented scroller by `delta_px`.
    pub fn scroll_primary(&mut self, delta_px: f32) -> bool {
        let Some(painted) = self.presented.as_ref() else {
            return false;
        };
        let Some((node, rect, content_h)) = primary_scroller(painted) else {
            return false;
        };
        let view_h = rect.h.max(0) as f32 * ROW;
        let max_off = (content_h - view_h).max(0.0);
        let cur = self.scroll.get(&node).copied().unwrap_or(0.0);
        self.apply_scroll_offset(node, cur + delta_px, max_off)
    }

    fn scroll_primary_to(&mut self, target_px: f32) -> bool {
        let Some(painted) = self.presented.as_ref() else {
            return false;
        };
        let Some((node, rect, content_h)) = primary_scroller(painted) else {
            return false;
        };
        let view_h = rect.h.max(0) as f32 * ROW;
        let max_off = (content_h - view_h).max(0.0);
        self.apply_scroll_offset(node, target_px, max_off)
    }

    /// Handle a mouse event against the presented painting.
    pub fn handle_mouse(&mut self, ev: MouseEvent) -> Result<After, String> {
        let Some(painted) = self.presented.clone() else {
            return Ok(After::Continue);
        };
        let row = if self.mode == Mode::Inline {
            ev.row - self.anchor_row
        } else {
            ev.row
        };
        if row < 0 {
            return Ok(After::Continue);
        }
        match ev.kind {
            MouseKind::Down => match hit_test(&painted, ev.col, row) {
                Hit::Run { href, .. } => {
                    if href.starts_with('/') {
                        self.open_url_route(&href)?;
                    } else {
                        self.opened_urls.push(href);
                    }
                }
                Hit::Node(node) => {
                    self.focus = Some(node);
                    self.generation = self.generation.wrapping_add(1);
                    if self.is_editable(node) {
                        self.sync_caret_to_end(node);
                    } else {
                        self.press_node(node)?;
                    }
                }
                Hit::OutsideLayer | Hit::None => {}
            },
            MouseKind::WheelUp | MouseKind::WheelDown => {
                if let Some((node, rect, content_h)) = scroller_at(&painted, ev.col, row) {
                    let view_h = rect.h.max(0) as f32 * ROW;
                    let max_off = (content_h - view_h).max(0.0);
                    let cur = self.scroll.get(&node).copied().unwrap_or(0.0);
                    let delta = if ev.kind == MouseKind::WheelDown {
                        ROW * 3.0
                    } else {
                        -ROW * 3.0
                    };
                    self.apply_scroll_offset(node, cur + delta, max_off);
                }
            }
            MouseKind::Up | MouseKind::Move => {}
        }
        Ok(After::Continue)
    }

    /// Handle bracketed paste into the focused editable field.
    pub fn handle_paste(&mut self, pasted: &str) -> Result<After, String> {
        if let Some(node) = self
            .focus
            .filter(|&f| self.is_editable(f) && self.is_armed(f))
        {
            let mut text = self.current_field_text(node);
            let mut clusters: Vec<String> = text.graphemes(true).map(str::to_string).collect();
            let pos = self.caret.min(clusters.len());
            let clean: String = if self.is_multiline(node) {
                pasted
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .chars()
                    .filter(|&c| c == '\n' || !c.is_control())
                    .collect()
            } else {
                pasted
                    .chars()
                    .filter_map(|c| match c {
                        '\r' | '\n' => Some(' '),
                        c if c.is_control() => None,
                        c => Some(c),
                    })
                    .collect()
            };
            let added: Vec<String> = clean.graphemes(true).map(str::to_string).collect();
            let added_len = added.len();
            clusters.splice(pos..pos, added);
            text = clusters.concat();
            self.caret = pos + added_len;
            self.field_text.insert(node, text.clone());
            self.engine.post(Event::Text { node, text });
            self.settle()?;
        }
        Ok(After::Continue)
    }
}
