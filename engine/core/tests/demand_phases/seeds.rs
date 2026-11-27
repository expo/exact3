//! The same observation runs against the normal commit boundary and a mutated one.
use super::engine::{
    demand::{CellId, DemandValue::Int, Expr, RootKind},
    journal::Revision,
    CoreFault, CoreSession, CoreVerdict, RefusalCause,
};

pub(super) fn clock_history(after_refusal: impl FnOnce(&mut CoreSession, Revision)) -> bool {
    let mut session = CoreSession::new(11);
    let source = session.source(Int(5)).unwrap();
    let derived = session.derive(Expr::Read(source)).unwrap();
    session
        .turn(|t| t.retain(derived, RootKind::Settlement))
        .unwrap();
    let before = session.clocks().0;
    session.limits().committed_effects = 0;
    assert_eq!(
        session.turn(|t| {
            t.write_cell(source, Int(6))?;
            t.propose_effect(1)
        }),
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::AllocationRefused
        )))
    );
    let burned = session.clocks().0;
    after_refusal(&mut session, before);
    let next = session
        .turn(|t| {
            t.write_cell(source, Int(9))?;
            Ok(t.revision())
        })
        .unwrap();
    next > burned && session.committed(derived).unwrap().value == Int(9)
}

pub(super) fn net_equal(after_settle: impl FnOnce(&mut CoreSession, CellId)) -> bool {
    let mut session = CoreSession::new(12);
    let source = session.source(Int(5)).unwrap();
    let derived = session.derive(Expr::Read(source)).unwrap();
    session
        .turn(|t| t.retain(derived, RootKind::MountedBinding))
        .unwrap();
    let old = session.committed(derived);
    session
        .turn(|t| {
            t.write_cell(source, Int(6))?;
            t.write_cell(source, Int(5))?;
            t.into_view(|q| {
                q.layout_constraint(derived)?;
                Ok(())
            })
        })
        .unwrap();
    after_settle(&mut session, derived);
    session.committed(derived) == old && session.demand_changes().is_empty()
}
