//! Scroll and observation handling for `CoreEngine` (split from `input.rs` to stay under the
//! 1,500-line source cap).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Settle an initial or resized virtualized viewport on its engine owner,
    /// before freezing the revision. No additional host input or action fires.
    pub fn prepare_list_viewports(&mut self) -> Result<(), Verdict> {
        if const { SELECT & exact_core_plan::WINDOWS == 0 } {
            return Ok(());
        }
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        if !self.view.status.ready(session.core()) {
            return Ok(());
        }
        for id in session.virtualized_list_slots() {
            let Some(offset) = self
                .session
                .as_ref()
                .and_then(|s| s.unmeasured_window_offset(id))
            else {
                continue;
            };
            self.scroll_window(id, ScrollMotion::Offset(offset), offset, &mut Vec::new())?;
        }
        Ok(())
    }

    pub(super) fn scroll(
        &mut self,
        node: u32,
        motion: ScrollMotion,
        writes: &mut Vec<Write>,
    ) -> Result<Option<ScrollPosition>, Verdict> {
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        let reader = session.reader();
        let id = self
            .view
            .numbers
            .resolve(&reader, node)
            .ok_or(Verdict::AppRefused)?;
        if !matches!(
            self.view.sites.site(session.core(), id),
            Some((Kind::Scroll, _))
        ) {
            return Err(Verdict::AppRefused);
        }
        if self.covers(id, node) {
            return Err(Verdict::Dropped);
        }
        #[cfg(exact_native)]
        if !self.view.covered_headers.is_empty() {
            let mut leaving = Vec::new();
            let mut cur = Some(id);
            while let Some(slot) = cur {
                if self.view.covered_headers.contains(&slot) {
                    leaving.push(slot);
                }
                cur = reader
                    .get(slot)
                    .and_then(|n| n.layout)
                    .and_then(|l| l.parent);
            }
            if !leaving.is_empty() {
                for &slot in &leaving {
                    self.view.covered_headers.remove(&slot);
                }
                if let Some(session) = self.session.as_mut() {
                    let _ = session.set_covered_headers(&leaving, &[]);
                }
            }
        }
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        #[cfg(test)]
        if self.tests.seed == Seed::ChildWalk {
            let _ = self.texts(node);
        }
        let apply = |old, max| match motion {
            ScrollMotion::Start => 0.,
            ScrollMotion::End => max,
            ScrollMotion::By(by) => old + by,
            ScrollMotion::Offset(at) => at,
        };
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            let remeasures = session.window_remeasures(id);
            if let Some((offset, maximum)) = session.observed_window_position(id) {
                let mut at: f64 = apply(offset, maximum);
                if !at.is_finite() {
                    return Err(Verdict::AppRefused);
                }
                let reaches = at > maximum && !matches!(motion, ScrollMotion::End);
                let mut maximum = maximum;
                if remeasures && reaches {
                    self.scroll_window(id, ScrollMotion::Offset(offset), offset, writes)?;
                    let session = self.session.as_ref().ok_or(Verdict::Ended)?;
                    let (offset, measured) = session
                        .observed_window_position(id)
                        .ok_or(Verdict::AppRefused)?;
                    maximum = measured;
                    at = apply(offset, maximum);
                    if !at.is_finite() {
                        return Err(Verdict::AppRefused);
                    }
                }
                return self.scroll_window(id, motion, at.clamp(0., maximum), writes);
            }
        }
        let core = session.core();
        let layout = core.layout_output(id).ok_or(Verdict::AppRefused)?;
        let extended = core.layout_extended(id);
        let port = layout.scroll_port(extended);
        let style = core.computed_style(id).ok_or(Verdict::AppRefused)?;
        let horizontal = style.display == exact_core::style_ir::Display::Flex
            && style.flex_direction == exact_core::style_ir::FlexDirection::Row;
        // Layout includes reachable overflow and end padding. Its receipt only
        // carries vertical bounds, and a box without a scrollport has none.
        let maximum = if !horizontal && extended.and_then(|e| e.scroll).is_some() {
            port.maximum
        } else {
            let (origin, client, side) = if horizontal {
                (port.left, port.width, 1)
            } else {
                (port.top, port.height, 2)
            };
            let padding = match style.padding[side] {
                exact_core::style_ir::StyleValue::Length(units) => f64::from(units) / 64.,
                _ => 0.,
            };
            let order = session.reader().child_order(id);
            let mut extent = 0.0_f64;
            for child in (0..order.len()).filter_map(|i| core.layout_output(order.get(i)?)) {
                let r = child.rect;
                let edge = if horizontal {
                    r.x + r.width
                } else {
                    r.y + r.height
                };
                extent = extent.max(f64::from(edge) / 64. - f64::from(origin));
            }
            (extent + padding - f64::from(client)).max(0.)
        };
        let next = apply(self.view.numbers.scroll_offset(id), maximum);
        if !next.is_finite() {
            return Err(Verdict::AppRefused);
        }
        let offset = next.clamp(0.0, maximum);
        self.view.numbers.remember_offset(id, offset);
        Ok(Some(ScrollPosition { offset, maximum }))
    }

    #[inline(never)]
    fn scroll_window(
        &mut self,
        id: exact_core::SlotId,
        motion: ScrollMotion,
        mut offset: f64,
        writes: &mut Vec<Write>,
    ) -> Result<Option<ScrollPosition>, Verdict> {
        let first_write = writes.len();
        let mut initial = None;
        for _ in 0..10_000 {
            let frame = self
                .session
                .as_mut()
                .unwrap()
                .report_window(id, offset)
                .map_err(|error| {
                    use exact_core::{CoreFault, CoreVerdict, RefusalCause};
                    use exact_core_plan::ActionError;
                    let reason = match error {
                        ActionError::Core(
                            CoreVerdict::Refused(RefusalCause::Fault(f))
                            | CoreVerdict::InvalidPlan(f),
                        ) => refusal::Reason::Named(match f {
                            CoreFault::IntegerOverflow => "list.extent-range",
                            CoreFault::LayoutRefused(k) => k.key(),
                            _ => "list.window-layout",
                        }),
                        ActionError::Core(_) => refusal::Reason::Named("list.window-layout"),
                        _ => refusal::Reason::delivery(None, error).0,
                    };
                    self.log.refused.push((self.recorded(), reason));
                    Verdict::CommitRefused
                })?;
            self.view.status.changed(false);
            let reached_kind = if frame.reached_start {
                Some(exact_plan::EventKind::Reachstart)
            } else if frame.reached {
                Some(exact_plan::EventKind::Reachend)
            } else {
                None
            };
            if let Some(kind) = reached_kind {
                let repeated = initial.is_some();
                let before = initial.get_or_insert_with(|| {
                    let session = self.session.as_ref().unwrap();
                    let action = session.handler(id, kind).expect("edge receiver");
                    self.plan
                        .action(action)
                        .writes
                        .iter()
                        .filter_map(|row| {
                            let slot = self.plan.write(row).slot;
                            Some((slot, session.slot(slot)?.clone()))
                        })
                        .collect::<alloc::collections::BTreeMap<_, _>>()
                });
                let verdict = self.deliver_action(id, kind, None, writes);
                if repeated {
                    writes.truncate(first_write);
                    let session = self.session.as_ref().unwrap();
                    for (&slot, old) in before.iter() {
                        let current = session.slot(slot).expect("live root slot");
                        if old != current {
                            let after = journal::write(&self.plan, slot, current);
                            if after.value != journal::write(&self.plan, slot, old).value {
                                writes.push(after);
                            }
                        }
                    }
                }
                if verdict != Verdict::Accepted {
                    let session = self.session.as_mut().unwrap();
                    if kind == exact_plan::EventKind::Reachstart {
                        session.rearm_window_start(id);
                    } else {
                        session.rearm_window_end(id);
                    }
                    return Err(verdict);
                }
            }
            let Some((corrected, maximum)) = self.session.as_ref().unwrap().window_position(id)
            else {
                return Ok(None);
            };
            let next = if matches!(motion, ScrollMotion::End) {
                maximum
            } else {
                corrected.clamp(0., maximum)
            };
            if reached_kind.is_none()
                && frame.measured
                && next == frame.offset
                && maximum == frame.maximum
            {
                return Ok(Some(ScrollPosition {
                    offset: next,
                    maximum,
                }));
            }
            offset = next;
        }
        self.log.refused.push((
            self.recorded(),
            refusal::Reason::Named("list.window-settlement"),
        ));
        Err(Verdict::AppRefused)
    }

    pub(super) fn observed(
        &mut self,
        record: Observation,
        value: &[u8],
        writes: &mut Vec<Write>,
    ) -> Verdict {
        use exact_scene::{Observed, Phase};
        let is_scroll = Observed::of(record.kind) == Some(Observed::Scroll);
        let shown = {
            let scene = self.view.scene.snapshot();
            let rev_ok = if is_scroll {
                record.revision <= scene.header.revision
            } else {
                record.revision == scene.header.revision
            };
            rev_ok
                && scene
                    .item(record.node)
                    .is_some_and(|item| item.node.generation == record.node_generation)
        };
        if !shown || self.view.status.recovering() {
            return Verdict::Dropped;
        }
        let Ok(text) = exact_engine_api::observation_text(record, value) else {
            return Verdict::Dropped;
        };
        match (Observed::of(record.kind), Phase::of(record.phase)) {
            #[cfg(exact_native)]
            (Some(Observed::Composition | Observed::Value), Some(phase))
                if self.receiver.captured || self.view.sites.field_policy =>
            {
                self.field_observation(record, phase, text, value, writes)
            }
            (Some(Observed::Composition | Observed::Value), Some(phase)) => {
                if !self
                    .view
                    .scene
                    .snapshot()
                    .item(record.node)
                    .is_some_and(|item| item.node.flags & exact_scene::flag::EDITABLE != 0)
                {
                    return Verdict::Dropped;
                }
                if (Observed::of(record.kind) == Some(Observed::Composition)
                    && matches!(phase, Phase::Began | Phase::Changed))
                    || phase == Phase::Cancelled
                {
                    Verdict::Accepted
                } else {
                    self.dispatch(
                        &mut Event::Text {
                            node: record.node,
                            text: text.into(),
                        },
                        writes,
                    )
                }
            }
            (Some(Observed::Focus), Some(_))
            | (Some(Observed::Navigation | Observed::Scroll), Some(Phase::Cancelled)) => {
                Verdict::Accepted
            }
            (Some(Observed::Navigation), Some(Phase::Completed)) if self.plan.router.is_some() => {
                self.back(writes)
            }
            (Some(Observed::Navigation), Some(_)) => Verdict::Accepted,
            (Some(Observed::Scroll), Some(_)) => {
                let offset = text.parse::<f64>().ok().filter(|n| n.is_finite());
                let Some(offset) = offset else {
                    return Verdict::Dropped;
                };
                match self.scroll(record.node, ScrollMotion::Offset(offset), writes) {
                    Ok(_) => Verdict::Accepted,
                    Err(Verdict::CommitRefused) => Verdict::CommitRefused,
                    Err(_) => Verdict::Dropped,
                }
            }
            _ => Verdict::Dropped,
        }
    }
}
