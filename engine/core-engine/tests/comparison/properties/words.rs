use super::*;
use std::collections::BTreeSet;

/// Literal words in the app plans, the alternatives of closed bindings, and the
/// vocabularies used by the kernel's layout and scene readers.
pub(crate) fn authored() -> BTreeMap<u16, Vec<String>> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut found = BTreeMap::<u16, BTreeSet<String>>::new();
    // The literal ledger is shared by all admission catalogues.
    for row in ledger::source_plan_census().lines() {
        let fields: Vec<_> = row.split('\t').collect();
        if fields.first() != Some(&"plan") {
            continue;
        }
        let plan = ledger::compile_entry(&apps, fields[1], fields[2]);
        for b in plan.bindings.iter().filter(|b| b.kind == BindingKind::Prop) {
            let words = found.entry(b.id).or_default();
            exact_core_plan::closed_words(&plan, &b, |word| {
                words.insert(word.to_owned());
            });
        }
    }
    let mut add = |name: &str, word: &str| {
        let prop = PropId::ALL.into_iter().find(|p| p.name() == name).unwrap();
        found.entry(prop as u16).or_default().insert(word.into());
    };
    let scene: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../scene/tables/scene.json")).unwrap();
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../kernel/tables/schema.json")).unwrap();
    for role in scene["roles"].as_array().unwrap() {
        add("accessibilityRole", role["name"].as_str().unwrap());
        for alias in role["aliases"].as_array().into_iter().flatten() {
            add("accessibilityRole", alias.as_str().unwrap());
        }
    }
    for role in kernel["ariaRoles"].as_array().unwrap() {
        add("accessibilityRole", role.as_str().unwrap());
    }
    for state in scene["states"].as_array().unwrap() {
        if let (Some(prop), Some(word)) = (state["prop"].as_str(), state["word"].as_str()) {
            add(prop, word);
        }
    }
    for (field, prop) in [
        ("keyboard", "type"),
        ("keyboard", "inputMode"),
        ("capitalization", "autocapitalize"),
        ("content", "autocomplete"),
        ("returnkey", "enterKeyHint"),
    ] {
        for row in scene["field_traits"][field].as_array().unwrap() {
            for word in row[0].as_str().unwrap().split_ascii_whitespace() {
                add(prop, word);
            }
        }
    }
    for row in kernel["buttonStyles"].as_array().unwrap() {
        add("buttonStyle", row[0].as_str().unwrap());
    }
    for prop in kernel["props"].as_array().unwrap() {
        if let Some(words) = prop["image_hint"][0].as_array() {
            for word in words {
                add(prop["name"].as_str().unwrap(), word.as_str().unwrap());
            }
        }
    }
    for command in scene["native_commands"].as_object().unwrap().keys() {
        add("command", command);
    }
    for tag in exact_kernel::style::table_style_tags() {
        add("semanticTag", tag);
    }
    for role in kernel["roles"].as_array().unwrap() {
        for member in role["memberTags"].as_array().unwrap() {
            let tag = member.as_str().unwrap();
            // The link selector tests the presence of href. The bare button
            // also tests semanticTag on a pressable.
            if tag != "a[href]" {
                add("semanticTag", tag);
            }
        }
    }
    for (prop, words) in [
        (
            "semanticTag",
            "dt dialog nav header footer input textarea option audio time",
        ),
        (
            "type",
            "button progress file select range date time datetime-local radio checkbox password",
        ),
        ("navigationBar", "auto none transparent"),
        ("accessibilityOrientation", "horizontal vertical"),
        ("alertPart", "message actions"),
        ("autocorrect", "on off"),
        ("popover", "auto manual hint"),
        ("rel", "search"),
    ] {
        for word in words.split_ascii_whitespace() {
            add(prop, word);
        }
    }
    reader_words(&scene, &kernel, &mut add);
    found
        .into_iter()
        .filter(|(_, words)| !words.is_empty())
        .map(|(id, words)| (id, words.into_iter().collect()))
        .collect()
}

