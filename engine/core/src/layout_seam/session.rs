use super::*;
use crate::{demand::ViewQuery, journal::Write, CoreSession, Turn};
use alloc::boxed::Box;

impl CoreSession {
    pub fn with_text_measurer(session_id: u64, measurer: Box<dyn TextMeasurer>) -> Self {
        let mut s = Self::new(session_id);
        s.measurer = Some(measurer);
        s
    }
    pub fn layout_counters(&self) -> LayoutCounters {
        self.layout.counters()
    }
    pub fn computed_style(&self, id: SlotId) -> Option<&ComputedStyle> {
        self.layout.style(id)
    }
    pub(crate) fn flush_layout(&mut self) -> Result<(), CoreFault> {
        self.layout.flush(
            &mut self.scratch.journal,
            self.measurer.as_deref().unwrap_or(&Monospace),
        )
    }
}
impl Turn<'_> {
    pub fn layout_node(
        &mut self,
        text: &str,
        parent: Option<SlotId>,
        kind: LayoutKind,
        space: Constraints,
        site: StyleSite,
    ) -> Result<SlotId, CoreFault> {
        let id = self.create_text(text)?;
        self.stage(|s| {
            let Some(Write::Create(_, text)) = s.scratch.writes.last() else {
                return Err(CoreFault::StaleSlot);
            };
            let row = LayoutRow {
                kind,
                text: text.clone(),
                site,
                state: SelectorState::default(),
                style: ComputedStyle::default(),
                inline: InlineStyle::default(),
                parent,
                subscribers: [None; 4],
                inherit_next: [None; 4],
                inherit_prev: [None; 4],
                first: None,
                last: None,
                prev: None,
                next: None,
                available: Available::root(space.validate()?),
                measured: Measurement::default(),
                rect: Rect::default(),
                baseline: 0,
                dirty: false,
                participates: false,
            };
            s.layout.mount(id, row, &mut s.scratch.journal)?;
            if let Some(p) = parent {
                s.append_child(p, id)?;
            }
            Ok(id)
        })
    }
    pub fn selector_state(&mut self, id: SlotId, change: StateChange) -> Result<(), CoreFault> {
        self.stage(|s| {
            let row = s.layout.edit(id, &mut s.scratch.journal)?;
            if row.site.event(&mut row.state, change)? {
                s.layout.restyle(id, &mut s.scratch.journal)?;
            }
            Ok(())
        })
    }
    pub fn set_style_value(
        &mut self,
        id: SlotId,
        property: StylePropId,
        value: Option<StyleOperand>,
    ) -> Result<(), CoreFault> {
        self.stage(|s| {
            if s.layout
                .edit(id, &mut s.scratch.journal)?
                .inline
                .set(property, value)?
            {
                s.layout.restyle(id, &mut s.scratch.journal)?;
            }
            Ok(())
        })
    }
    pub fn set_layout_style(&mut self, id: SlotId, site: StyleSite) -> Result<(), CoreFault> {
        self.stage(|s| {
            let r = s.layout.edit(id, &mut s.scratch.journal)?;
            r.site = site;
            let last = r.parent.is_some() && r.next.is_none();
            r.site.last(&mut r.state, last)?;
            s.layout.restyle(id, &mut s.scratch.journal)
        })
    }
    pub fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        self.stage(|s| {
            let space = space.validate()?;
            let row = s.layout.row(id)?;
            if row.parent.is_some() {
                return Err(CoreFault::TypeMismatch);
            }
            if row.available.space != space {
                s.layout.edit(id, &mut s.scratch.journal)?.available = Available::root(space);
                s.layout.invalidate(id, &mut s.scratch.journal)?;
            }
            Ok(())
        })
    }
}
impl ViewQuery<'_, '_> {
    pub fn layout(&mut self, id: SlotId) -> Result<LayoutOutput, CoreFault> {
        self.turn.guarded(|s| {
            s.flush_layout()?;
            s.layout.output(id).ok_or(CoreFault::StaleSlot)
        })
    }
    pub fn computed_style(&mut self, id: SlotId) -> Result<ComputedStyle, CoreFault> {
        self.turn
            .guarded(|s| s.layout.style(id).ok_or(CoreFault::StaleSlot)?.try_copy())
    }
}
