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
    pub reached: bool,
}

impl<const DATA: bool, const SELECT: u16> Session<DATA, SELECT> {
    pub(super) fn list(&self, id: SlotId) -> Option<&List> {
        if SELECT & crate::LISTS == 0 {
            return None;
        }
        let region = self.state.as_ref()?.region.as_ref()?;
        if region.position.parent != id {
            return None;
        }
        region.rows.as_ref()?.1.downcast_ref()
    }
    pub fn window_position(&self, id: SlotId) -> Option<(f64, f64)> {
        let l = self.list(id)?;
        let port = f64::from(self.core.scroll_port(id)?.height);
        Some((l.offset, (l.index.borrow().total_height() - port).max(0.)))
    }
    pub fn rearm_window_end(&mut self, id: SlotId) {
        if let Some(region) = self.state.as_mut().and_then(|s| s.region.as_mut()) {
            if region.position.parent == id {
                if let Some(l) = region
                    .rows
                    .as_mut()
                    .and_then(|r| r.1.downcast_mut::<List>())
                {
                    l.edge_armed = true
                }
            }
        }
    }
    pub fn report_window(&mut self, id: SlotId, offset: f64) -> Result<WindowFeedback, CoreFault> {
        let old = self.list(id).ok_or(CoreFault::StaleSlot)?;
        let port = self.core.scroll_port(id).ok_or(CoreFault::InvalidPlan)?;
        let (height, width) = (f64::from(port.height), f64::from(port.width));
        let body = self.core.body_font();
        let reader = self.core.reader();
        let geometry = old.index.clone();
        let zeroes = old.zeroes.clone();
        let before = geometry.borrow().total_height();
        let mut next = old.clone();
        let mut measure = || -> Result<(), IndexError> {
            let mut index = geometry.borrow_mut();
            index.arm();
            zeroes.borrow_mut().arm();
            let anchor = index.capture_anchor(offset, old.port.map_or(height, |s| s.0), false)?;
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
                    let key = &old.items[i].identity;
                    let mut zeroes = zeroes.borrow_mut();
                    if size == 0. && !zeroes.contains(key) {
                        zeroes.insert(key);
                    } else if size > 0. && zeroes.contains(key) {
                        zeroes.remove(key);
                    }
                }
            }
            next.offset = index.restore_anchor(&anchor, height)?;
            next.port = Some((height, width, body));
            Ok(())
        };
        if measure().is_err() {
            geometry.borrow_mut().rollback();
            zeroes.borrow_mut().rollback();
            return Err(CoreFault::InvalidPlan);
        }
        let state = self.state.as_ref().unwrap();
        let region = state.region.as_ref().unwrap();
        let publish_row = crate::field::repeated::<SELECT>(state.columns::<SELECT>());
        let program = rows::Program {
            member_questions: None,
            links: region.rows.as_ref().unwrap().0,
            program: region.program.as_ref(),
            theme: state.theme,
            positions: region.positions,
            publish: &publish_row,
        };
        let changes = BTreeMap::new();
        let mut image = Image::<DATA>::new(state, &changes);
        let baked = self.styles.as_ref().and_then(|s| s.values());
        let res = self.core.turn(|turn| {
            turn.with_baked_styles(baked, |turn| {
                next.update(
                    list(region.rows.as_ref().unwrap().1.as_ref()),
                    &program,
                    &self.plan,
                    turn,
                    id,
                    &mut image,
                    &BTreeSet::new(),
                    &region.live,
                    &LocalWrites::new(),
                )
                .map_err(|e| match e {
                    rows::Failure::Fault(f) => f,
                    rows::Failure::Trap(e) if e.constraint().is_some() => {
                        CoreFault::IntegerOverflow
                    }
                    rows::Failure::Trap(_) => CoreFault::InvalidPlan,
                })
            })
        });
        let patch = match res {
            Ok(patch) => patch,
            Err(verdict) => {
                geometry.borrow_mut().rollback();
                zeroes.borrow_mut().rollback();
                return Err(match verdict {
                    CoreVerdict::Refused(exact_core::RefusalCause::Fault(f))
                    | CoreVerdict::InvalidPlan(f) => f,
                    _ => CoreFault::ResourceExhausted,
                });
            }
        };
        geometry.borrow_mut().disarm();
        zeroes.borrow_mut().disarm();
        let handles = self.handler(id, EventKind::Reachend).is_some();
        let region = self.state.as_mut().unwrap().region.as_mut().unwrap();
        let l = list_mut(region.rows.as_mut().unwrap().1.as_mut());
        patch.install(l, &mut region.live);
        let index = geometry.borrow();
        let window = index
            .window(l.offset, height, [None, None])
            .map_err(|_| CoreFault::InvalidPlan)?;
        let measured = window.overscan.is_empty() || index.range_measured(window.overscan);
        let reached = |l: &List| -> Result<bool, CoreFault> {
            let range = index
                .window_led(
                    l.offset,
                    height,
                    l.options.margin.resolve(height),
                    [None, None],
                )
                .map_err(|_| CoreFault::InvalidPlan)?;
            Ok(index
                .len()
                .checked_sub(1)
                .is_some_and(|i| range.segments.iter().any(|r| r.contains(&i))))
        };
        let within = reached(l)?;
        if measured && !within {
            l.edge_armed = true
        }
        let edge = handles && l.edge_armed && within;
        if edge {
            l.edge_armed = false;
        }
        let total = index.total_height();
        Ok(WindowFeedback {
            offset: l.offset,
            maximum: (total - height).max(0.),
            measured: measured && total == before,
            reached: edge,
        })
    }
}
