//! Atomic Contract `Plan` live reload, `SurfaceStore` rebind, and host diagnostic overlay
//! for `host/terminal` (LLP 1211.003 D3, D4, D8; LLP 1211.004 D1).

use crate::grid::{CellRect, Grid, Rgb, Style};
use crate::host::{CallHandler, Host, HttpHandler};
use crate::measure::cluster_cols;
use crate::paint::{inner_content_rect, snap_rect};
use crate::surface::SurfaceStore;
use exact_core_engine::{CarryReport, CoreEngine, DataPath, TerminalCompanion};
use exact_engine_api::Engine;
use exact_plan::{Plan, Value};
use exact_scene::{Paint, Snapshot};
use unicode_segmentation::UnicodeSegmentation;

/// Stable node identity key `(authored id, test_id)` used to carry focus, field drafts,
/// scroll offsets, and post-flush arming across a fresh `CoreEngine` (never raw `u32` IDs).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct NodeKey {
    id: Option<String>,
    test_id: Option<String>,
}

impl NodeKey {
    fn from_companion(companion: &TerminalCompanion, nid: u32) -> Option<Self> {
        let meta = companion.nodes.get(&nid)?;
        if meta.id.is_none() && meta.test_id.is_none() {
            return None;
        }
        Some(Self {
            id: meta.id.clone(),
            test_id: meta.test_id.clone(),
        })
    }

    fn resolve(&self, snapshot: &Snapshot, companion: &TerminalCompanion) -> Option<u32> {
        if let Some(id) = self.id.as_deref() {
            for nid in snapshot.all_reading_order() {
                if companion.nodes.get(&nid).and_then(|m| m.id.as_deref()) == Some(id) {
                    return Some(nid);
                }
            }
        }
        if let Some(tid) = self.test_id.as_deref() {
            for nid in snapshot.all_reading_order() {
                if companion.nodes.get(&nid).and_then(|m| m.test_id.as_deref()) == Some(tid) {
                    return Some(nid);
                }
            }
        }
        None
    }
}

/// Summary returned after committing a live Contract `Plan` reload.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReloadReport {
    pub carried_slots: Vec<String>,
    pub reset_slots: Vec<String>,
    pub carried_resources: usize,
    pub route_reset: bool,
    pub retired_tickets: usize,
}

impl From<CarryReport> for ReloadReport {
    fn from(r: CarryReport) -> Self {
        Self {
            carried_slots: r.carried_slots,
            reset_slots: r.reset_slots,
            carried_resources: r.carried_resources,
            route_reset: r.route_reset,
            retired_tickets: 0,
        }
    }
}

/// Off-`self` staged `CoreEngine` ready to commit atomically (zero mutation to live `Host`
/// until [`Host::commit_staged_reload`] runs, P13).
pub struct StagedPlanReload<
    const DATA: bool = true,
    const EDITS: bool = true,
    const ROUTES: bool = true,
    const SELECT: u32 = { u32::MAX },
