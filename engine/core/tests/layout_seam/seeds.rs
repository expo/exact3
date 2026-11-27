use super::engine::{
    demand::ViewQuery,
    layout_seam::{Constraints, LayoutKind},
    style_ir::*,
    CoreFault, CoreSession, CoreVerdict, RefusalCause, SlotId,
};
#[cfg(debug_assertions)]
use super::engine::{layout_seam::LayoutCounters, Turn};
use alloc::vec::Vec;

pub(super) fn list(s: &mut CoreSession, n: usize) -> (SlotId, Vec<SlotId>) {
    s.turn(|t| {
        let root = t.layout_node(
            "",
            None,
            LayoutKind::Container,
            Constraints::new(6400, 6400),
            StyleSite::default(),
        )?;
        let rows = (0..n)
            .map(|_| {
                t.layout_node(
                    "a",
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    StyleSite::default(),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((root, rows))
    })
    .unwrap()
}

#[cfg(debug_assertions)]
pub(super) fn isolated(c: LayoutCounters) -> bool {
    c.containers_laid_out == 0
        && c.nodes_measured == 1
        && c.boundary_short_circuits == 1
        && c.child_visits == 0
}
#[cfg(debug_assertions)]
pub(super) fn edit_list(
    seed: impl FnOnce(&mut Turn<'_>) -> Result<(), CoreFault>,
) -> LayoutCounters {
    let mut session = CoreSession::new(1);
    let (_, rows) = list(&mut session, 10_000);
    session
        .turn(|t| {
            t.set_text(rows[5000], "b")?;
            seed(t)
        })
        .unwrap();
    session.layout_counters()
}
pub(super) fn refuse(s: &mut CoreSession, row: SlotId, seed: impl FnOnce(&mut ViewQuery<'_, '_>)) {
    let new = StyleSite::new(
        StyleIr::compile(&[StyleRule {
            selector: Selector::default(),
            specificity: 1,
            order: 0,
            property: StylePropId::HEIGHT,
            operand: StyleOperand::Value(StyleValue::Length(4096)),
        }])
        .unwrap(),
    );
    s.limits().committed_effects = 0;
    let verdict = s.turn(|t| {
        t.propose_effect(99)?;
        t.set_layout_style(row, new)?;
        t.set_text(row, "candidate")?;
        t.into_view(|q| {
            assert_eq!(q.computed_style(row)?.height, StyleValue::Length(4096));
            assert_eq!(q.layout(row)?.rect.height, 4096);
            seed(q);
            Ok(())
        })
    });
    assert_eq!(
        verdict,
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::AllocationRefused
        )))
    );
}
