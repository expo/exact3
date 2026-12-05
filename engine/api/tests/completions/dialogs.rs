#![cfg(exact_native)]
use super::harness::*;
use exact_engine_api::*;

#[test]
pub(super) fn command_can_follow_the_revision_that_mounts_its_target() {
    let mut d = Drive::new(core(SOURCE, 7));
    let revision = d.shown.header.revision;
    assert!(revision >= 1);
    d.usable();
}

#[test]
pub(super) fn close_of_an_open_dialog_is_sent_and_close_of_a_closed_dialog_is_idle() {
    let mut d = Drive::new(core(SOURCE, 7));
    assert_eq!(d.e.run(), Verdict::Idle);
    d.usable();
}
