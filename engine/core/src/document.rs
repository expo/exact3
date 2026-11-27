//! Scoped document continuations run against the candidate solver in the same turn.
use crate::{
    demand::{CellId, DemandValue, RootKind, ViewQuery},
    layout_seam::LayoutOutput,
    style_ir::{ComputedStyle, StyleOperand, StylePropId},
    CoreFault, SlotId, Turn,
};

/// The root of the current outer or nested document request.
pub struct Document<'a, 'session> {
    pub(crate) turn: &'a mut Turn<'session>,
    pub(crate) root: SlotId,
}

fn enter<T>(
    turn: &mut Turn<'_>,
    root: SlotId,
    run: impl FnOnce(&mut Document<'_, '_>) -> Result<T, CoreFault>,
) -> Result<T, CoreFault> {
    let previous = turn.guarded(|s| {
        let output = s.layout.output(root).ok_or(CoreFault::StaleSlot)?;
        if s.scratch.document.is_some() && output.parent != s.scratch.document {
            return Err(CoreFault::InvalidPhase);
        }
        Ok(s.scratch.document.replace(root))
    })?;
    let scoped = turn.session.scope_mark();
    let result = run(&mut Document { turn, root });
    turn.session.scratch.document = previous;
    let cleanup = turn.session.end_scope(scoped);
    turn.guarded(|_| {
        cleanup?;
        result
    })
}

impl ViewQuery<'_, '_> {
    pub fn document<T>(
        &mut self,
        root: SlotId,
        run: impl FnOnce(&mut Document<'_, '_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreFault> {
        enter(self.turn, root, run)
    }
}
impl Document<'_, '_> {
    pub fn nested<T>(
        &mut self,
        child: SlotId,
        run: impl FnOnce(&mut Document<'_, '_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreFault> {
        enter(self.turn, child, run)
    }
    /// A domain trap in an optional style or property binding leaves it unset.
    /// Structural reads and resource faults still refuse the document.
    pub fn optional_binding(&mut self, input: CellId) -> Result<Option<DemandValue>, CoreFault> {
        self.turn
            .guarded(|s| match s.root_read(input, RootKind::IntoView) {
                Ok(value) => Ok(Some(value)),
                Err(CoreFault::DivByZero | CoreFault::OutOfBounds | CoreFault::IntegerOverflow) => {
                    Ok(None)
                }
                Err(fault) => Err(fault),
            })
    }
    pub fn set_text(&mut self, text: &str) -> Result<(), CoreFault> {
        self.turn.set_text(self.root, text)
    }
    pub fn set_style(
        &mut self,
        property: StylePropId,
        value: Option<StyleOperand>,
    ) -> Result<(), CoreFault> {
        self.turn.set_style_value(self.root, property, value)
    }
    pub fn style(&mut self) -> Result<ComputedStyle, CoreFault> {
        ViewQuery { turn: self.turn }.computed_style(self.root)
    }
    pub fn layout(&mut self) -> Result<LayoutOutput, CoreFault> {
        ViewQuery { turn: self.turn }.layout(self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        layout_seam::{Constraints, LayoutKind},
        CoreSession, CoreVerdict, RefusalCause,
    };

    #[test]
    fn following_read_detects_a_document_left_open_by_refusal() {
        for leak in [false, true] {
            let mut s = CoreSession::new(1);
            let root = s
                .turn(|t| {
                    t.layout_node(
                        "prior",
                        None,
                        LayoutKind::Container,
                        Constraints::new(6400, 6400),
                        Default::default(),
                    )
                })
                .unwrap();
            let refused = s.turn(|t| {
                t.into_view(|q| {
                    q.document(root, |d| {
                        d.layout()?;
                        Err::<(), _>(CoreFault::DivByZero)
                    })
                })
            });
            assert_eq!(
                refused,
                Err(CoreVerdict::Refused(RefusalCause::Fault(
                    CoreFault::DivByZero
                )))
            );
            if leak {
                s.scratch.document = Some(root);
            }
            let following = s.turn(|t| t.read(root).ok_or(CoreFault::StaleSlot));
            assert_eq!(following.is_ok_and(|node| node.text == "prior"), !leak);
        }
    }
}
