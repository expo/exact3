//! Measure the currently mounted wrappers before exchanging their window. A refused
//! layout restores both the measurement index and the previously installed rows. A
//! report at another width or another body than the last one's invalidates every
//! measured height first: a row's height can follow either. After a change of body
//! alone the mounted wrappers are then measured, since they stand at the new body.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

pub struct WindowFeedback {
    pub offset: f64,
    pub maximum: f64,
    pub measured: bool,
    pub reached_start: bool,
    pub reached: bool,
}

fn window(state: Option<&State>, id: SlotId) -> Option<(&List, &Instances<Value>)> {
    let region = state?.region.as_ref()?;
    if let Some(windows) = region.windows() {
        let window = windows.get(id)?;
        return Some((&window.list, &window.live));
    }
    if region.position.parent != id {
        return None;
    }
    Some((region.rows.as_ref()?.1.downcast_ref()?, &region.live))
}

impl<const DATA: bool, const SELECT: u32> Session<DATA, SELECT> {
    pub(super) fn list(&self, id: SlotId) -> Option<&List> {
        if const { SELECT & crate::WINDOWS == 0 } {
            return None;
        }
        window(self.state.as_ref(), id).map(|(list, _)| list)
    }

    /// Returns whether `ident` (e.g. `"s:card-1"`) exists in the list's full logical index.
    pub fn list_reorder_has_key(&self, id: SlotId, ident: &str) -> bool {
        self.list(id)
            .is_some_and(|l| l.index.borrow().position(ident).is_some())
    }

    /// Returns the immediate logical successor identity of `ident` in the list, if `ident` exists.
    pub fn list_reorder_next_key(&self, id: SlotId, ident: &str) -> Option<Option<String>> {
        let list = self.list(id)?;
        let idx = list.index.borrow();
        let pos = idx.position(ident)?;
        Some(idx.key(pos + 1).map(str::to_owned))
    }

    /// Records a pending native reorder drop so `List::replace` holds the viewport anchor cleanly.
    pub fn list_remember_reorder_drop(
        &mut self,
        id: SlotId,
        source_ident: String,
        before_ident: Option<String>,
    ) {
        if const { SELECT & crate::WINDOWS == 0 } {
            return;
        }
        if let Some((list, _)) = self.window_mut(id) {
            list.pending_reorder_drop = Some((source_ident, before_ident));
        }
    }

    /// Mounted virtualized list container slots (`LLP 1251.000`).
    /// Returns empty with zero code linked when `WINDOWS == 0`.
    pub fn virtualized_list_slots(&self) -> Vec<SlotId> {
        if const { SELECT & crate::WINDOWS == 0 } {
            return Vec::new();
        }
        let Some(region) = self.state.as_ref().and_then(|s| s.region.as_ref()) else {
            return Vec::new();
        };
        if let Some(windows) = region.windows() {
            return windows.mounted_slots();
        }
        if region
            .rows
            .as_ref()
            .is_some_and(|(_, held)| held.downcast_ref::<List>().is_some())
        {
            return alloc::vec![region.position.parent];
        }
        Vec::new()
    }

    /// Returns the total logical row count of a virtualized list (`LLP 1215.004`).
    pub fn list_total_count(&self, id: SlotId) -> Option<usize> {
        self.list(id).map(List::len)
    }

    /// Seek a virtualized list window named by `id="list_id"` to the logical row matching `key`.
    /// When multiple sibling or nested windows share `list_id`, resolves `(list_id, key)` together
    /// before moving any window so an unrelated sibling is never scrolled or misrouted.
    pub fn seek_window_by_id(&mut self, list_id: &str, key: &Value) -> Result<bool, ActionError> {
        if const { SELECT & crate::WINDOWS == 0 } {
            return Ok(false);
        }
        let ident = match key {
            Value::Number(n) if n.is_finite() => {
                let n = if *n == 0. { 0. } else { *n };
                format!("n:{}", exact_num::Shortest(n))
            }
            Value::Bool(b) => format!("b:{b}"),
            v if v.is_str() => format!("s:{}", v.text()),
            _ => return Ok(false),
        };
        let resolved = {
            let Some(region) = self.state.as_ref().and_then(|s| s.region.as_ref()) else {
                return Ok(false);
            };
            let reader = self.core.reader();
            let matches_id = |slot: SlotId| {
                reader.get(slot).is_some_and(|row| {
                    row.properties
                        .owned(exact_core::scene_delta::StringProperty::Id)
                        .ok()
                        .flatten()
                        .as_deref()
                        == Some(list_id)
                })
            };
            let resolve_slot = |slot: SlotId| -> Option<(SlotId, f64)> {
                if !matches_id(slot) {
                    return None;
                }
                let (list, _) = window(self.state.as_ref(), slot)?;
                let index = list.index.borrow();
                let pos = index.position(&ident)?;
                let top = index.prefix(pos)?;
                let height = self
                    .core
                    .scroll_port(slot)
                    .map_or(0.0, |p| f64::from(p.height));
                let max_offset = (index.total_height() - height).max(0.0);
                if !top.is_finite() || !max_offset.is_finite() {
                    return None;
                }
                Some((slot, top.clamp(0.0, max_offset)))
            };
            if let Some(windows) = region.windows() {
                windows.slots().find_map(resolve_slot)
            } else {
                resolve_slot(region.position.parent)
            }
        };
        let Some((slot, target_offset)) = resolved else {
            return Ok(false);
        };
        let _ = self.report_window(slot, target_offset)?;
        Ok(true)
    }

