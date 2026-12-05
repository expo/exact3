use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebRunner as Runner};
use exact_scene::*;
use exact_scene_schema::dom::Offer;

fn start(level: u32) -> Runner<()> {
    let plan = contract::compile(&format!(
        "component Title\n  view\n    text \"Title\" role=\"heading\" aria-level={level}\n"
    ))
    .unwrap();
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    runner
}
fn revision(runner: &Runner<()>) -> Revision {
    Producer::new(1, 1).unwrap().publish(runner.kernel(), &Facts::default()).unwrap().unwrap()
}
fn agrees(runner: &Runner<()>, revision: &Revision) -> Result<(), String> {
    let mut snapshot = Snapshot::default();
    snapshot.apply(revision)?;
    for node in runner.kernel().roots() {
        let n = exact_scene::dom::SceneDom::node(runner.kernel(), node).unwrap();
        let heading = snapshot.row::<Heading>(node).ok_or("missing heading level and style")?.0;
        if snapshot.role(node) != Some(Role::Heading)
            || Some(i64::from(heading.level)) != n.props.heading()
            || heading.size != n.text_style().font_size
            || heading.weight != u32::from(n.text_style().font_weight)
        {
            return Err("heading differs from the kernel".into());
        }
    }
    Ok(())
}
#[test]
fn headings_keep_each_level_and_the_resolved_default_text_style() {
    for level in 1..=6 {
        let runner = start(level);
        agrees(&runner, &revision(&runner)).unwrap();
    }
    assert!(SWIFT.contains("case .`heading`: return .header"));
}
#[test]
fn seeded_heading_level_style_and_role_changes_are_refused() {
    let runner = start(2);
    let original = revision(&runner);
    agrees(&runner, &original).unwrap();
    let mut missing = original.clone();
    missing.headings.clear();
    assert!(agrees(&runner, &missing).unwrap_err().contains("missing heading"));
    for level in [0, 7, u32::MAX] {
        let mut bad = original.clone();
        bad.headings[0].level = level;
        assert!(agrees(&runner, &bad).unwrap_err().contains("Heading.level"));
    }
    let mut wrong = original.clone();
    wrong.headings[0].level = 6;
    assert!(agrees(&runner, &wrong).unwrap_err().contains("differs"));
    let mut wrong = original.clone();
    wrong.headings[0].weight = 100;
    assert!(agrees(&runner, &wrong).unwrap_err().contains("differs"));
    let mut wrong = original;
    wrong.roles[0].role = Role::Text as u32;
    assert!(agrees(&runner, &wrong).unwrap_err().contains("differs"));
}

#[test]
fn authored_direction_resolves_alignment_in_each_text_subtree() {
    use exact_style_api::{Direction, TextAlign};
    let plan = contract::compile(
        "component App\n  view\n    column\n      text \"Platform\"\n      column direction=\"rtl\"\n        text \"RTL\"\n        column direction=\"ltr\"\n          text \"LTR\"\n",
    ).unwrap();
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(320., 320.)).unwrap();
    }
    let mut snapshot = Snapshot::default();
    snapshot.apply(&revision(&runner)).unwrap();
    let text: Vec<_> = snapshot
        .reading_order()
        .into_iter()
        .filter(|&node| snapshot.role(node) == Some(Role::Text))
        .collect();
    assert_eq!(text.len(), 3);
    for (node, (align, direction)) in text.into_iter().zip([
        (None, None),
        (Some(TextAlign::Right), Some(Direction::Rtl)),
        (Some(TextAlign::Left), Some(Direction::Ltr)),
    ]) {
        let row = snapshot.row::<TextStyle>(node).map(|(style, _)| style);
        assert_eq!(row.map_or(0, |r| r.alignment), align.map_or(0, |a| a as u32 + 1));
        #[cfg(exact_typography)]
        assert_eq!(row.unwrap().direction, direction.map_or(0, |d| d as u32 + 1));
        #[cfg(not(exact_typography))]
        let _ = direction;
    }
}

