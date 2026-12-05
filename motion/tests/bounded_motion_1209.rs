//! Bounded motion resolution contract (`LLP 1209.010` D2):
//! resolves `LLP 1172.012` E4 and `LLP 1185.003` D1 into one contract.

use exact_motion::{Property, TransitionProperty};

#[test]
fn layout_snapshot_interpolation_is_excluded_from_css_transition_authoring() {
    // LLP 1172.012 E4: endpoint snapshot interpolation (`Property::Layout`) applies
    // strictly to explicit geometry/shared-element transitions, never authored in
    // general CSS `transition` / `@keyframes`.
    assert!(!Property::ALL.contains(&Property::Layout));
    assert!(TransitionProperty::from_name("layout").is_none());

    // LLP 1185.003 D1: reflow-altering CSS box properties like `width` and `margin`
    // are refused rather than faked as reflow-free box stretches.
    assert!(TransitionProperty::from_name("width").is_none());
    assert!(TransitionProperty::from_name("margin").is_none());
    assert!(TransitionProperty::from_name("padding").is_none());

    // Compositor properties evaluate on the frame driver without waiting on the engine.
    assert_eq!(
        TransitionProperty::from_name("translate"),
        Some(TransitionProperty::Property(Property::Translate))
    );
    assert_eq!(
        TransitionProperty::from_name("scale"),
        Some(TransitionProperty::Property(Property::Scale))
    );
    assert_eq!(
        TransitionProperty::from_name("rotate"),
        Some(TransitionProperty::Property(Property::Rotate))
    );
    assert_eq!(
        TransitionProperty::from_name("opacity"),
        Some(TransitionProperty::Property(Property::Opacity))
    );
}