    fn window_mut(&mut self, id: SlotId) -> Option<(&mut List, &mut Instances<Value>)> {
        let region = self.state.as_mut()?.region.as_mut()?;
        if let Some(payload) = region.program.downcast_mut::<forest::Payload>() {
            let window = payload.windows.get_mut(id)?;
            return Some((&mut window.list, &mut window.live));
        }
        if region.position.parent != id {
            return None;
        }
        Some((region.rows.as_mut()?.1.downcast_mut()?, &mut region.live))
    }

    #[cfg(all(test, debug_assertions))]
    pub(in crate::state) fn compare_unchanged_window_items(&mut self, id: SlotId) {
        self.window_mut(id)
            .expect("window under test")
            .0
            .compare_unchanged = true;
    }

    /// A host with asynchronous viewport feedback needs a complete first
    /// band before publication. Never simulate a scroll or a reach handler.
    pub fn unmeasured_window_offset(&self, id: SlotId) -> Option<f64> {
        let list = self.list(id)?;
        let port = self.core.scroll_port(id)?;
        if list.len() == 0
            || port.width <= 0.
            || port.height <= 0.
            || list.port
                == Some((
                    f64::from(port.height),
                    f64::from(port.width),
                    self.core.body_font(),
                ))
            || [
                EventKind::Reachstart,
                EventKind::Reachend,
                EventKind::Scroll,
            ]
            .iter()
            .any(|kind| self.handler(id, *kind).is_some())
        {
            return None;
        }
        Some(list.offset)
    }

    pub fn window_position(&self, id: SlotId) -> Option<(f64, f64)> {
        let l = self.list(id)?;
        let port = f64::from(self.core.scroll_port(id)?.height);
        Some((l.offset, (l.index.borrow().total_height() - port).max(0.)))
    }

    pub fn observed_window_position(&self, id: SlotId) -> Option<(f64, f64)> {
        let l = self.list(id)?;
        let port = f64::from(self.core.scroll_port(id)?.height);
        Some((
            l.observed_offset,
            (l.index.borrow().total_height() - port).max(0.),
        ))
    }

    /// Whether a mounted row of the window was rendered again since its height was last
    /// measured, so that the extent it reports may be stale until a report measures it.
    pub fn window_remeasures(&self, id: SlotId) -> bool {
        self.list(id).is_some_and(|l| l.remeasure)
    }

