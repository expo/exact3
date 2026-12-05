//! Known limits of the font size's range and of a named style's admission (LLP 1190):
//! each test holds today's outcome of one case, so that a repair turns it over. The
//! awaited rows `layout.difference.font-range` and `style.named-dash` name them.
use super::*;

/// The range's end, in points.
const END: f32 = exact_core::style_ir::range::FONT_SIZE_END;
/// The coordinates' end: 2^25 points, the first whose sixty-fourths are past 32 bits.
const COORDINATES: f32 = 33_554_432.;

fn app(node: &str) -> Plan {
    let source = format!("component App\n  view\n    {node}\n");
    contract::compile(&source).unwrap_or_else(|e| panic!("{node}: {}", e.message))
}

/// The core's boot of a plan and the revision its host applies.
fn opened(plan: &Plan) -> (Result<String, String>, Host<CoreEngine>) {
    let core = CoreEngine::new(plan, 7, measured_at(VIEWPORT)).unwrap();
    let mut host = Host::new(core, plan);
    let opened = host.engine.open("/").map_err(|e| e.detail);
    assert_eq!(host.receive(), Ok(Some(Verdict::Accepted)));
    (opened, host)
}

/// An `em` corner radius is multiplied where paint reads it and asked no range: at the
/// range's end eleven `em` are 36,909,873 points, past the coordinates, and the scene
/// holds them. An `em` length of the box is refused past the coordinates
/// (`layout.font-range`); a radius is not.
#[test]
fn known_limit_an_em_corner_radius_at_the_ranges_end_is_painted_unchecked() {
    let radius = "font-size=3355443 width=10 height=10 background-color=\"red\"";
    let plan = app(&format!(
        "text \"x\" {radius} border-top-left-radius=\"11em\""
    ));
    let (opened, host) = opened(&plan);
    assert_eq!(opened.as_deref(), Ok("/"));
    let node = host.scene.tables().items[0].node.node;
    let (paint, _) = host.scene.row::<exact_scene::Paint>(node).expect("a paint");
    assert_eq!((paint.top_left_x, paint.top_left_y), (END * 11., END * 11.));
    assert!(paint.top_left_x > COORDINATES);
    // The same multiple as a length of the box is the range's refusal.
    let plan = app(&format!("text \"x\" {radius} margin-left=\"11em\""));
    let core = CoreEngine::new(&plan, 7, measured_at(VIEWPORT)).unwrap();
    let refused = Host::new(core, &plan)
        .engine
        .open("/")
        .map_err(|e| e.detail);
    assert_eq!(refused, Err("layout.font-range".into()));
}

/// A unitless leading multiplies the size in binary32 and is asked no range: 2e37 at 32
/// points is infinity. The comparison's measurer reads the size alone, so the receipt is
/// finite, the boot commits and the text is laid out on its 38.4-point line; the leading
/// the session holds for it is infinity, and a build that publishes the typography row
/// gives the host that.
#[test]
fn known_limit_a_leading_past_binary32_is_held_as_infinity_where_the_measurer_ignores_it() {
    let plan = app("text \"x\" font-size=32 line-height=2e37 testId=\"box\"");
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let (opened, host) = opened(&plan);
    assert_eq!(opened.as_deref(), Ok("/"));
    let item = &host.scene.tables().items[0];
    assert_eq!(item.node.height, 38.40625);
    let links = exact_core_link::DYNAMIC.in_column(exact_style_api::css::metrics::column());
    let session =
        exact_core_plan::boot_selected(&plan, 7, Default::default(), "/", 0., links).unwrap();
    let style = session
        .core()
        .computed_style(session.target("box").unwrap())
        .unwrap();
    let kind = exact_core::layout_seam::LayoutKind::Text;
    let font = exact_core::layout_seam::font_size(kind, &style);
    assert_eq!(font.leading(), Some(f32::INFINITY));
    #[cfg(exact_typography)]
    {
        let row = host.scene.row::<exact_scene::TextStyle>(item.node.node);
        assert_eq!(row.expect("a typography row").0.line_height, f32::INFINITY);
    }
}

/// A literal is stored in sixty-fourths in 32 bits. One past that storage is no font
/// size the range function is asked: admission refuses the plan as an unsupported style
/// value (`value.style.font_size`) and not by the range's name, where the largest
/// literal the storage holds is `layout.font-range`. The current engine lays both out.
#[test]
fn known_limit_a_literal_past_storage_is_an_unsupported_style_and_not_the_ranges_refusal() {
    for (size, line) in [("40000000", 48_000_000.), ("33554432", 40_265_320.)] {
        let plan = app(&format!("text \"x\" font-size={size}"));
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        let keys: Vec<_> = missing.keys().map(String::as_str).collect();
        assert_eq!(keys, ["value.style.font_size"], "{size}");
        let refused = CoreEngine::new(&plan, 7, measured_at(VIEWPORT)).err();
        let refused = refused.expect("a plan refused at admission");
        assert!(
            refused.contains("value.style.font_size"),
            "{size}: {refused}"
        );
        assert!(!refused.contains("layout.font-range"), "{size}: {refused}");
        let mut current = reference_host_at(&plan, VIEWPORT).unwrap();
        assert_eq!(
            current.engine.open("/").map_err(|e| e.reason).as_deref(),
            Ok("/")
        );
        assert_eq!(current.receive(), Ok(Some(Verdict::Accepted)));
        assert_eq!(current.scene.tables().items[0].node.height, line, "{size}");
    }
    let plan = app("text \"x\" font-size=33554431.984375");
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let core = CoreEngine::new(&plan, 7, measured_at(VIEWPORT)).unwrap();
    let refused = Host::new(core, &plan)
        .engine
        .open("/")
        .map_err(|e| e.detail);
    assert_eq!(refused, Err("layout.font-range".into()));
}