/// Row groups, rows and captions participate in layout only within a table.
/// Compare each tag at its place, including the geometry caused by that word.
#[test]
fn table_parts_are_drawn_in_the_table_that_places_them() {
    let source = shown_source(
        "table testId=\"table\"\n        caption testId=\"caption\"\n          text \"Totals\"\n        thead testId=\"thead\"\n          tr\n            td\n              text \"Label\"\n        tbody testId=\"tbody\"\n          tr testId=\"tr\"\n            td testId=\"td\"\n              text \"Left\"\n            td\n              text \"Right\"\n        tfoot testId=\"tfoot\"\n          tr\n            td\n              text \"End\""
    );
    let plan = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
    fn opened<E: Engine + Deadlines>(mut host: Host<E>) -> BTreeMap<Vec<usize>, [u32; 4]> {
        host.engine.open("/").unwrap();
        host.receive().unwrap().unwrap();
        frames_by_path(&host.scene)
    }
    let reference = opened(reference_host(&plan).unwrap());
    let core = hosts(&plan, false).ok().map(|(h, _)| opened(h));
    let mut differences = vec![];
    for tag in ["table", "caption", "thead", "tbody", "tfoot", "tr", "td"] {
        let without = drawn(
            &plan,
            subject(&plan, tag),
            PropId::SemanticTag,
            &Form::Literal(Some("article".into())),
        );
        let reference_without = opened(reference_host(&without).unwrap());
        assert_ne!(
            reference, reference_without,
            "the reference must exercise {tag}'s table layout"
        );
        if let (Some(full), Ok((without, _))) = (&core, hosts(&without, false)) {
            if *full == opened(without) {
                differences.push(format!(
                    "{tag}: the reference moved a frame, the core moved none"
                ));
            }
        }
        match case(&plan, tag, ["b", "c"], None) {
            Case::Refused(keys) => assert!(
                keys.iter().any(
                    |k| k == "value.prop.semanticTag.table" || k == "value.prop.semanticTag.tr"
                ),
                "{keys:?}"
            ),
            Case::Ran(run) if run.class() > 1 => {
                differences.push(format!("{tag}: {:?}", run.other.or(run.summed)))
            }
            Case::Ran(_) => {}
        }
    }
    assert!(differences.is_empty(), "table layout: {differences:?}");
}

#[test]
fn a_tag_the_descriptor_cannot_place_names_the_word_at_admission() {
    let source = shown_source("view testId=\"part\"");
    let base = contract::compile(&source).unwrap();
    let part = subject(&base, "part");
    let refuses = |plan: &Plan, word: &str| {
        let missing = exact_core_link::admit(plan).unwrap().missing;
        assert!(
            missing.contains_key(&format!("value.prop.semanticTag.{word}")),
            "{word}: {missing:?}"
        );
    };
    refuses(
        &drawn(
            &base,
            part,
            PropId::SemanticTag,
            &Form::Literal(Some("table".into())),
        ),
        "table",
    );
    let row = drawn(
        &base,
        part,
        PropId::SemanticTag,
        &Form::Literal(Some("tr".into())),
    );
    let Case::Ran(run) = case(&row, "part", ["b", "c"], None) else {
        panic!("a row outside a table was refused")
    };
    assert!(run.class() <= 1, "{:?}", run.every);
    for word in ["th", "td", "dl", "dd"] {
        let source = shown_source(&format!(
            "view testId=\"part\" aria-label=(f ? \"{word}\" : \"article\")"
        ));
        let base = contract::compile(&source).unwrap();
        let at = subject(&base, "part");
        let expr = base
            .nodes
            .get(at)
            .unwrap()
            .bindings
            .iter()
            .map(|id| base.binding(id))
            .find(|b| b.kind == BindingKind::Prop && b.id == PropId::AccessibilityLabel as u16)
            .unwrap()
            .expr;
        refuses(
            &bound(PlanBuilder::from_plan(base), at, PropId::SemanticTag, expr),
            word,
        );
    }
    let source =
        shown_source("view direction=(f ? \"rtl\" : \"ltr\")\n        view testId=\"part\"");
    let base = contract::compile(&source).unwrap();
    let part = subject(&base, "part");
    refuses(
        &drawn(
            &base,
            part,
            PropId::SemanticTag,
            &Form::Literal(Some("dd".into())),
        ),
        "dd",
    );
}