    /// Scroll offset interval along the main axis over which the currently mounted,
    /// measured window keeps at least half a viewport of mounted buffer on both sides
    /// and crosses no active end-edge threshold.
    pub fn window_quiet_interval(&self, id: SlotId) -> Option<(f64, f64)> {
        let list = self.list(id)?;
        if list.jump_compact {
            return None;
        }
        let port = self.core.scroll_port(id)?;
        let (height, width) = (f64::from(port.height), f64::from(port.width));
        if height <= 0.0 {
            return None;
        }
        let (last_h, last_w, last_body) = list.port?;
        if last_w != width || last_body != self.core.body_font() || (last_h - height).abs() > 0.5 {
            return None;
        }
        let mut first = None;
        let mut last = None;
        let mut count = 0usize;
        for m in &list.mounted {
            if let Child::Row(i) = m.child {
                if first.is_none() {
                    first = Some(i);
                }
                if let Some(prev) = last {
                    if i != prev + 1 {
                        return None;
                    }
                }
                last = Some(i);
                count += 1;
            }
        }
        let (first, last) = (first?, last?);
        if count != last.checked_sub(first)? + 1 {
            return None;
        }
        let index = list.index.borrow();
        if list.remeasure {
            // A paint change invalidates the height tokens too. Only skip reports
            // if every live wrapper still matches its indexed extent. The next
            // report must measure normally and record the current readers.
            let reader = self.core.reader();
            for m in &list.mounted {
                if let Child::Row(i) = m.child {
                    let height = reader.get(m.slot?)?.frame()[3];
                    if f64::from(height) != index.height(i)? {
                        return None;
                    }
                }
            }
        } else if !index.range_measured(first..(last + 1)) {
            return None;
        }
        let top_first = index.prefix(first)?;
        let bottom_last = index.prefix(last + 1)?;
        // Keep ~0.65× viewport of overscan guard on each side so the quiet band
        // triggers a small (~0.35× viewport) incremental refill well before fast
        // flings can exhaust the 1× viewport overscan, eliminating bursty 15ms frames
        // and any high-speed blank edges.
        let guard = height * 0.65;
        if self.handler(id, EventKind::Scroll).is_some() {
            return None;
        }
        let mut lo = if first == 0 {
            f64::NEG_INFINITY
        } else {
            top_first + guard
        };
        let mut hi = if last + 1 >= index.len() {
            f64::INFINITY
        } else {
            bottom_last - height - guard
        };
        if list.options.follow_end {
            let bottom_edge = (index.total_height() - height - 2.0).max(0.0);
            hi = hi.min(bottom_edge);
        }
        if self.handler(id, EventKind::Reachstart).is_some() {
            if !list.start_armed {
                return None;
            }
            let band = list.options.margin.resolve(height)[0] + height * 2.0;
            let first_bottom = index.prefix(1).unwrap_or(0.0);
            lo = lo.max(first_bottom + band + 1.0);
        }
        if self.handler(id, EventKind::Reachend).is_some() {
            if !list.edge_armed {
                return None;
            }
            let band = list.options.margin.resolve(height)[1] + height * 2.0;
            let last_top = index.prefix(index.len().saturating_sub(1)).unwrap_or(0.0);
            hi = hi.min(last_top - height - band - 1.0);
        }
        (lo < hi).then_some((lo, hi))
    }

    pub fn rearm_window_start(&mut self, id: SlotId) {
        if let Some((list, _)) = self.window_mut(id) {
            list.start_armed = true;
        }
    }

    pub fn rearm_window_end(&mut self, id: SlotId) {
        if let Some((list, _)) = self.window_mut(id) {
            list.edge_armed = true;
        }
    }

