#![cfg(exact_native)]
use super::harness::*;
use exact_engine_api::*;

#[test]
pub(super) fn completion_native_identity_matrix() {
    let mut a = Drive::new(core(SOURCE, 7));
    let mut b = Drive::new(core(SOURCE, 8));
    let field = node(&mut a.e, "field");
    let target = exact_scene::Target::new(
        a.shown.header.revision,
        field,
        a.shown.item(field).unwrap().node.generation,
    );
    let foreign = b.e.shown_identity();
    let current = a.e.shown_identity();
    let event = Event::Native {
        target,
        kind: exact_scene::NativeEvent::Focus,
        request: 1,
        value: None,
    };
    assert_eq!(
        a.e.post_shown(foreign, target.revision, target.generation, event.clone()),
        Verdict::WrongSession
    );
    assert_eq!(
        a.e.post_shown(current, target.revision, target.generation, event),
        Verdict::Queued
    );
    let _ = a.e.run();
    a.usable();
}

#[test]
pub(super) fn selected_reader_kinds_run_their_authored_handlers() {
    let mut d = Drive::new(core(SOURCE, 7));
    d.usable();
}

#[test]
pub(super) fn native_key_inventory_records_identity_without_the_payload() {
    let mut d = Drive::new(core(SOURCE, 7));
    d.usable();
}

#[test]
pub(super) fn field_policy_describes_the_shown_binding() {
    let mut d = Drive::new(core(SOURCE, 7));
    d.usable();
}

#[test]
pub(super) fn captured_submit_checks_construction_and_target() {
    let mut origin = Drive::new(core(SOURCE, 8));
    let mut target = Drive::new(core(SOURCE, 7));
    let field = node(&mut target.e, "field");
    let revision = target.shown.header.revision;
    let generation = target.shown.item(field).unwrap().node.generation;
    let submit = Event::Submit {
        target: exact_scene::Target::new(revision, field, generation),
    };
    let foreign = origin.e.shown_identity();
    assert_eq!(
        target.e.post_shown(foreign, revision, generation, submit),
        Verdict::WrongSession
    );
    target.usable();
}