#[test]
fn implied_link_and_control_boundaries_preserve_platform_defaults() {
    use exact_style_api::TextAlign;

    let boot = |source: &str| {
        let plan = contract::compile(source).unwrap();
        let mut runner =
            Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
        for root in runner.roots() {
            runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
        }
        let mut snapshot = Snapshot::default();
        snapshot.apply(&revision(&runner)).unwrap();
        (runner, snapshot)
    };
    let find_id = |runner: &Runner<()>, test_id: &str| {
        let k = runner.kernel();
        k.node_by_key(k.find_first_by_test_id(test_id).unwrap()).unwrap().id
    };

    // Plain block link emits compiler-implied LinkText without authoring TextColour or ColourRoles.
    let (runner, snapshot) = boot(concat!(
        "component App\n",
        "  view\n",
        "    column color=\"#222222\"\n",
        "      link href=\"/about\"\n",
        "        text \"About\" testId=\"plain-link\"\n",
        "      link href=\"/styled\" color=\"#007aff\"\n",
        "        text \"Styled\" testId=\"styled-link\"\n",
        "      link href=\"/card\"\n",
        "        row\n",
        "          text \"Card\" testId=\"card-link\"\n",
    ));
    let plain_link = find_id(&runner, "plain-link");
    let styled_link = find_id(&runner, "styled-link");
    let card_link = find_id(&runner, "card-link");
    assert!(snapshot.row::<TextColour>(plain_link).is_none());
    #[cfg(exact_scene_colours)]
    {
        assert!(snapshot.row::<ColourRoles>(plain_link).is_none());
        snapshot.require_literal_colours("test").unwrap();
    }
    assert_eq!(
        snapshot.row::<TextColour>(styled_link).map(|(c, _)| (c.light, c.dark)),
        Some((0x007a_ffff, 0x007a_ffff))
    );
    assert_eq!(
        snapshot.row::<TextColour>(card_link).map(|(c, _)| (c.light, c.dark)),
        Some((0x2222_22ff, 0x2222_22ff))
    );

    // Unstyled native button, input, and text href inside a styled container keep platform defaults.
    let (runner, snapshot) = boot(concat!(
        "component App\n",
        "  state draft = \"hi\"\n",
        "  action save\n",
        "    draft = \"saved\"\n",
        "  view\n",
        "    column\n",
        "      column color=\"#222222\" font-size=24 font-weight=700 text-align=\"center\"\n",
        "        button press=save\n",
        "          text \"Save\" testId=\"btn-text\"\n",
        "        button press=save color=\"#ff0000\" font-size=20 font-weight=600 text-align=\"left\"\n",
        "          text \"Styled\" testId=\"styled-btn-text\"\n",
        "        input value=draft aria-label=\"Plain\" testId=\"plain-field\"\n",
        "        input value=draft aria-label=\"Styled\" color=\"#ff0000\" font-size=18 text-align=\"right\" testId=\"styled-field\"\n",
        "        text \"Docs\" href=\"/docs\" testId=\"text-href\"\n",
        "        text \"Custom\" href=\"/docs\" color=\"#ff0000\" testId=\"styled-href\"\n",
        "        text \"Body\" testId=\"body-text\"\n",
        "      column direction=\"rtl\" text-align=\"center\"\n",
        "        input value=draft aria-label=\"RTL\" testId=\"rtl-field\"\n",
    ));
    let style_of =
        |id| snapshot.row::<TextStyle>(id).map(|(s, _)| (s.weight, s.alignment)).unwrap_or((0, 0));

    let btn_text = find_id(&runner, "btn-text");
    assert!(snapshot.row::<TextColour>(btn_text).is_none());
    assert!(snapshot.row::<Font>(btn_text).is_none());
    assert_eq!(style_of(btn_text), (0, 0));

    let styled_btn = find_id(&runner, "styled-btn-text");
    assert_eq!(
        snapshot.row::<TextColour>(styled_btn).map(|(c, _)| (c.light, c.dark)),
        Some((0xff00_00ff, 0xff00_00ff))
    );
    assert_eq!(snapshot.row::<Font>(styled_btn).map(|(f, _)| f.size), Some(20.));
    assert_eq!(style_of(styled_btn), (600, TextAlign::Left as u32 + 1));

    let plain_field = find_id(&runner, "plain-field");
    assert!(snapshot.row::<TextColour>(plain_field).is_none());
    assert!(snapshot.row::<Font>(plain_field).is_none());
    assert_eq!(style_of(plain_field), (0, 0));

    let styled_field = find_id(&runner, "styled-field");
    assert_eq!(
        snapshot.row::<TextColour>(styled_field).map(|(c, _)| (c.light, c.dark)),
        Some((0xff00_00ff, 0xff00_00ff))
    );
    assert_eq!(snapshot.row::<Font>(styled_field).map(|(f, _)| f.size), Some(18.));
    assert_eq!(style_of(styled_field), (0, TextAlign::Right as u32 + 1));

    let text_href = find_id(&runner, "text-href");
    assert!(snapshot.row::<TextColour>(text_href).is_none());
    let styled_href = find_id(&runner, "styled-href");
    assert_eq!(
        snapshot.row::<TextColour>(styled_href).map(|(c, _)| (c.light, c.dark)),
        Some((0xff00_00ff, 0xff00_00ff))
    );

    let body = find_id(&runner, "body-text");
    assert_eq!(
        snapshot.row::<TextColour>(body).map(|(c, _)| (c.light, c.dark)),
        Some((0x2222_22ff, 0x2222_22ff))
    );
    assert_eq!(snapshot.row::<Font>(body).map(|(f, _)| f.size), Some(24.));
    assert_eq!(style_of(body), (700, TextAlign::Center as u32 + 1));

    let rtl_field = find_id(&runner, "rtl-field");
    assert_eq!(style_of(rtl_field), (0, TextAlign::Right as u32 + 1));
}