    pub fn report_window(
        &mut self,
        id: SlotId,
        offset: f64,
    ) -> Result<WindowFeedback, ActionError> {
        let fault = |f| ActionError::Core(CoreVerdict::Refused(exact_core::RefusalCause::Fault(f)));
        let (old, live) =
            window(self.state.as_ref(), id).ok_or_else(|| fault(CoreFault::StaleSlot))?;
        let handles_start = self.handler(id, EventKind::Reachstart).is_some();
        let handles_end = self.handler(id, EventKind::Reachend).is_some();
        let port = self
            .core
            .scroll_port(id)
            .ok_or_else(|| fault(CoreFault::InvalidPlan))?;
        let (height, width) = (f64::from(port.height), f64::from(port.width));
        let body = self.core.body_font();
        let reader = self.core.reader();
        let geometry = old.index.clone();
        let zeroes = old.zeroes.clone();
        let before = geometry.borrow().total_height();
        let armed = IndexTurn::arm(old);
        let mut next = old.clone();
        // Keep the landing compact through repeated measurements at the same
        // offset. A small new step is still travel and needs the normal buffer.
        let step = offset - old.observed_offset;
        let is_teleport = old.port.is_some() && step.abs() > height * 3.0;
        let same_landing = old.jump_compact && step == 0.;
        next.jump_compact = is_teleport || same_landing;
        // A coalesced report can just cross the jump threshold. Grow the
        // forward buffer continuously from one viewport to one and a half
        // before switching to the fast-fling lead.
        let threshold = height * 0.45;
        next.lead_mult = if old.port.is_none() || is_teleport || height <= 0.0 {
            [1.0, 1.0]
        } else if step.abs() >= threshold {
            let ramp = (step.abs() / threshold).min(1.5);
            let lead = (step.abs() / height * 1.35).clamp(ramp, 3.2);
            if step > 0.0 {
                [1.0, lead]
            } else {
                [lead, 1.0]
            }
        } else if step.abs() < 1.0 {
            match old.port {
                // Opening a pane shortens the viewport without moving the list. Retain
                // the settled band [offset - H, offset + 2H] while H stays within 25%
                // of the live height. Only overscan changes. Anchors and the quiet
                // interval always use the actual port. A further shrink resets the band.
                Some((h, w, font))
                    if step == 0.
                        && !next.jump_compact
                        && !handles_start
                        && !handles_end
                        && !old.options.follow_end
                        && height > 0.
                        && h != height
                        && w == width
                        && font == body =>
                {
                    let [above, below] = old.lead_mult;
                    // A fling only extended one edge. Keep the symmetric part.
                    let retained = h * above.min((1. + below) / 2.);
                    if retained > height && retained <= height * 1.25 {
                        let lead = retained / height;
                        [lead, 2. * lead - 1.]
                    } else {
                        [1., 1.]
                    }
                }
                // Preserve directional lead on subsequent measurement passes.
                _ => old.lead_mult,
            }
        } else {
            [1.0, 1.0]
        };
        let mut measure = || -> Result<(), IndexError> {
            let mut index = geometry.borrow_mut();
            let anchor = index.capture_anchor(
                offset,
                old.port.map_or(height, |s| s.0),
                old.options.follow_end,
            )?;
            // Two invalidations. At another width the mounted rows were laid out for the
            // old one, and their heights are discarded with the rest. At another body
            // they are laid out at the new body already: every height the list holds
            // becomes an estimate, and the mounted rows are measured before they leave.
            let new_width = old.port.is_none_or(|s| s.1 != width);
            let new_body = old.port.is_some_and(|s| s.2 != body);
            if new_width || new_body {
                next.invalidate(&mut index)?
            }
            for m in old.mounted.iter().filter(|_| !new_width) {
                if let Child::Row(i) = m.child {
                    let slot = m.slot.expect("placed wrapper");
                    let size = f64::from(reader.get(slot).expect("live wrapper").frame()[3]);
                    let token = index.measurement_token_at(i).expect("mounted position");
                    index.set_measured_height_at(i, token, size)?;
                    next.measured_reads.record(i, &m.reads);
                    let key = &old.row(i).identity;
                    let mut zeroes = zeroes.borrow_mut();
                    if size == 0. && !zeroes.contains(key) {
                        zeroes.insert(key);
                    } else if size > 0. && zeroes.contains(key) {
                        zeroes.remove(key);
                    }
                }
            }
            next.offset = index.restore_anchor(&anchor, height, Some)?;
            next.port = Some((height, width, body));
            next.remeasure = false;
            Ok(())
        };
        if measure().is_err() {
            return Err(fault(CoreFault::InvalidPlan));
        }
        let state = self.state.as_ref().unwrap();
        let region = state.region.as_ref().unwrap();
        let publish_row = crate::field::repeated::<SELECT>(
            &self.plan,
            state.columns::<SELECT>(),
            self.styles.as_ref().and_then(|s| s.paint()),
        );
        let program = rows::Program {
            member_questions: None,
            page_append: None,
            links: region
                .rows
                .as_ref()
                .map(|(links, _)| *links)
                .or(region.links.kept)
                .ok_or_else(|| fault(CoreFault::InvalidPlan))?,
            program: region.program::<SELECT>(),
            theme: state.theme,
            positions: region.positions,
            publish: &publish_row,
            hook: None,
            enclosing: &[],
        };
        let changes = BTreeMap::new();
        let mut image = Image::<DATA>::new(state, &changes);
        let baked = self.styles.as_ref().and_then(|s| s.values());
        let windows = region.windows();
        let mut diagnostic = None;
        let result = self.core.turn(|turn| {
            turn.with_baked_styles(baked, |turn| {
                let staged = || {
                    let mut outer = None;
                    let writes = LocalWrites::new();
                    let changed = BTreeSet::new();
                    let (change, feedback) = if let Some(windows) = windows {
                        let kept = region.rows.as_ref().map(|(_, kept)| kept.as_ref());
                        let mut sites = windows.sites(program, &changed, &writes, kept);
                        sites.scroll(id, next, armed, &self.plan, &mut image)?;
                        let (mut change, _) = region.finish_windows::<DATA, SELECT>(
                            &self.plan,
                            program,
                            &mut image,
                            &writes,
                            turn,
                            RefCell::new(sites),
                            &mut outer,
                            false,
                        )?;
                        let feedback = change.edited_list(id).feedback(
                            height,
                            before,
                            handles_start,
                            handles_end,
                        )?;
                        (FeedbackChange::Windows(change, outer), feedback)
                    } else {
                        let realized = within(&next.site.frames, &mut image, |scope| {
                            next.realize(
                                old, &program, &self.plan, scope, &changed, live, &writes, false,
                                MAX_STRING,
                            )
                        })?;
                        let mut patch = next.place(old, &program, turn, id, live, realized)?;
                        patch.index_turn = Some(armed);
                        let feedback =
                            patch
                                .list
                                .feedback(height, before, handles_start, handles_end)?;
                        (FeedbackChange::Window(patch), feedback)
                    };
                    let mut journal = core::mem::take(&mut image.journal);
                    if let Some(columns) = state.columns::<SELECT>() {
                        (columns.store.lines)(turn, &mut journal);
                    }
                    let journal = once(journal);
                    self.journal
                        .try_reserve(journal.len())
                        .map_err(|_| CoreFault::AllocationRefused)?;
                    Ok((change, feedback, journal))
                };
                staged().map_err(|failure| feedback_fault(failure, &mut diagnostic))
            })
        });
        let (change, feedback, journal) = result.map_err(|verdict| {
            diagnostic.map_or(ActionError::Core(verdict), |trap| {
                super::super::settlement::region_refusal(&self.plan, trap)
            })
        })?;
        match change {
            FeedbackChange::Windows(changes, outer) => {
                let region = self.state.as_mut().unwrap().region.as_mut().unwrap();
                if let Some(outer) = outer {
                    region.install_region(outer);
                }
                let payload = region
                    .program
                    .downcast_mut::<forest::Payload>()
                    .expect("window registry");
                changes.install(&mut payload.windows);
            }
            FeedbackChange::Window(patch) => {
                let (list, live) = self.window_mut(id).expect("committed window");
                patch.install(list, live);
            }
        }
        self.journal.extend(journal);
        Ok(feedback)
    }
}

