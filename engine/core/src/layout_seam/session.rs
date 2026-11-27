use super::*;
use crate::{demand::ViewQuery, journal::Write, CoreSession, Turn};
use alloc::boxed::Box;

/// Inputs consumed when booting a fresh layout session.
pub struct SessionInputs {
    pub id: u64,
    pub measure: Option<MeasurePoints>,
    pub column: named::FontColumn,
}
impl From<u64> for SessionInputs {
    fn from(id: u64) -> Self {
        Self {
            id,
            measure: None,
            column: Default::default(),
        }
    }
}
impl SessionInputs {
    pub fn with_column(id: u64, index: usize) -> Option<Self> {
        Some(Self {
            id,
            measure: None,
            column: named::FontColumn::from_index(index)?,
        })
    }
    pub fn session(self) -> CoreSession {
        let mut result = CoreSession::new(self.id);
        result.layout.column = self.column;
        result.measurer = self
            .measure
            .map(|callback| Box::new(points::PlatformText(callback)) as Box<dyn TextMeasurer>);
        result
    }
}
impl CoreSession {
    pub fn with_text_measurer(session_id: u64, measurer: Box<dyn TextMeasurer>) -> Self {
        let mut s = Self::new(session_id);
        s.measurer = Some(measurer);
        s
    }
    /// The layout pass measured the children. A scroll reads only the settled container.
    pub fn scroll_port(&self, id: SlotId) -> Option<ScrollPort> {
        let r = self.layout.rows.get(id)?;
        let width = r.available.space.width;
        let border = dimension(r.style.border, width).ok()?;
        let pad = dimension(r.style.padding, width).ok()?;
        let inner = |v| (i64::from(v) - 2 * i64::from(border)).max(0);
        let extent = i64::from(r.measured.height) + 2 * i64::from(pad);
        Some(ScrollPort {
            border: border as f32 / 64.,
            width: inner(r.rect.width) as f32 / 64.,
            height: inner(r.rect.height) as f32 / 64.,
            maximum: (extent - inner(r.rect.height)).max(0) as f64 / 64.,
        })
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
            self.measurer.as_deref().unwrap_or(&MONOSPACE),
        )
    }
}
impl Turn<'_> {
    /// A missing text binding contributes no run. An authored empty run still has metrics.
    pub fn text_present(&mut self, id: SlotId, present: bool) -> Result<(), CoreFault> {
        self.change_kind(id, LayoutKind::AbsentText, LayoutKind::Text, present)
    }
    pub(crate) fn field_multiline(&mut self, id: SlotId, multiline: bool) -> Result<(), CoreFault> {
        self.change_kind(id, LayoutKind::Field, LayoutKind::TextArea, multiline)
    }
    fn change_kind(
        &mut self,
        id: SlotId,
        off: LayoutKind,
        on: LayoutKind,
        enable: bool,
    ) -> Result<(), CoreFault> {
        self.stage(|s| {
            let Some(row) = s.layout.rows.get(id) else {
                return Ok(());
            };
            if (row.kind == off || row.kind == on) && (row.kind == on) != enable {
                let j = &mut s.scratch.journal;
                s.layout.edit(id, j)?.kind = if enable { on } else { off };
                s.layout.invalidate(id, j)?;
            }
            Ok(())
        })
    }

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
                subscribers: [None; 7],
                inherit_next: [None; 7],
                inherit_prev: [None; 7],
                first: None,
                last: None,
                prev: None,
                next: None,
                available: Available::root(space.validate()?),
                measured: Measurement::default(),
                precise: None,
                rect: Rect::default(),
                baseline: 0,
                dirty: false,
                participates: false,
                caption: false,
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
