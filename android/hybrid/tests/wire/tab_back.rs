use super::*;

#[test]
fn back_at_a_secondary_root_preserves_the_first_stack_only_when_requested() {
    let mut session = boot_session(PARITY_TABBED_APP);
    let mut mirror = Mirror::default();
    mirror.apply(&session.take_and_acknowledge_delta().unwrap());
    assert_eq!(session.back_top_visit(), None);
    let press = |session: &mut Session, mirror: &mut Mirror, name, now| {
        let id = mirror.by_test_id(name).unwrap();
        assert!(session.press(mirror.revision, id, mirror.nodes[&id].generation, now));
        let delta = session.take_and_acknowledge_delta().unwrap();
        mirror.apply(&delta);
        decode_entr_from_delta(&delta)
    };
    press(&mut session, &mut mirror, "open-item", 10);
    let item = session.back_top_visit().expect("first tab detail");
    let rows = press(&mut session, &mut mirror, "tab-settings", 20);
    assert!(!session.back_if_visit(item, 30));
    let enabled = cfg!(feature = "back-to-first-tab");
    assert_eq!(
        exact_android::entries_delta::predictive_back_enabled(&rows),
        enabled
    );
    if !enabled {
        assert_eq!(session.back_top_visit(), None);
        return;
    }
    let root = session.back_top_visit().expect("secondary tab root");
    press(&mut session, &mut mirror, "open-sub", 40);
    assert!(!session.back_if_visit(root, 50));
    assert!(session.back_if_visit(session.back_top_visit().unwrap(), 60));
    session.take_and_acknowledge_delta().unwrap();
    assert_eq!(session.back_top_visit(), Some(root));
    assert!(session.back_if_visit(root, 70));
    session.take_and_acknowledge_delta().unwrap();
    assert_eq!(session.back_top_visit(), Some(item));
    assert!(!session.back_if_visit(root, 80));
    assert!(session.back_if_visit(item, 90));
    session.take_and_acknowledge_delta().unwrap();
    assert_eq!(session.back_top_visit(), None);
}