enum FeedbackChange {
    Windows(forest::Changes, Option<super::super::RegionChange>),
    Window(Patch),
}

fn feedback_fault(failure: rows::Failure, diagnostic: &mut Option<Trap>) -> CoreFault {
    match failure {
        rows::Failure::Fault(f) => f,
        rows::Failure::Trap(e) => {
            let fault = if e.constraint().is_some() {
                CoreFault::IntegerOverflow
            } else {
                CoreFault::InvalidPlan
            };
            *diagnostic = Some(e);
            fault
        }
    }
}

impl List {
    fn feedback(
        &mut self,
        height: f64,
        before: f64,
        handles_start: bool,
        handles_end: bool,
    ) -> Result<WindowFeedback, CoreFault> {
        let index = self.index.borrow();
        let lead = if self.jump_compact {
            [height * 0.25, height * 0.35]
        } else {
            [height * self.lead_mult[0], height * self.lead_mult[1]]
        };
        let window = index
            .window_led(self.offset, height, lead, [None, None])
            .map_err(|_| CoreFault::InvalidPlan)?;
        let measured = window.overscan.is_empty() || index.range_measured(window.overscan);
        let range = index
            .window_led(
                self.offset,
                height,
                self.options.margin.resolve(height),
                [None, None],
            )
            .map_err(|_| CoreFault::InvalidPlan)?;
        let within_start = index.len() > 0 && range.segments.iter().any(|r| r.contains(&0));
        let within_end = index
            .len()
            .checked_sub(1)
            .is_some_and(|i| range.segments.iter().any(|r| r.contains(&i)));
        if measured && !within_start {
            self.start_armed = true;
        }
        if measured && !within_end {
            self.edge_armed = true;
        }
        let start_edge = handles_start && self.start_armed && within_start;
        let end_edge = !start_edge && handles_end && self.edge_armed && within_end;
        if start_edge {
            self.start_armed = false;
        }
        if end_edge {
            self.edge_armed = false;
        }
        let total = index.total_height();
        self.observed_offset = self.offset;
        Ok(WindowFeedback {
            offset: self.offset,
            maximum: (total - height).max(0.),
            measured: measured && total == before,
            reached_start: start_edge,
            reached: end_edge,
        })
    }
}