/// Keep the original all-intrinsic column. Its direct children each agree within
/// one unit. A sum of those independently rounded heights can exceed the unit.
#[test]
fn the_intrinsic_column_accounts_for_each_multiline_subject() {
    let mut counts = BTreeMap::<_, [usize; 5]>::new();
    intrinsic(&authored()[&(PropId::Text as u16)], |prop, class, given| {
        let totals = counts.entry(prop.name()).or_default();
        totals[class] += 1;
        for i in 0..2 {
            totals[3 + i] += usize::from(given[i]);
        }
    });
    println!("intrinsic cases and host observations {counts:?}");
}

pub(super) const INTRINSIC: &str = "layout.difference.intrinsic-column-sum";

/// The literal identifies the draw independently of its place in the corpus.
pub(super) fn stack_line(layout: &str, prop: PropId, word: Option<&str>, run: &Run) -> String {
    let case = word.map_or_else(|| "default".into(), |w| contract::plan_digest(w.as_bytes()));
    format!(
        "{layout}\t{}\t{case}\t{}",
        prop.name(),
        run.past_detail().unwrap()
    )
}

#[test]
fn swapping_two_literals_height_pairs_changes_the_record() {
    let rows = |heights: [f64; 2]| {
        let mut lines = Vec::new();
        for (literal, height) in ["first", "second"].into_iter().zip(heights) {
            let mut difference = coordinate::Difference {
                measured: 2,
                ..Default::default()
            };
            difference.coordinate(|| "node 1 height".into(), height + coordinate::UNIT, height);
            let mut run = Run::default();
            run.found("open", difference);
            lines.push(stack_line("fixed", PropId::Text, Some(literal), &run));
        }
        lines.sort();
        lines.join("\n")
    };
    assert!(ledger::check_ledger(&rows([194., 290.]), &rows([290., 194.])).is_err());
}

/// Read the height and each child's origin from both applied scenes and reconstruct
/// them from their measured children in document order.
pub(super) fn checked_stack(plan: &Plan) -> (f32, f32, f32, f32) {
    let (mut core, mut interim) = hosts(plan, false).unwrap();
    open(&mut Run::default(), &mut core, &mut interim);
    let stack = |s: &Snapshot| {
        let root = s.item(s.tables().roots[0]).unwrap();
        let children: Vec<_> = root
            .children
            .iter()
            .map(|id| {
                let child = s.item(*id).unwrap().node;
                (child.y, child.height)
            })
            .collect();
        (root.node.height, children)
    };
    let (a, ac) = stack(&core.scene);
    let (b, bc) = stack(&interim.scene);
    let frames = (a, b, ac.last().unwrap().0, bc.last().unwrap().0);
    assert_eq!(ac.len(), bc.len());
    let (mut core_sum, mut reference_sum) = (0f32, 0f32);
    for ((y, h), (ry, rh)) in ac.into_iter().zip(bc) {
        assert_ne!(
            coordinate::coordinate(h.into(), rh.into()),
            coordinate::Class::Differs,
            "a measured child differs"
        );
        assert_eq!(y, core_sum);
        assert!((ry - reference_sum).abs() <= f32::EPSILON * b * 2.);
        core_sum += h;
        reference_sum += rh;
    }
    assert_eq!(a, core_sum);
    assert!((b - reference_sum).abs() <= f32::EPSILON * b * 2.);
    frames
}

