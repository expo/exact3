//! Focus traversal, scroll synchronization, keyboard, mouse, and paste handling
//! for [`Host`] (`LLP 1211` D3/D5).

use crate::host::{After, CallHandler, Host, HttpHandler, Mode};
use crate::keys::{Key, MouseEvent, MouseKind};
use crate::paint::FieldLayout;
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
            self.move_focus(key == Key::BackTab);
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
                if in_modal || !self.scroll_primary(ROW) {
                    self.move_focus(false);
                }
            }
            Key::Named("ArrowUp") | Key::Char('k') => {
                if in_modal || !self.scroll_primary(-ROW) {
                    self.move_focus(true);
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

    fn edit_field(
        &mut self,
        node: u32,
        range: std::ops::Range<usize>,
        replacement: &str,
    ) -> Result<(), String> {
        let mut value = self.current_field_text(node);
        let mut boundaries = value.grapheme_indices(true).map(|(i, _)| i);
        let start = boundaries.nth(range.start).unwrap_or(value.len());
        let end = if range.is_empty() {
            start
        } else {
            boundaries.nth(range.len() - 1).unwrap_or(value.len())
        };
        if start == end && replacement.is_empty() {
            return Ok(());
        }
        value.replace_range(start..end, replacement);
        // A combining mark or joiner can merge with either neighbour. Place
        // the caret at the first boundary at or beyond the inserted bytes.
        let after = start + replacement.len();
        self.caret = value
            .grapheme_indices(true)
            .take_while(|&(byte, _)| byte < after)
            .count();
        self.field_text.insert(node, value.clone());
        self.engine.post(Event::Text { node, text: value });
        self.generation = self.generation.wrapping_add(1);
        self.settle()
    }

    fn handle_field_key(&mut self, node: u32, key: &Key) -> Result<Option<After>, String> {
        let multiline = self.is_multiline(node);
        let pos = self.caret;
        let has_key_handler = self.companion.nodes.get(&node).is_some_and(|m| m.has_key);
        let insert_newline = multiline
            && match key {
                Key::Ctrl('j') => true,
                Key::Named("Enter") => !has_key_handler,
                Key::Chord(c) => c == "Shift+Enter" || c == "Alt+Enter",
                _ => false,
            };
        if insert_newline {
            self.edit_field(node, pos..pos, "\n")?;
            return Ok(Some(After::Continue));
        }
        match *key {
            Key::Char(c) if !c.is_control() => {
                self.edit_field(node, pos..pos, c.encode_utf8(&mut [0; 4]))?;
            }
            Key::Named("Backspace") => self.edit_field(node, pos.saturating_sub(1)..pos, "")?,
            Key::Named("Delete") => self.edit_field(node, pos..pos + 1, "")?,
            Key::Named("Enter") if multiline => {}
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
            Key::Named(name) => {
                let text = self.current_field_text(node);
                let len = text.graphemes(true).count();
                let pos = pos.min(len);
                let is_break = |g: &str| matches!(g, "\n" | "\r" | "\r\n");
                let next = match name {
                    "ArrowLeft" => pos.saturating_sub(1),
                    "ArrowRight" => (pos + 1).min(len),
                    "ArrowUp" | "ArrowDown" if multiline => {
                        let Some(field) = self
                            .presented
                            .as_ref()
                            .and_then(|p| p.fields.iter().find(|f| f.node == node))
                        else {
                            return Ok(Some(After::Continue));
                        };
                        let secure = self.companion.nodes.get(&node).is_some_and(|m| m.secure);
                        FieldLayout::new(&text, field.width, true, secure)
                            .vertical(pos, name == "ArrowUp")
                    }
                    "Home" if multiline => text
                        .graphemes(true)
                        .take(pos)
                        .enumerate()
                        .filter_map(|(i, g)| is_break(g).then_some(i + 1))
                        .last()
                        .unwrap_or(0),
                    "End" if multiline => text
                        .graphemes(true)
                        .skip(pos)
                        .position(is_break)
                        .map_or(len, |i| pos + i),
                    "Home" => 0,
                    "End" => len,
                    _ => return Ok(None),
                };
                if self.caret != next {
                    self.caret = next;
                    self.generation = self.generation.wrapping_add(1);
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(After::Continue))
    }

    fn move_focus(&mut self, back: bool) {
        let mut order = self.focusable_order();
        if back {
            order.reverse();
        }
        // Start after the current control even if only an explicit focus can reach it.
        if let Some(at) = order.iter().position(|&node| Some(node) == self.focus) {
            order.rotate_left(at + 1);
        }
        if let Some(node) = order.into_iter().find(|&node| self.allows_traversal(node)) {
            self.focus = Some(node);
            self.sync_caret_to_end(node);
            self.scroll_node_into_view(node, "nearest");
            self.generation = self.generation.wrapping_add(1);
        }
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
        let Some(painted) = self.presented.as_ref() else {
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
            MouseKind::Down => match hit_test(painted, ev.col, row) {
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
                        self.caret = painted
                            .fields
                            .iter()
                            .find(|f| f.node == node)
                            .map_or(0, |field| field.caret_at(row, ev.col));
                    } else {
                        self.press_node(node)?;
                    }
                }
                Hit::OutsideLayer | Hit::None => {}
            },
            MouseKind::WheelUp | MouseKind::WheelDown => {
                if let Some((node, rect, content_h)) = scroller_at(painted, ev.col, row) {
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
            let multiline = self.is_multiline(node);
            let clean: String = pasted
                .replace("\r\n", "\n")
                .chars()
                .filter_map(|c| match c {
                    '\r' | '\n' => Some(if multiline { '\n' } else { ' ' }),
                    c if c.is_control() => None,
                    c => Some(c),
                })
                .collect();
            self.edit_field(node, self.caret..self.caret, &clean)?;
        }
        Ok(After::Continue)
    }
}