> {
    engine: CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    engine_id: u64,
    boot_inits: Vec<Option<Value>>,
    snapshot: Snapshot,
    companion: TerminalCompanion,
    report: CarryReport,
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    StagedPlanReload<DATA, EDITS, ROUTES, SELECT>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    /// Inspect the staged plan (e.g. for verifying TS exports before committing).
    pub fn plan(&self) -> &Plan {
        self.engine.plan()
    }
}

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
    /// Stage a fresh `CoreEngine` for `new_plan` completely off-`self`, carrying mutated
    /// root state, route URL, open modals, synchronous `exactSurface("terminal")`, and settled
    /// resource snapshots. Leaves the live `Host` untouched on any error (P13).
    pub fn stage_plan_reload(
        &self,
        new_plan: Plan,
    ) -> Result<StagedPlanReload<DATA, EDITS, ROUTES, SELECT>, String> {
        let next_id = self.engine_id.wrapping_add(1).max(1);
        let surface = self.current_surface_sample();
        let (mut staged_engine, boot_inits, report) =
            self.engine
                .reload_terminal_plan(new_plan, next_id, &self.boot_inits, surface)?;
        let Some((rev, companion)) = staged_engine.take_revision_with_terminal(None)? else {
            return Err("staged terminal plan produced no initial scene revision".into());
        };
        let rev_num = rev.header.revision;
        let mut snapshot = Snapshot::default();
        snapshot.apply(&rev)?;
        staged_engine.acknowledge(exact_engine_api::Acknowledgement {
            session: snapshot.header.session,
            generation: snapshot.header.generation,
            revision: rev_num,
        });
        Ok(StagedPlanReload {
            engine: staged_engine,
            engine_id: next_id,
            boot_inits,
            snapshot,
            companion,
            report,
        })
    }

    /// Atomically commit a previously staged [`StagedPlanReload`] into `self`, retiring old
    /// live tickets, remapping focus/caret/field_text/scroll/named arming, rebinding
    /// `SurfaceStore` without blanking retained frames, and running one settlement pass.
    pub fn commit_staged_reload(
        &mut self,
        staged: StagedPlanReload<DATA, EDITS, ROUTES, SELECT>,
    ) -> Result<ReloadReport, String> {
        let focus_key = self
            .focus
            .and_then(|nid| NodeKey::from_companion(&self.companion, nid));
        let prev_caret = self.caret;
        let prev_fields: Vec<(NodeKey, String)> = self
            .field_text
            .iter()
            .filter_map(|(&nid, text)| {
                NodeKey::from_companion(&self.companion, nid).map(|k| (k, text.clone()))
            })
            .collect();
        let prev_scrolls: Vec<(NodeKey, f32)> = self
            .scroll
            .iter()
            .filter_map(|(&nid, &off)| {
                NodeKey::from_companion(&self.companion, nid).map(|k| (k, off))
            })
            .collect();
        let prev_armed: Vec<(NodeKey, u64)> = self
            .shown_at_frame
            .iter()
            .filter_map(|(&nid, &frame)| {
                NodeKey::from_companion(&self.companion, nid).map(|k| (k, frame))
            })
            .collect();

        let old_tickets = self.engine.drain_terminal_live_tickets();
        let retired_tickets = old_tickets.len();
        if !old_tickets.is_empty() {
            self.calls.on_cancelled(&old_tickets);
        }

        self.engine = staged.engine;
        self.engine_id = staged.engine_id;
        self.boot_inits = staged.boot_inits;
        self.reload_epoch = self.reload_epoch.wrapping_add(1);
        self.snapshot = staged.snapshot;
        self.companion = staged.companion;
        self.pending_ack = None;
        self.pending_commands.clear();
        self.presented = None;
        let calls = &mut self.calls;
        self.images
            .load_companion_with(&self.companion, |src| calls.live_image(src));

        self.field_text.clear();
        for (key, text) in prev_fields {
            if let Some(nid) = key.resolve(&self.snapshot, &self.companion) {
                self.field_text.insert(nid, text);
            }
        }
        self.scroll.clear();
        for (key, off) in prev_scrolls {
            if let Some(nid) = key.resolve(&self.snapshot, &self.companion) {
                self.scroll.insert(nid, off);
            }
        }
        self.shown_at_frame.clear();
        for (key, frame) in prev_armed {
            if let Some(nid) = key.resolve(&self.snapshot, &self.companion) {
                self.shown_at_frame.insert(nid, frame);
            }
        }

        self.focus = focus_key.and_then(|k| k.resolve(&self.snapshot, &self.companion));
        if let Some(f) = self.focus {
            let text_len = self
                .field_text
                .get(&f)
                .or_else(|| self.companion.nodes.get(&f).and_then(|m| m.value.as_ref()))
                .map_or(0, |s| s.graphemes(true).count());
            self.caret = prev_caret.min(text_len);
        } else {
            self.caret = 0;
        }

        self.rebind_surface_layout_after_reload();

        let saved_focus = self.focus;
        let saved_caret = self.caret;
        self.settle()?;
        if let Some(f) = saved_focus.filter(|&f| self.focus == Some(f)) {
            let text_len = self
                .field_text
                .get(&f)
                .or_else(|| self.companion.nodes.get(&f).and_then(|m| m.value.as_ref()))
                .map_or(0, |s| s.graphemes(true).count());
            self.caret = saved_caret.min(text_len);
        }
        self.generation = self.generation.wrapping_add(1);

        let mut report: ReloadReport = staged.report.into();
        report.retired_tickets = retired_tickets;
        Ok(report)
    }

    /// Stage and atomically commit a carry-preserving live Contract `Plan` reload in one call.
    pub fn reload_plan_with_carry(&mut self, new_plan: Plan) -> Result<ReloadReport, String> {
        let staged = self.stage_plan_reload(new_plan)?;
        self.commit_staged_reload(staged)
    }

    /// Install or clear a dev-only runtime VM override for the compiled-in `raster.ibx.ts`
    /// C11 kernel (`LLP 1211.004` D1), bumping `generation` so retained pixel surfaces repaint.
    #[cfg(feature = "kernel-override")]
    pub fn set_raster_override(
        &mut self,
        ov: Option<std::sync::Arc<dyn crate::raster::PixelRasterOverride>>,
    ) {
        self.raster_override = ov;
        self.generation = self.generation.wrapping_add(1);
    }

    fn collect_mounted_surfaces(&self) -> Option<Vec<(String, u32, usize, usize)>> {
        let registered = self.calls.surfaces()?.registered_ids();
        if registered.is_empty() {
            return None;
        }
        let mut mounted = Vec::new();
        for nid in self.snapshot.all_reading_order() {
            if self.snapshot.navigation_covered(nid) {
                continue;
            }
            let Some(meta) = self.companion.nodes.get(&nid) else {
                continue;
            };
            let Some(id) = meta.id.as_deref() else {
                continue;
            };
            if !registered.contains(id) {
                continue;
            }
            let Some((wx, wy, ww, wh)) = self.snapshot.window_frame(nid) else {
                continue;
            };
            let rect = snap_rect(wx, wy, ww, wh);
            let paint_row = self.snapshot.row::<Paint>(nid).map(|(p, _)| *p);
            let inner = inner_content_rect(rect, paint_row);
            mounted.push((
                id.to_string(),
                nid,
                inner.w.max(0) as usize,
                inner.h.max(0) as usize,
            ));
        }
        Some(mounted)
    }

    /// Extract inner content `(cols, rows)` for every mounted element matching a registered
    /// surface ID from the settled `(Snapshot, TerminalCompanion)` — never from `paint()` —
    /// and notify the call handler of any geometry or `mount_gen` changes (`LLP 1211.002` D2).
    pub fn sync_surface_layout(&mut self) {
        let Some(mounted) = self.collect_mounted_surfaces() else {
            return;
        };
        let changed = match self.calls.surfaces() {
            Some(store) => store.sync_layout(&mounted),
            None => Vec::new(),
        };
        if !changed.is_empty() {
            self.calls.on_surfaces_changed(&changed);
        }
    }

    /// Sync surface geometry only if a new surface ID was registered since the last check.
    pub fn sync_surface_layout_if_needed(&mut self) {
        if self
            .calls
            .surfaces()
            .is_some_and(SurfaceStore::take_layout_dirty)
        {
            self.sync_surface_layout();
        }
    }

    /// Record post-flush presentation timing and notify producers of newly presented frames.
    pub fn mark_surfaces_presented(&mut self, flush_ms: u32) {
        let acks = match self.calls.surfaces() {
            Some(store) => store.mark_presented(flush_ms),
            None => return,
        };
        if !acks.is_empty() {
            self.calls.on_surfaces_presented(&acks);
        }
    }

    fn rebind_surface_layout_after_reload(&mut self) {
        let Some(mounted) = self.collect_mounted_surfaces() else {
            return;
        };
        let changed = match self.calls.surfaces() {
            Some(store) => store.rebind_after_reload(&mounted),
            None => Vec::new(),
        };
        if !changed.is_empty() {
            self.calls.on_surfaces_changed(&changed);
        }
    }
}