pub(super) fn intrinsic(
    texts: &[String],
    mut record: impl FnMut(PropId, usize, [bool; 2]),
) -> Vec<String> {
    let source = SOURCE.replace("input=edit height=24", "input=edit");
    let base = contract::compile(&source).unwrap();
    let Case::Ran(plain) = case(&base, "text", ["b", "c"], None) else {
        panic!("intrinsic text refused")
    };
    let Case::Ran(field) = case(&base, "field", ["b", "c"], None) else {
        panic!("intrinsic field refused")
    };
    let mut lines = Vec::new();
    let mut pins = [0; 6];
    let cases = texts
        .iter()
        .map(|text| ("text", PropId::Text, text.as_str()))
        .chain([("field", PropId::SemanticTag, "textarea")]);
    for (name, prop, word) in cases {
        let plan = drawn(
            &base,
            subject(&base, name),
            prop,
            &Form::Literal(Some(word.into())),
        );
        let Case::Ran(run) = case(&plan, name, ["b", "c"], None) else {
            panic!("intrinsic {name} {word:?} was refused")
        };
        let without = if prop == PropId::Text { &plain } else { &field };
        record(
            prop,
            run.class(),
            [0, 1].map(|i| {
                run.given
                    .iter()
                    .map(|g| g[i])
                    .ne(without.given.iter().map(|g| g[i]))
            }),
        );
        if run.class() <= 1 {
            continue;
        }
        assert!(run.other.is_none(), "{word:?}: {:?}", run.other);
        lines.push(stack_line("intrinsic", prop, Some(word), &run));
        let frames = checked_stack(&plan);
        // Column height and scroll origin in each engine at open.
        let expected = [
            (PropId::Text, (170.015625, 170., 130.015625, 130.)),
            (PropId::Text, (266.015625, 266., 226.015625, 226.)),
            (PropId::Text, (189.21875, 189.2, 149.21875, 149.2)),
            (PropId::Text, (285.21875, 285.2, 245.21875, 245.20001)),
            (PropId::Text, (477.21875, 477.20004, 437.21875, 437.20004)),
            (
                PropId::SemanticTag,
                (189.21875, 189.20001, 149.21875, 149.20001),
            ),
        ];
        let group = expected
            .iter()
            .position(|pin| pin == &(prop, frames))
            .unwrap_or_else(|| panic!("{INTRINSIC} {word:?}: {frames:?}"));
        pins[group] += 1;
    }
    assert_eq!(pins, [565, 2, 13, 1, 17, 1], "{INTRINSIC}");
    let awaited = include_str!("../../../../core-plan/tests/awaited.tsv");
    assert!(awaited
        .lines()
        .any(|line| line.split('\t').next() == Some(INTRINSIC)));
    let text_literals = pins[..5].iter().sum::<usize>();
    println!("{INTRINSIC}: {text_literals} text literals and one textarea; measured column heights {:.14} and {:.14} points", 189.21875f32, 189.2f32);
    lines
}

#[test]
fn fixed_tag_defaults_follow_font_direction_and_authored_sides() {
    for (tag, outer, inner) in [
        ("td", "", "padding-top=4"),
        (
            "th",
            "",
            "padding-left=6 text-align=\"center\" font-weight=700",
        ),
        ("dl", "font-size=20", "margin-bottom=3"),
        ("dd", "direction=\"rtl\"", "margin-left=7"),
        ("dd", "direction=\"ltr\"", "margin-left=7"),
    ] {
        let source = shown_source(&format!(
            "view {outer}\n        view {inner} testId=\"part\"\n          text \"Content\""
        ));
        let base = contract::compile(&source).unwrap();
        let p = drawn(
            &base,
            subject(&base, "part"),
            PropId::SemanticTag,
            &Form::Literal(Some(tag.into())),
        );
        let Case::Ran(run) = case(&p, "part", ["b", "c"], None) else {
            panic!("fixed {tag} refused")
        };
        assert!(run.class() <= 1, "{tag} {outer}: {:?}", run.every);
    }
}