/// The links of a product whose plan names no text style: every link but the names'.
fn unlinked() -> exact_core_plan::Links {
    let web = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    let styles = exact_core_plan::StyleUnit {
        named: None,
        ..*web.styles.expect("the style links")
    };
    exact_core_plan::Links {
        styles: Some(Box::leak(Box::new(styles))),
        ..web
    }
}

/// Admission takes a font size for a named style by the dash it begins with, in a
/// product without the names' link. A word that begins with one and names no style is
/// refused as `style.named-unlinked`, which the link does not repair: with it the same
/// word is an unsupported value. `-0rem` is such a word, a length the current engine
/// lays out at zero, as are a custom property's name, a vendor's word and a named
/// length; a plan the compiler writes carries the first alone, and the compiler refuses
/// the other three itself. `-0` and `-0px` are read as zero and admitted. A named style capped
/// by `min` begins with no dash: it is asked no link, it is an unsupported value with
/// the link or without it, and the generated links do not name the styles for it, where
/// the current engine reads the style and lays the text out.
#[test]
fn known_limit_a_font_size_is_taken_for_a_named_style_by_its_dash() {
    let named = app("text \"x\" font-size=\"-exact-title1\"");
    let word = |word: &'static str| {
        let mut plan = named.clone();
        let strings = || (0..plan.strings.len()).map(|at| &plan.strings[at]);
        let at = strings().position(|s| *s == *"-exact-title1").unwrap();
        plan.strings.set(at, word);
        plan
    };
    let keys = |links: exact_core_plan::Links, plan: &Plan| {
        let missing = links.admit(plan).unwrap().missing;
        missing.keys().cloned().collect::<Vec<_>>().join(" ")
    };
    let linked = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    let named_key = "style.named-unlinked";
    let value = "value.style.font_size";
    for (size, without, with) in [
        ("-exact-title1", named_key, ""),
        ("-0rem", named_key, value),
        ("--unknown", named_key, value),
        ("-webkit-xxx-large", named_key, value),
        ("-exact-hairline", named_key, value),
        ("-0", "", ""),
        ("-0px", "", ""),
        ("min(-exact-subheadline, 31px)", value, value),
    ] {
        let plan = word(size);
        let found = (keys(unlinked(), &plan), keys(linked, &plan));
        assert_eq!(found, (without.to_owned(), with.to_owned()), "{size}");
    }
    // What the compiler writes of them, and refuses itself.
    for (size, written) in [
        ("-0rem", true),
        ("min(-exact-subheadline, 31px)", true),
        ("-exact-hairline", false),
        ("--unknown", false),
        ("-webkit-xxx-large", false),
    ] {
        let source = format!("component App\n  view\n    text \"x\" font-size=\"{size}\"\n");
        assert_eq!(contract::compile(&source).is_ok(), written, "{size}");
    }
    // The capped style is asked no link, and the current engine reads it: the
    // subheadline's 14 points under the cap, on a 16.8-point line.
    let capped = app("text \"x\" font-size=\"min(-exact-subheadline, 31px)\"");
    let names = |plan: &Plan| {
        let rows = plan.bindings.iter();
        rows.filter(|b| exact_core_plan::names_text_style(plan, b, exact_core_link::DYNAMIC))
            .count()
    };
    assert_eq!((names(&named), names(&capped)), (1, 0));
    let mut current = reference_host_at(&capped, VIEWPORT).unwrap();
    assert_eq!(
        current.engine.open("/").map_err(|e| e.reason).as_deref(),
        Ok("/")
    );
    assert_eq!(current.receive(), Ok(Some(Verdict::Accepted)));
    assert_eq!(current.scene.tables().items[0].node.height, 14. * 1.2);
    // The zero the current engine lays `-0rem` out at.
    let mut current = reference_host_at(&word("-0rem"), VIEWPORT).unwrap();
    assert_eq!(
        current.engine.open("/").map_err(|e| e.reason).as_deref(),
        Ok("/")
    );
    assert_eq!(current.receive(), Ok(Some(Verdict::Accepted)));
    assert_eq!(current.scene.tables().items[0].node.height, 0.);
}
