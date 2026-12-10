use super::{image_control_hit, native};

#[test]
fn image_control_hit_follows_if_for_match_and_nested_regions() {
    for (name, body, expected) in [
        (
            "button-if",
            "    button press=tap aria-label=\"Star\"\n      if shown\n        image \"symbol:sf/star.fill\" width=20 height=20 alt=\"\"\n",
            true,
        ),
        (
            "button-for",
            "    button press=tap aria-label=\"Stars\"\n      for item in range(2) key=item\n        image \"symbol:sf/star.fill\" width=20 height=20 alt=\"\"\n",
            true,
        ),
        (
            "button-match",
            "    button press=tap aria-label=\"Match\"\n      match picked\n        case some(v)\n          image \"symbol:sf/star.fill\" width=20 height=20 alt=\"\"\n        case none\n          text \"None\"\n",
            true,
        ),
        (
            "link-nested-wrapper",
            "    link press=tap aria-label=\"Nested\"\n      if shown\n        for item in range(2) key=item\n          row\n            image \"symbol:sf/star.fill\" width=20 height=20 alt=\"\"\n",
            true,
        ),
        (
            "sibling-outside-button",
            "    column\n      button \"Tap\" press=tap\n      if shown\n        image \"symbol:sf/star.fill\" width=20 height=20 alt=\"\"\n",
            false,
        ),
        (
            "sibling-for-outside-link",
            "    column\n      link press=tap aria-label=\"Tap\"\n        text \"Tap\"\n      for item in range(2) key=item\n        image \"symbol:sf/star.fill\" width=20 height=20 alt=\"\"\n",
            false,
        ),
    ] {
        let source = format!(
            "component App\n  state shown = true\n  state picked = some(\"a\")\n  action tap\n    shown = !shown\n  view\n{body}"
        );
        let plan = contract::compile(&source).expect(name);
        assert!(native(&plan, "Image"), "{name}");
        assert_eq!(image_control_hit(&plan), expected, "{name}");
    }
}
