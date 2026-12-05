use exact_kernel::{PropId, PropList, PropValue};
use exact_scene::{authored_state, flag, state};

#[test]
fn wave3_scene_ax_states_project_expanded_live_region_and_invalid() {
    let mut props = PropList::new();
    props.set(PropId::AccessibilityExpanded, PropValue::Bool(true));
    props.set(PropId::AccessibilityLive, "polite".into());
    props.set(PropId::AccessibilityInvalid, "true".into());
    let bits = authored_state(&props);
    assert_ne!(bits & state::EXPANDED, 0);
    assert_ne!(bits & state::LIVEPOLITE, 0);
    assert_eq!(bits & state::LIVEASSERTIVE, 0);
    assert_ne!(bits & state::INVALID, 0);

    let mut assertive = PropList::new();
    assertive.set(PropId::AccessibilityLive, "assertive".into());
    let a_bits = authored_state(&assertive);
    assert_ne!(a_bits & state::LIVEASSERTIVE, 0);
    assert_eq!(a_bits & state::LIVEPOLITE, 0);
}

#[test]
fn seeded_wave3_ax_off_and_false_values_leave_state_bits_clear() {
    let mut props = PropList::new();
    props.set(PropId::AccessibilityExpanded, PropValue::Bool(false));
    props.set(PropId::AccessibilityLive, "off".into());
    props.set(PropId::AccessibilityInvalid, "false".into());
    let bits = authored_state(&props);
    assert_eq!(
        bits & (state::EXPANDED | state::LIVEPOLITE | state::LIVEASSERTIVE | state::INVALID),
        0
    );
}

#[test]
fn wave3_layout_rtl_flag_is_distinct_from_authored_inert() {
    assert_ne!(flag::LAYOUTRTL, 0);
    assert_eq!(flag::LAYOUTRTL & flag::AUTHOREDINERT, 0);
}