/// Closed values read by the native field, command, navigation, control and
/// vector readers. Qualifiers are drawn in the fields where they have meaning.
fn reader_words(
    scene: &serde_json::Value,
    kernel: &serde_json::Value,
    add: &mut impl FnMut(&str, &str),
) {
    for (field, prop) in [
        ("autocomplete", "autocomplete"),
        ("enterkeyhint", "enterKeyHint"),
    ] {
        for word in scene["field_refused"][field].as_array().unwrap() {
            add(prop, word.as_str().unwrap());
        }
    }
    for word in exact_kernel::time::FORMATS {
        add("timeFormat", word);
    }
    for table in ["symbols", "symbolAliases"] {
        for row in kernel[table].as_array().unwrap() {
            add(
                "imageSource",
                &format!("symbol:{}", row[0].as_str().unwrap()),
            );
            if table == "symbols" {
                add(
                    "imageSource",
                    &format!("symbol:{}", row[1].as_str().unwrap()),
                );
            }
        }
    }
    for row in kernel["materials"].as_array().unwrap() {
        add("backgroundMaterial", row[0].as_str().unwrap());
    }
    for row in scene["presentations"].as_array().unwrap() {
        for word in row["from"].as_array().unwrap() {
            add("navigationPresentation", word.as_str().unwrap());
        }
    }
    for (prop, words) in [
        ("accessibilityLive", "off polite assertive"),
        ("accessibilityPressed", "true false mixed undefined"),
        ("accessibilityInvalid", "false true grammar spelling"),
        ("accessibilityHasPopup", "false true menu listbox tree grid dialog"),
        ("accessibilityCurrent", "false true page step location date time"),
        ("accessibilitySort", "none ascending descending other"),
        ("viewportFit", "auto contain cover"),
        ("interactiveWidget", "resizes-visual resizes-content overlays-content"),
        ("popovertargetaction", "show hide toggle"),
        ("closedby", "none closerequest any"),
        ("spellcheck", "true false"),
        ("step", "any"),
        ("listStyle", "inset-grouped grouped plain"),
        ("backgroundMaterial", "none"),
        ("autocomplete", "on off webauthn"),
        ("type", "text search url tel email number matrix saturate hueRotate luminanceToAlpha identity table discrete linear gamma turbulence fractalNoise"),
        ("spreadMethod", "pad reflect repeat"),
        ("orient", "auto auto-start-reverse"),
        ("markerUnits", "userSpaceOnUse strokeWidth"),
        ("operator", "over in out atop xor arithmetic lighter erode dilate"),
        ("mode", "normal multiply screen overlay darken lighten color-dodge color-burn hard-light soft-light difference exclusion hue saturation color luminosity"),
        ("edgeMode", "duplicate wrap none"),
        ("stitchTiles", "stitch noStitch"),
        ("preserveAlpha", "true false"),
        ("svgRelativeFontWeight", "bolder lighter"),
        ("fe", "feGaussianBlur feOffset feFlood feDropShadow feComposite feMerge feMergeNode feColorMatrix feBlend feMorphology feComponentTransfer feFuncR feFuncG feFuncB feFuncA feTile feTurbulence feDisplacementMap feConvolveMatrix feDiffuseLighting feSpecularLighting feDistantLight fePointLight feSpotLight"),
    ] {
        for word in words.split_ascii_whitespace() { add(prop, word); }
    }
    for prop in [
        "clipPathUnits",
        "maskUnits",
        "maskContentUnits",
        "gradientUnits",
        "patternUnits",
        "patternContentUnits",
        "filterUnits",
        "primitiveUnits",
    ] {
        for word in ["userSpaceOnUse", "objectBoundingBox"] {
            add(prop, word);
        }
    }
    for prop in ["in", "in2"] {
        for word in ["SourceGraphic", "SourceAlpha"] {
            add(prop, word);
        }
    }
    for prop in ["xChannelSelector", "yChannelSelector"] {
        for word in ["R", "G", "B", "A"] {
            add(prop, word);
        }
    }
    add("spellcheck", "");
    add("preserveAspectRatio", "none");
    for x in ["Min", "Mid", "Max"] {
        for y in ["Min", "Mid", "Max"] {
            for fit in ["meet", "slice"] {
                add("preserveAspectRatio", &format!("x{x}Y{y} {fit}"));
            }
        }
    }
    for qualifier in ["home", "work", "mobile", "fax", "pager"] {
        add("autocomplete", &format!("{qualifier} tel"));
    }
    for qualifier in ["shipping", "billing", "section-address"] {
        add("autocomplete", &format!("{qualifier} street-address"));
    }
    add("autocomplete", "username webauthn");
}