/// Visual tone for the host-rendered dev reload status strip / error drawer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayTone {
    Info,
    Warn,
    Error,
    Success,
}

/// Render a compact bottom-anchored dev reload status bar (and optional multi-line error
/// detail drawer) into a [`Grid`] for compositing inside fullscreen or inline frames
/// (LLP 1211.003 D4, D8).
pub fn render_overlay_grid(
    cols: usize,
    tone: OverlayTone,
    headline: &str,
    details: &[String],
    max_rows: usize,
) -> Option<Grid> {
    if cols == 0 || max_rows == 0 || (headline.is_empty() && details.is_empty()) {
        return None;
    }
    let detail_count = details.len().min(max_rows.saturating_sub(1));
    let total_rows = (1 + detail_count).min(max_rows);
    let mut grid = Grid::new(cols, total_rows);
    let (bg, fg) = match tone {
        OverlayTone::Info => (Rgb(30, 58, 95), Rgb(220, 236, 255)),
        OverlayTone::Warn => (Rgb(92, 64, 16), Rgb(255, 234, 178)),
        OverlayTone::Error => (Rgb(118, 24, 30), Rgb(255, 224, 224)),
        OverlayTone::Success => (Rgb(22, 78, 44), Rgb(214, 255, 224)),
    };
    let clip = grid.bounds();
    grid.fill(
        CellRect {
            x: 0,
            y: 0,
            w: cols as i32,
            h: total_rows as i32,
        },
        clip,
        bg,
    );
    let put_line = |grid: &mut Grid, y: i32, text: &str, style: Style| {
        let mut x = 0i32;
        for g in text.graphemes(true) {
            if g == "\n" || g == "\r" || g == "\r\n" {
                break;
            }
            if g.chars().any(char::is_control) {
                continue;
            }
            let w = cluster_cols(g);
            if w == 0 {
                continue;
            }
            if x + w as i32 > cols as i32 {
                break;
            }
            grid.put(x, y, g, w, style, clip);
            x += w as i32;
        }
    };
    let head_style = Style {
        fg: Some(fg),
        bg: Some(bg),
        bold: true,
        ..Style::default()
    };
    put_line(&mut grid, 0, headline, head_style);
    let detail_style = Style {
        fg: Some(fg),
        bg: Some(bg),
        ..Style::default()
    };
    for (i, line) in details.iter().take(detail_count).enumerate() {
        put_line(&mut grid, (i + 1) as i32, line, detail_style);
    }
    Some(grid)
}
