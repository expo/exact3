//! Stateful terminal SDUI surface: cell-space layout, `SPT1` painting, keyboard focus ring,
//! mouse hit-testing, post-flush arming, and persistent FirstParty Client Islands (`LLP 1210.000`,
//! `LLP 1211`, `LLP 1222.000`).

use crate::layout::{
    build_children_map, collect_subtree_texts, index_nodes, layout_subtree, root_nodes, LayoutNode,
};
use crate::leaves::{draw_box_border, put_str, GraphicsMode};
use crate::paint::{paint_node, paint_refusal_banner, HitEntry, PaintState};
use crate::session::{
    validate_projected_scene, ArenaView, TuiProfile, TuiSduiError, TuiSduiSession,
};
use crate::theme::TuiSduiTheme;
use exact_sdui_host::{ProjectedAction, ProjectedNode, ProjectedScene};
use exact_sdui_wire::NodeKind;
use exact_terminal::{CellRect, Grid, Key, MouseEvent, MouseKind, Style};
use std::collections::{BTreeMap, BTreeSet};

/// Native Rust Client Island mounted inside a `FirstParty` (`X3RS`) `ComponentIsland` slot.
///
/// Instances are keyed by `(node_idx, component_name, slot_name)` so local island state survives
/// server refreshes and section/slot updates, and swaps cleanly when the server mounts a
/// different island component at the same node.
pub trait TerminalIsland {
    /// Minimum cell height requested by this island (default `5`).
    fn min_height(&self) -> i32 {
        5
    }

    /// Receive updated server-projected child texts whenever the server refreshes the island's slot.
    fn update_remote_children(&mut self, _texts: &[String]) {}

    /// Paint the island inside `rect` clipped to `clip`.
    fn render(
        &self,
        rect: CellRect,
        clip: CellRect,
        grid: &mut Grid,
        focused: bool,
        theme: &TuiSduiTheme,
    );

    /// Handle a key event while this island holds focus. Return `true` if consumed.
    fn handle_key(&mut self, _key: &Key) -> bool {
        false
    }

    /// Handle a mouse event inside this island's bounds. Return `true` if consumed.
    fn handle_mouse(&mut self, _mouse: MouseEvent, _rect: CellRect) -> bool {
        false
    }

    /// Handle pasted text while this island holds focus. Return `true` if consumed.
    fn handle_paste(&mut self, _text: &str) -> bool {
        false
    }
}

/// Outcome returned from [`TerminalSduiSurface`] keyboard/mouse/paste dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TuiSduiAction {
    None,
    LocalUpdated,
    WidgetEvent {
        arena_id: u32,
        action: String,
        payload_json: String,
    },
    ServerAction {
        arena_id: u32,
        action_name: String,
        envelope_digest: u64,
    },
    OpenExternal {
        url: String,
        title: String,
    },
}

type IslandFactory = Box<dyn Fn() -> Box<dyn TerminalIsland>>;

/// Stateful TUI view for one isolated SDUI sub-arena (`FirstParty` or `Sandboxed`).
///
/// Mirrors iOS `ExactSduiTreeView.swift` and Android `ExactSduiTreeView.java`: enforces hard
/// profile separation (`512` sandboxed / `4096` first-party node ceilings), preserves Client
/// Islands across refreshes, supports keyboard Tab focus + mouse clicks/wheel/scrubbing, and
/// arms interactive targets strictly after paint (post-flush arming, LLP 1211 D6).
pub struct TerminalSduiSurface {
    pub profile: TuiProfile,
    pub arena_id: u32,
    pub graphics: GraphicsMode,
    pub scroll_y: i32,
    pub content_height: i32,
    pub focused_node: Option<u16>,
    focusables: Vec<u16>,
    armed_nodes: BTreeSet<u16>,
    hits: Vec<HitEntry>,
    last_viewport: CellRect,
    chart_scrub: BTreeMap<u16, usize>,
    input_carets: BTreeMap<u16, usize>,
    spinner_tick: usize,
    island_factories: BTreeMap<(String, String), IslandFactory>,
    mounted_islands: BTreeMap<(u16, String, String), Box<dyn TerminalIsland>>,
    refusal_banner: Option<String>,
}

