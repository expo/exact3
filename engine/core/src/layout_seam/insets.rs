use super::*;
use alloc::{boxed::Box, collections::BTreeSet, vec::Vec};

/// Hold viewport facts and their reader sets only for sessions that link environment lengths
pub(super) struct Insets {
    pub values: [i32; 4],
    pub env: LayoutEnv,
    readers: Box<dyn Readers>,
}

/// Subscribe visible boxes to each safe-area edge or display scale they read. Hidden boxes resolve the retained sample when shown.
trait Readers {
    /// Subscribe a box to the edges its new style reads and unsubscribe it from those it
    /// no longer reads, entered in the turn's journal first.
    fn mark(
        &mut self,
        id: SlotId,
        before: Option<&ComputedStyle>,
        after: Option<&ComputedStyle>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault>;
    /// Move a box's subscriptions from the edges in `before` to those in `after`: a
    /// mark, or the undo of one.
    fn restore(&mut self, id: SlotId, before: u8, after: u8);
    /// The boxes that read any edge in `edges`, each once, in slot order.
    fn reading(&self, edges: u8) -> Result<Vec<SlotId>, CoreFault>;
}

#[derive(Default)]
// Four physical edges and the display scale share the same transactional reader index.
struct Subscribed([BTreeSet<SlotId>; 5]);

impl Readers for Subscribed {
    fn mark(
        &mut self,
        id: SlotId,
        before: Option<&ComputedStyle>,
        after: Option<&ComputedStyle>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        let before = before.map_or(0, ComputedStyle::inset_readers);
        let after = after.map_or(0, ComputedStyle::inset_readers);
        if before != after {
            j.before_inset_reader(id, after, before)?;
            self.restore(id, before, after);
        }
        Ok(())
    }

    fn restore(&mut self, id: SlotId, before: u8, after: u8) {
        for (edge, readers) in self.0.iter_mut().enumerate() {
            let bit = 1 << edge;
            match (before & bit != 0, after & bit != 0) {
                (false, true) => {
                    readers.insert(id);
                }
                (true, false) => {
                    readers.remove(&id);
                }
                _ => {}
            }
        }
    }

    fn reading(&self, edges: u8) -> Result<Vec<SlotId>, CoreFault> {
        let mut readers = BTreeSet::new();
        for (edge, held) in self.0.iter().enumerate() {
            if edges & (1 << edge) != 0 {
                readers.extend(held.iter().copied());
            }
        }
        let mut out = Vec::new();
        out.try_reserve(readers.len())?;
        out.extend(readers);
        Ok(out)
    }
}

impl Insets {
    /// The box's subscriptions for its style before and after a change, through the link.
    pub(super) fn mark(
        &mut self,
        id: SlotId,
        before: Option<&ComputedStyle>,
        after: Option<&ComputedStyle>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        self.readers.mark(id, before, after, j)
    }
}

impl LayoutSeam {
    pub(super) fn set_insets(
        &mut self,
        values: [i32; 4],
        j: &mut TxnJournal,
        driver: &mut Option<Box<dyn LayoutDriver>>,
    ) -> Result<(), CoreFault> {
        let held = self.insets.as_deref_mut().ok_or(CoreFault::InvalidPlan)?;
        if values == held.values {
            return Ok(());
        }
        let changed = (0..4)
            .filter(|&edge| values[edge] != held.values[edge])
            .fold(0, |edges, edge| edges | 1 << edge);
        let readers = held.readers.reading(changed)?;
        j.before_insets(held.values)?;
        j.before_layout_env(held.env)?;
        held.values = values;
        held.env.safe_area = [
            values[0] as f32 / 64.0,
            values[1] as f32 / 64.0,
            values[2] as f32 / 64.0,
            values[3] as f32 / 64.0,
        ];
        if let Some(driver) = driver.as_deref_mut() {
            driver.set_env(&held.env)?;
        }
        self.needs_flush = true;
        for id in readers {
            self.restyle(id, j, driver)?;
        }
        Ok(())
    }

    pub(super) fn set_layout_env(
        &mut self,
        env: LayoutEnv,
        j: &mut TxnJournal,
        driver: &mut Option<Box<dyn LayoutDriver>>,
    ) -> Result<(), CoreFault> {
        if env.validate().is_err() {
            return Err(CoreFault::OutOfBounds);
        }
        let values = env.safe_area_units().ok_or(CoreFault::OutOfBounds)?;
        let held = self.insets.as_deref_mut().ok_or(CoreFault::InvalidPlan)?;
        if held.env == env && held.values == values {
            return Ok(());
        }
        let changed = (0..4)
            .filter(|&edge| values[edge] != held.values[edge])
            .fold(0, |edges, edge| edges | 1 << edge);
        let changed = if held.env.display_scale != env.display_scale {
            changed | crate::style_ir::DISPLAY_SCALE_READ
        } else {
            changed
        };
        let readers = if changed != 0 {
            held.readers.reading(changed)?
        } else {
            Vec::new()
        };
        if held.values != values {
            j.before_insets(held.values)?;
            held.values = values;
        }
        j.before_layout_env(held.env)?;
        held.env = env;
        if let Some(driver) = driver.as_deref_mut() {
            driver.set_env(&held.env)?;
        }
        self.needs_flush = true;
        for id in readers {
            self.restyle(id, j, driver)?;
        }
        Ok(())
    }

    pub(crate) fn restore_insets(&mut self, values: [i32; 4]) {
        self.insets.as_mut().expect("linked safe-area state").values = values;
    }

    pub(crate) fn restore_layout_env(&mut self, env: LayoutEnv) {
        self.insets.as_mut().expect("linked safe-area state").env = env;
    }

    pub(crate) fn restore_inset_reader(&mut self, id: SlotId, before: u8, after: u8) {
        self.insets
            .as_mut()
            .expect("linked safe-area state")
            .readers
            .restore(id, before, after);
    }

    pub fn layout_env(&self) -> Option<&LayoutEnv> {
        self.insets.as_deref().map(|held| &held.env)
    }
}

pub fn enable(session: &mut crate::CoreSession, values: [i32; 4]) {
    let env = LayoutEnv {
        safe_area: [
            values[0] as f32 / 64.0,
            values[1] as f32 / 64.0,
            values[2] as f32 / 64.0,
            values[3] as f32 / 64.0,
        ],
        ..LayoutEnv::default()
    };
    session.layout.insets = Some(Box::new(Insets {
        values,
        env,
        readers: Box::new(Subscribed::default()),
    }));
    if let Some(driver) = session.layout_links.driver.as_deref_mut() {
        let _ = driver.set_env(&env);
    }
}

/// Enable session-owned `LayoutEnv` storage with an initial full environment sample.
pub fn enable_with_env(session: &mut crate::CoreSession, env: LayoutEnv) {
    let values = env.safe_area_units().unwrap_or([0; 4]);
    session.layout.insets = Some(Box::new(Insets {
        values,
        env,
        readers: Box::new(Subscribed::default()),
    }));
    if let Some(driver) = session.layout_links.driver.as_deref_mut() {
        let _ = driver.set_env(&env);
    }
}

impl crate::Turn<'_> {
    pub fn set_safe_area(&mut self, values: [i32; 4]) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.layout
                .set_insets(values, &mut s.scratch.journal, &mut s.layout_links.driver)
        })
    }

    pub fn set_layout_env(&mut self, env: LayoutEnv) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.layout
                .set_layout_env(env, &mut s.scratch.journal, &mut s.layout_links.driver)
        })
    }
}