impl TerminalSduiSurface {
    pub fn new(profile: TuiProfile, arena_id: u32) -> Self {
        Self {
            profile,
            arena_id,
            graphics: GraphicsMode::Unicode,
            scroll_y: 0,
            content_height: 0,
            focused_node: None,
            focusables: Vec::new(),
            armed_nodes: BTreeSet::new(),
            hits: Vec::new(),
            last_viewport: CellRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            chart_scrub: BTreeMap::new(),
            input_carets: BTreeMap::new(),
            spinner_tick: 0,
            island_factories: BTreeMap::new(),
            mounted_islands: BTreeMap::new(),
            refusal_banner: None,
        }
    }

    /// Register a `FirstParty` Client Island factory for `(component, slot)`.
    pub fn register_island<F>(
        &mut self,
        component: impl Into<String>,
        slot: impl Into<String>,
        f: F,
    ) where
        F: Fn() -> Box<dyn TerminalIsland> + 'static,
    {
        self.island_factories
            .insert((component.into(), slot.into()), Box::new(f));
    }

    /// Advance the `deferred-slot` spinner frame.
    pub fn tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
    }

    /// Current refusal banner message if the last render refused a scene fail-closed.
    pub fn refusal_banner(&self) -> Option<&str> {
        self.refusal_banner.as_deref()
    }

    /// Currently armed interactive node IDs (populated only after `render_into`).
    pub fn armed_nodes(&self) -> &BTreeSet<u16> {
        &self.armed_nodes
    }

    /// Current focus ring order (populated by `render_into`).
    pub fn focusables(&self) -> &[u16] {
        &self.focusables
    }

    /// Selected scrub datum index for a `<chart>` node, if any.
    pub fn chart_scrub_index(&self, node_idx: u16) -> Option<usize> {
        self.chart_scrub.get(&node_idx).copied()
    }

    /// Borrow a currently mounted Client Island by `(node_idx, component, slot)`.
    pub fn island(
        &self,
        node_idx: u16,
        component: &str,
        slot: &str,
    ) -> Option<&dyn TerminalIsland> {
        self.mounted_islands
            .get(&(node_idx, component.to_owned(), slot.to_owned()))
            .map(|b| b.as_ref())
    }

    /// Measure natural cell height for this surface at width `cols` (used by inline scrollback).
    pub fn measure_height(&self, session: &TuiSduiSession, cols: i32) -> i32 {
        let cols = cols.max(8);
        match session.arena_view(self.arena_id) {
            ArenaView::Empty => 1,
            ArenaView::Fallback { .. } => 4,
            ArenaView::Projected(scene) => {
                if validate_projected_scene(scene, self.profile).is_err() {
                    return 3;
                }
                let by_idx = index_nodes(scene);
                let children_map = build_children_map(scene);
                let roots = root_nodes(scene);
                let mut y = 0i32;
                for &ridx in &roots {
                    let ln = layout_subtree(
                        self.arena_id,
                        session,
                        &self.mounted_islands,
                        &by_idx,
                        &children_map,
                        ridx,
                        0,
                        y,
                        cols,
                    );
                    y += ln.rect.h;
                }
                y.max(1)
            }
        }
    }

    /// Validate and render this surface's live arena from `session` into `grid` inside `rect`.
    /// Returns `true` if a valid scene (or quarantine fallback) rendered; `false` if refused.
    pub fn render_into(
        &mut self,
        session: &TuiSduiSession,
        rect: CellRect,
        grid: &mut Grid,
        theme: &TuiSduiTheme,
    ) -> bool {
        self.last_viewport = rect;
        self.hits.clear();
        self.armed_nodes.clear();
        self.focusables.clear();
        self.refusal_banner = None;

        let clip = rect.intersect(grid.bounds());
        if clip.w <= 0 || clip.h <= 0 {
            return false;
        }

        match session.arena_view(self.arena_id) {
            ArenaView::Empty => {
                put_str(
                    grid,
                    clip.x + 1,
                    clip.y,
                    "… awaiting SDUI frame",
                    Style {
                        fg: Some(theme.fg_muted),
                        faint: true,
                        ..Style::default()
                    },
                    clip,
                );
                self.content_height = 1;
                true
            }
            ArenaView::Fallback { summary, reason } => {
                let box_r = CellRect {
                    x: clip.x,
                    y: clip.y,
                    w: clip.w,
                    h: 4.min(clip.h),
                };
                let bstyle = Style {
                    fg: Some(theme.fg_warning),
                    bg: Some(theme.bg_subtle),
                    ..Style::default()
                };
                draw_box_border(grid, box_r, clip, bstyle, Some(theme.bg_subtle));
                put_str(
                    grid,
                    box_r.x + 2,
                    box_r.y + 1,
                    summary,
                    Style {
                        fg: Some(theme.fg),
                        bg: Some(theme.bg_subtle),
                        bold: true,
                        ..Style::default()
                    },
                    clip,
                );
                if box_r.h >= 4 {
                    put_str(
                        grid,
                        box_r.x + 2,
                        box_r.y + 2,
                        &format!("Static fallback ({reason})"),
                        Style {
                            fg: Some(theme.fg_muted),
                            bg: Some(theme.bg_subtle),
                            faint: true,
                            ..Style::default()
                        },
                        clip,
                    );
                }
                self.content_height = 4;
                true
            }
            ArenaView::Projected(scene) => {
                self.render_projected_scene(session, scene, rect, grid, theme)
            }
        }
    }

    /// Render an explicit `ProjectedScene` directly (also used by fail-closed security tests
    /// verifying profile mismatch, node ceiling, and reserved-tag refusals).
    pub fn render_projected_scene(
        &mut self,
        session: &TuiSduiSession,
        scene: &ProjectedScene,
        rect: CellRect,
        grid: &mut Grid,
        theme: &TuiSduiTheme,
    ) -> bool {
        self.last_viewport = rect;
        self.hits.clear();
        self.armed_nodes.clear();
        self.focusables.clear();
        self.refusal_banner = None;

        let clip = rect.intersect(grid.bounds());
        if clip.w <= 0 || clip.h <= 0 {
            return false;
        }

        if let Err(err) = validate_projected_scene(scene, self.profile) {
            let msg = match err {
                TuiSduiError::ProfileMismatch => format!(
                    "Profile mismatch refused (expected {}, got {})",
                    self.profile.profile_str(),
                    scene.profile
                ),
                TuiSduiError::BudgetExceeded => format!(
                    "Node ceiling refused ({} > {})",
                    scene.nodes.len(),
                    self.profile.max_nodes()
                ),
                other => format!("Invalid scene refused ({other})"),
            };
            paint_refusal_banner(&msg, clip, grid, theme);
            self.refusal_banner = Some(msg);
            self.mounted_islands.clear();
            self.focused_node = None;
            return false;
        }

        let by_idx = index_nodes(scene);
        let children_map = build_children_map(scene);
        let roots = root_nodes(scene);

        // Reconcile mounted Client Islands: keep matching `(node_idx, component, slot)` instances
        // alive across refreshes, create new ones, drop departed/swapped ones, and forward live
        // remote child slot texts.
        self.reconcile_islands(scene, &by_idx, &children_map);

        // Pre-lower any charts once for this frame.
        let charts = session
            .lower_charts(self.arena_id, 360.0, 160.0)
            .unwrap_or_default();

        // Compute content layout width (reserve 1 col on right if we might need a scrollbar).
        let mut layout_w = clip.w;
        let mut laid_out: Vec<LayoutNode> = Vec::with_capacity(roots.len());
        let mut total_h = 0i32;
        for &ridx in &roots {
            let ln = layout_subtree(
                self.arena_id,
                session,
                &self.mounted_islands,
                &by_idx,
                &children_map,
                ridx,
                0,
                total_h,
                layout_w,
            );
            total_h += ln.rect.h;
            laid_out.push(ln);
        }
        let needs_scrollbar = total_h > clip.h && clip.w >= 12;
        if needs_scrollbar {
            layout_w = clip.w - 1;
            laid_out.clear();
            total_h = 0;
            for &ridx in &roots {
                let ln = layout_subtree(
                    self.arena_id,
                    session,
                    &self.mounted_islands,
                    &by_idx,
                    &children_map,
                    ridx,
                    0,
                    total_h,
                    layout_w,
                );
                total_h += ln.rect.h;
                laid_out.push(ln);
            }
        }
        self.content_height = total_h;
        let max_scroll = (total_h - clip.h).max(0);
        self.scroll_y = self.scroll_y.clamp(0, max_scroll);

        // Collect focusable nodes in visual tree order before painting so focus stays valid.
        for ln in &laid_out {
            self.collect_focusables(ln, &by_idx);
        }
        if let Some(cur) = self.focused_node {
            if !self.focusables.contains(&cur) {
                self.focused_node = self.focusables.first().copied();
            }
        } else {
            self.focused_node = self.focusables.first().copied();
        }

        // Paint laid-out tree into `grid` shifted by `(clip.x, clip.y - scroll_y)`.
        let content_clip = CellRect {
            x: clip.x,
            y: clip.y,
            w: layout_w,
            h: clip.h,
        };
        let mut pstate = PaintState {
            arena_id: self.arena_id,
            focused_node: self.focused_node,
            graphics: self.graphics,
            spinner_tick: self.spinner_tick,
            chart_scrub: &self.chart_scrub,
            input_carets: &self.input_carets,
            mounted_islands: &self.mounted_islands,
            armed_nodes: &mut self.armed_nodes,
            hits: &mut self.hits,
        };
        for ln in &laid_out {
            paint_node(
                &mut pstate,
                session,
                &by_idx,
                &charts,
                ln,
                clip.x,
                clip.y - self.scroll_y,
                content_clip,
                grid,
                theme,
            );
        }

        // Paint vertical scrollbar thumb when content overflows viewport.
        if needs_scrollbar {
            let sb_x = clip.x + clip.w - 1;
            let track_h = clip.h.max(1);
            let thumb_h = ((track_h * clip.h) / total_h.max(1)).clamp(1, track_h);
            let thumb_y = if max_scroll == 0 {
                0
            } else {
                (self.scroll_y * (track_h - thumb_h)) / max_scroll
            };
            let track_style = Style {
                fg: Some(theme.border),
                ..Style::default()
            };
            let thumb_style = Style {
                fg: Some(theme.fg_accent),
                ..Style::default()
            };
            for row in 0..track_h {
                let is_thumb = row >= thumb_y && row < thumb_y + thumb_h;
                grid.put(
                    sb_x,
                    clip.y + row,
                    if is_thumb { "┃" } else { "│" },
                    1,
                    if is_thumb { thumb_style } else { track_style },
                    clip,
                );
            }
        }

        true
    }

    fn reconcile_islands(
        &mut self,
        scene: &ProjectedScene,
        by_idx: &BTreeMap<u16, &ProjectedNode>,
        children_map: &BTreeMap<u16, Vec<u16>>,
    ) {
        let mut live_keys: BTreeSet<(u16, String, String)> = BTreeSet::new();
        for node in &scene.nodes {
            if node.kind != NodeKind::ComponentIsland {
                continue;
            }
            let Some((comp, slot)) = &node.island else {
                continue;
            };
            let factory_key = (comp.clone(), slot.clone());
            if !self.island_factories.contains_key(&factory_key) {
                continue;
            }
            let inst_key = (node.node_idx, comp.clone(), slot.clone());
            live_keys.insert(inst_key.clone());
            if !self.mounted_islands.contains_key(&inst_key) {
                if let Some(factory) = self.island_factories.get(&factory_key) {
                    self.mounted_islands.insert(inst_key.clone(), factory());
                }
            }
            if let Some(inst) = self.mounted_islands.get_mut(&inst_key) {
                let mut child_texts = Vec::new();
                collect_subtree_texts(node.node_idx, by_idx, children_map, &mut child_texts);
                inst.update_remote_children(&child_texts);
            }
        }
        self.mounted_islands.retain(|k, _| live_keys.contains(k));
    }

    fn collect_focusables(&mut self, ln: &LayoutNode, by_idx: &BTreeMap<u16, &ProjectedNode>) {
        if let Some(node) = by_idx.get(&ln.node_idx) {
            if self.is_focusable(node) {
                self.focusables.push(node.node_idx);
            }
            if node.kind == NodeKind::ComponentIsland
                && node.island.as_ref().is_some_and(|(c, s)| {
                    self.mounted_islands
                        .contains_key(&(node.node_idx, c.clone(), s.clone()))
                })
            {
                return;
            }
        }
        for ch in &ln.children {
            self.collect_focusables(ch, by_idx);
        }
    }

    fn is_focusable(&self, node: &ProjectedNode) -> bool {
        match node.kind {
            NodeKind::Button
            | NodeKind::Slider
            | NodeKind::Switch
            | NodeKind::Input
            | NodeKind::Chart
            | NodeKind::PreviewCard => true,
            NodeKind::ComponentIsland => node.island.as_ref().is_some_and(|(c, s)| {
                self.mounted_islands
                    .contains_key(&(node.node_idx, c.clone(), s.clone()))
            }),
            _ => false,
        }
    }

    /// Handle a keyboard event on this surface (Tab focus ring, slider/switch/input/button/chart
    /// dispatch, island delegation, and viewport scrolling). Respects post-flush arming.
    pub fn handle_key(&mut self, session: &mut TuiSduiSession, key: &Key) -> TuiSduiAction {
        // Focus ring traversal always works when focusables exist.
        match key {
            Key::Named("Tab") => {
                if self.advance_focus(1) {
                    self.ensure_focused_visible();
                    return TuiSduiAction::LocalUpdated;
                }
                return TuiSduiAction::None;
            }
            Key::BackTab => {
                if self.advance_focus(-1) {
                    self.ensure_focused_visible();
                    return TuiSduiAction::LocalUpdated;
                }
                return TuiSduiAction::None;
            }
            Key::Named("PageDown") => {
                let step = (self.last_viewport.h - 2).max(1);
                let max_s = (self.content_height - self.last_viewport.h).max(0);
                let next = (self.scroll_y + step).min(max_s);
                if next != self.scroll_y {
                    self.scroll_y = next;
                    return TuiSduiAction::LocalUpdated;
                }
                return TuiSduiAction::None;
            }
            Key::Named("PageUp") => {
                let step = (self.last_viewport.h - 2).max(1);
                let next = (self.scroll_y - step).max(0);
                if next != self.scroll_y {
                    self.scroll_y = next;
                    return TuiSduiAction::LocalUpdated;
                }
                return TuiSduiAction::None;
            }
            _ => {}
        }

        let Some(node_idx) = self.focused_node else {
            return TuiSduiAction::None;
        };
        // Post-flush arming guard: never activate a control that has not been painted yet.
        if !self.armed_nodes.contains(&node_idx) {
            return TuiSduiAction::None;
        }

        let Some(node) = self.find_node_cloned(session, node_idx) else {
            return TuiSduiAction::None;
        };

        match node.kind {
            NodeKind::ComponentIsland => {
                if let Some((comp, slot)) = &node.island {
                    let key_id = (node_idx, comp.clone(), slot.clone());
                    if let Some(inst) = self.mounted_islands.get_mut(&key_id) {
                        if inst.handle_key(key) {
                            return TuiSduiAction::LocalUpdated;
                        }
                    }
                }
                TuiSduiAction::None
            }
            NodeKind::Button => {
                if matches!(key, Key::Named("Enter") | Key::Char(' ')) {
                    return self.activate_button(session, &node);
                }
                TuiSduiAction::None
            }
            NodeKind::Switch => {
                if matches!(key, Key::Named("Enter") | Key::Char(' ')) {
                    if let Some(cell) = node.bound_cell {
                        let next = !node.bool_value.unwrap_or(false);
                        if session
                            .set_widget_bool_cell(self.arena_id, cell, next)
                            .is_ok()
                        {
                            return TuiSduiAction::LocalUpdated;
                        }
                    }
                }
                TuiSduiAction::None
            }
            NodeKind::Slider => {
                let Some(cell) = node.bound_cell else {
                    return TuiSduiAction::None;
                };
                let min = node.min.unwrap_or(0.0);
                let max = node.max.unwrap_or(100.0);
                let step = node
                    .step
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .unwrap_or_else(|| ((max - min) / 20.0).max(1.0));
                let cur = node.number_value.unwrap_or(min);
                let next = match key {
                    Key::Named("ArrowRight") | Key::Char('+') | Key::Char('=') | Key::Char('l') => {
                        Some((cur + step).min(max))
                    }
                    Key::Named("ArrowLeft") | Key::Char('-') | Key::Char('h') => {
                        Some((cur - step).max(min))
                    }
                    Key::Named("Home") => Some(min),
                    Key::Named("End") => Some(max),
                    _ => None,
                };
                if let Some(v) = next {
                    let snapped = snap_slider(v, min, max, step);
                    if session
                        .set_widget_number_cell(self.arena_id, cell, snapped)
                        .is_ok()
                    {
                        return TuiSduiAction::LocalUpdated;
                    }
                }
                TuiSduiAction::None
            }
            NodeKind::Input => {
                let Some(cell) = node.bound_cell else {
                    return TuiSduiAction::None;
                };
                let mut text = node.value.unwrap_or_default();
                let mut chars: Vec<char> = text.chars().collect();
                let mut caret = self
                    .input_carets
                    .get(&node_idx)
                    .copied()
                    .unwrap_or(chars.len())
                    .min(chars.len());
                let mut changed = false;
                match key {
                    Key::Char(c) if !c.is_control() => {
                        chars.insert(caret, *c);
                        caret += 1;
                        changed = true;
                    }
                    Key::Named("Backspace") if caret > 0 => {
                        caret -= 1;
                        chars.remove(caret);
                        changed = true;
                    }
                    Key::Named("Delete") if caret < chars.len() => {
                        chars.remove(caret);
                        changed = true;
                    }
                    Key::Named("ArrowLeft") if caret > 0 => {
                        caret -= 1;
                        self.input_carets.insert(node_idx, caret);
                        return TuiSduiAction::LocalUpdated;
                    }
                    Key::Named("ArrowRight") if caret < chars.len() => {
                        caret += 1;
                        self.input_carets.insert(node_idx, caret);
                        return TuiSduiAction::LocalUpdated;
                    }
                    Key::Named("Home") => {
                        self.input_carets.insert(node_idx, 0);
                        return TuiSduiAction::LocalUpdated;
                    }
                    Key::Named("End") => {
                        self.input_carets.insert(node_idx, chars.len());
                        return TuiSduiAction::LocalUpdated;
                    }
                    _ => {}
                }
                if changed {
                    text = chars.into_iter().collect();
                    if session
                        .set_widget_string_cell(self.arena_id, cell, &text)
                        .is_ok()
                    {
                        self.input_carets.insert(node_idx, caret);
                        return TuiSduiAction::LocalUpdated;
                    }
                }
                TuiSduiAction::None
            }
            NodeKind::Chart => {
                let count = self
                    .hits
                    .iter()
                    .find(|h| h.node_idx == node_idx)
                    .map(|h| h.chart_point_count)
                    .unwrap_or(0);
                if count == 0 {
                    return TuiSduiAction::None;
                }
                let cur = self
                    .chart_scrub
                    .get(&node_idx)
                    .copied()
                    .unwrap_or(count.saturating_sub(1));
                let next = match key {
                    Key::Named("ArrowLeft") | Key::Char('h') => Some(cur.saturating_sub(1)),
                    Key::Named("ArrowRight") | Key::Char('l') => Some((cur + 1).min(count - 1)),
                    Key::Named("Home") => Some(0),
                    Key::Named("End") => Some(count - 1),
                    _ => None,
                };
                if let Some(i) = next {
                    self.chart_scrub.insert(node_idx, i);
                    return TuiSduiAction::LocalUpdated;
                }
                TuiSduiAction::None
            }
            NodeKind::PreviewCard => {
                if matches!(key, Key::Named("Enter") | Key::Char(' ')) {
                    let url = session
                        .preview_url(self.arena_id, node_idx)
                        .unwrap_or_else(|| "about:blank".into());
                    let title = node.label.unwrap_or_else(|| node.text.clone());
                    return TuiSduiAction::OpenExternal { url, title };
                }
                TuiSduiAction::None
            }
            _ => TuiSduiAction::None,
        }
    }

    /// Handle pasted text on the currently focused input or Client Island.
    pub fn handle_paste(&mut self, session: &mut TuiSduiSession, text: &str) -> TuiSduiAction {
        let Some(node_idx) = self.focused_node else {
            return TuiSduiAction::None;
        };
        if !self.armed_nodes.contains(&node_idx) {
            return TuiSduiAction::None;
        }
        let Some(node) = self.find_node_cloned(session, node_idx) else {
            return TuiSduiAction::None;
        };
        match node.kind {
            NodeKind::ComponentIsland => {
                if let Some((comp, slot)) = &node.island {
                    let key_id = (node_idx, comp.clone(), slot.clone());
                    if let Some(inst) = self.mounted_islands.get_mut(&key_id) {
                        if inst.handle_paste(text) {
                            return TuiSduiAction::LocalUpdated;
                        }
                    }
                }
                TuiSduiAction::None
            }
            NodeKind::Input => {
                let Some(cell) = node.bound_cell else {
                    return TuiSduiAction::None;
                };
                let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                if clean.is_empty() {
                    return TuiSduiAction::None;
                }
                let mut cur: Vec<char> = node.value.unwrap_or_default().chars().collect();
                let caret = self
                    .input_carets
                    .get(&node_idx)
                    .copied()
                    .unwrap_or(cur.len())
                    .min(cur.len());
                let insert_chars: Vec<char> = clean.chars().collect();
                let new_caret = caret + insert_chars.len();
                cur.splice(caret..caret, insert_chars);
                let next: String = cur.into_iter().collect();
                if session
                    .set_widget_string_cell(self.arena_id, cell, &next)
                    .is_ok()
                {
                    self.input_carets.insert(node_idx, new_caret);
                    return TuiSduiAction::LocalUpdated;
                }
                TuiSduiAction::None
            }
            _ => TuiSduiAction::None,
        }
    }

    /// Handle an SGR mouse event inside this surface (clicks, slider drags, chart scrub, wheel).
    pub fn handle_mouse(
        &mut self,
        session: &mut TuiSduiSession,
        mouse: MouseEvent,
    ) -> TuiSduiAction {
        if !self.last_viewport.contains(mouse.col, mouse.row) {
            return TuiSduiAction::None;
        }
        match mouse.kind {
            MouseKind::WheelUp => {
                let next = (self.scroll_y - 3).max(0);
                if next != self.scroll_y {
                    self.scroll_y = next;
                    return TuiSduiAction::LocalUpdated;
                }
                return TuiSduiAction::None;
            }
            MouseKind::WheelDown => {
                let max_s = (self.content_height - self.last_viewport.h).max(0);
                let next = (self.scroll_y + 3).min(max_s);
                if next != self.scroll_y {
                    self.scroll_y = next;
                    return TuiSduiAction::LocalUpdated;
                }
                return TuiSduiAction::None;
            }
            MouseKind::Down => {}
            _ => return TuiSduiAction::None,
        }

        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(mouse.col, mouse.row))
            .cloned()
        else {
            return TuiSduiAction::None;
        };
        if !self.armed_nodes.contains(&hit.node_idx) {
            return TuiSduiAction::None;
        }

        self.focused_node = Some(hit.node_idx);
        let Some(node) = self.find_node_cloned(session, hit.node_idx) else {
            return TuiSduiAction::None;
        };

        match hit.kind {
            NodeKind::Button => self.activate_button(session, &node),
            NodeKind::Switch => {
                if let Some(cell) = node.bound_cell {
                    let next = !node.bool_value.unwrap_or(false);
                    if session
                        .set_widget_bool_cell(self.arena_id, cell, next)
                        .is_ok()
                    {
                        return TuiSduiAction::LocalUpdated;
                    }
                }
                TuiSduiAction::LocalUpdated
            }
            NodeKind::Slider => {
                if let Some(cell) = node.bound_cell {
                    if hit.track_rect.w > 1 {
                        let rel = ((mouse.col - hit.track_rect.x) as f64
                            / (hit.track_rect.w - 1) as f64)
                            .clamp(0.0, 1.0);
                        let min = node.min.unwrap_or(0.0);
                        let max = node.max.unwrap_or(100.0);
                        let step = node
                            .step
                            .filter(|s| s.is_finite() && *s > 0.0)
                            .unwrap_or_else(|| ((max - min) / 20.0).max(1.0));
                        let snapped = snap_slider(min + rel * (max - min), min, max, step);
                        let _ = session.set_widget_number_cell(self.arena_id, cell, snapped);
                    }
                }
                TuiSduiAction::LocalUpdated
            }
            NodeKind::Chart => {
                if hit.chart_point_count > 0 && hit.track_rect.w > 1 {
                    let rel = ((mouse.col - hit.track_rect.x) as f64
                        / (hit.track_rect.w - 1) as f64)
                        .clamp(0.0, 1.0);
                    let idx = ((rel * (hit.chart_point_count - 1) as f64).round() as usize)
                        .min(hit.chart_point_count - 1);
                    self.chart_scrub.insert(hit.node_idx, idx);
                }
                TuiSduiAction::LocalUpdated
            }
            NodeKind::PreviewCard => {
                let url = session
                    .preview_url(self.arena_id, hit.node_idx)
                    .unwrap_or_else(|| "about:blank".into());
                let title = node.label.unwrap_or_else(|| node.text.clone());
                TuiSduiAction::OpenExternal { url, title }
            }
            NodeKind::ComponentIsland => {
                if let Some((comp, slot)) = &node.island {
                    let key_id = (hit.node_idx, comp.clone(), slot.clone());
                    if let Some(inst) = self.mounted_islands.get_mut(&key_id) {
                        let _ = inst.handle_mouse(mouse, hit.rect);
                    }
                }
                TuiSduiAction::LocalUpdated
            }
            NodeKind::Input => {
                let len = node.value.as_deref().map_or(0, |s| s.chars().count());
                self.input_carets.insert(hit.node_idx, len);
                TuiSduiAction::LocalUpdated
            }
            _ => TuiSduiAction::LocalUpdated,
        }
    }

    fn activate_button(&self, session: &mut TuiSduiSession, node: &ProjectedNode) -> TuiSduiAction {
        match &node.action {
            ProjectedAction::Local { .. } => {
                match session.press_widget_button(self.arena_id, node.node_idx, true) {
                    Ok(outcome) => {
                        if let Some((action, payload_json)) = outcome.emitted_event {
                            TuiSduiAction::WidgetEvent {
                                arena_id: self.arena_id,
                                action,
                                payload_json,
                            }
                        } else {
                            TuiSduiAction::LocalUpdated
                        }
                    }
                    Err(_) => TuiSduiAction::None,
                }
            }
            ProjectedAction::ServerAction { .. } => {
                match session.invoke_remote_action(self.arena_id, node.node_idx) {
                    Ok(dispatched) => TuiSduiAction::ServerAction {
                        arena_id: self.arena_id,
                        action_name: dispatched.action_name,
                        envelope_digest: dispatched.envelope_digest,
                    },
                    Err(_) => TuiSduiAction::None,
                }
            }
            ProjectedAction::None => TuiSduiAction::None,
        }
    }

    fn advance_focus(&mut self, delta: isize) -> bool {
        if self.focusables.is_empty() {
            self.focused_node = None;
            return false;
        }
        let len = self.focusables.len() as isize;
        let next_idx = match self
            .focused_node
            .and_then(|f| self.focusables.iter().position(|&id| id == f))
        {
            Some(pos) => ((pos as isize + delta).rem_euclid(len)) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    self.focusables.len() - 1
                }
            }
        };
        self.focused_node = Some(self.focusables[next_idx]);
        true
    }

    fn ensure_focused_visible(&mut self) {
        let Some(fid) = self.focused_node else {
            return;
        };
        let Some(hit) = self.hits.iter().find(|h| h.node_idx == fid) else {
            return;
        };
        if hit.rect.y < self.last_viewport.y {
            self.scroll_y = (self.scroll_y - (self.last_viewport.y - hit.rect.y)).max(0);
        } else if hit.rect.y + hit.rect.h > self.last_viewport.y + self.last_viewport.h {
            let diff = (hit.rect.y + hit.rect.h) - (self.last_viewport.y + self.last_viewport.h);
            let max_s = (self.content_height - self.last_viewport.h).max(0);
            self.scroll_y = (self.scroll_y + diff).min(max_s);
        }
    }

    fn find_node_cloned(&self, session: &TuiSduiSession, node_idx: u16) -> Option<ProjectedNode> {
        let scene = session
            .validated_scene(self.arena_id, self.profile)
            .ok()??;
        scene.nodes.iter().find(|n| n.node_idx == node_idx).cloned()
    }
}

fn snap_slider(val: f64, min: f64, max: f64, step: f64) -> f64 {
    let clamped = val.clamp(min, max);
    if step <= 0.0 || !step.is_finite() {
        return clamped;
    }
    let steps = ((clamped - min) / step).round();
    let snapped = min + steps * step;
    // Clean floating-point noise (e.g. 6.750000000000001 -> 6.75).
    ((snapped * 1e6).round() / 1e6).clamp(min, max)
}
