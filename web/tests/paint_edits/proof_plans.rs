use super::*;

fn compile(source: &str, design: Option<&str>) -> Plan {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    if let Some(design) = design {
        std::fs::write(app.path().join("app.forma"), design).unwrap();
    }
    contract::compile_path_mapped_with_omissions(&path, true)
        .unwrap()
        .0
}

#[test]
fn signed_zero_is_a_changed_declaration() {
    let source = "component App\n  view\n    column\n      text \"First\" opacity=0\n      text \"Second\" opacity=0.6\n";
    let old = compile(source, None);
    let new = compile(
        &source
            .replace("opacity=0\n", "opacity=-0\n")
            .replace("0.6", "0.7"),
        None,
    );
    let changed = changed_paint(&old, &new, false, Seed::None).unwrap();
    assert_eq!(
        changed.len(),
        2,
        "opacity:-0 must reach the declaration writer"
    );
}

#[test]
fn seeded_unbound_theme_misses_a_published_shadow_reader() {
    use std::fs;

    let app = tempfile::tempdir().unwrap();
    let entry = app.path().canonicalize().unwrap().join("app.contract");
    let design = app.path().join("app.forma");
    fs::write(
        app.path().join("app.json"),
        include_str!("../../../apps/hello/app.json")
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    fs::write(
        &entry,
        concat!(
            "component App\n  view\n    column\n",
            "      text \"Ink\" color=\"probe.ink\"\n",
            "      text \"Card\" box-shadow=\"0 2px 4px probe.ink\"\n",
        ),
    )
    .unwrap();
    let token = |value| format!("forma paint\n\ntheme\n  probe.ink = {value}  scheme=fixed\n");
    let project = |compiled: &crate::Compiled| {
        let mut census = Census::design();
        census.paint = Some(Preparation::default());
        let options = crate::Build {
            app: app.path().into(),
            out: Default::default(),
            development: true,
            fragment: None,
        };
        crate::prepare_checked(&options, &mut census, Some(compiled)).unwrap();
        census
    };
    for name in ["red", "transparent", "currentColor"] {
        let plan = |design_text: &str| {
            fs::write(&design, design_text).unwrap();
            let (mut plan, map) =
                contract::compile_path_mapped_with_omissions(&entry, true).unwrap();
            // Authored Forma reserves CSS words. Exercise the reader on a compiled plan.
            for i in 0..plan.strings.len() {
                let text = &plan.strings[i];
                if text.contains("probe.ink") {
                    plan.strings.set(i, text.replace("probe.ink", name));
                }
            }
            (plan, map)
        };
        let before = token("#112233");
        let after = token("#00ff00");
        let mut old = project(&plan(&before));
        let next = plan(&after);
        let full = project(&next);
        let changed: BTreeMap<_, _> = full
            .styles
            .iter()
            .filter(|(site, css)| old.styles.get(site) != Some(css))
            .map(|(&site, css)| (site, css.clone()))
            .collect();
        // The colour property keeps its own CSS meaning for currentColor.
        let whole_changes = usize::from(name != "currentColor");
        assert_eq!(changed.len(), 1 + whole_changes);
        assert!(changed.values().any(|css| css.contains("box-shadow:")));
        let Update::Replace(Some(accepted)) = old.paint.take().unwrap().finish(&old.sites) else {
            panic!("the whole publication installs a paint baseline")
        };
        let prepare = |seed| {
            accepted.delta(
                &WebPlan::new(&next.0),
                (&full.edit_environment, &full.pointer.css),
                true,
                None,
                Shift::literal(&before, &after, true).unwrap(),
                seed,
            )
        };
        let why = prepare(Seed::None).err().unwrap();
        assert_eq!(why, "a token has a computed, nested or unsupported reader");
        let seeded = prepare(Seed::IgnoreTheme);
        if whole_changes == 0 {
            assert_eq!(
                seeded.err().unwrap(),
                "the paint binding differs from its retained declaration"
            );
        } else {
            let seeded = seeded.unwrap().styles;
            assert_eq!(
                seeded.len(),
                1,
                "the seed emits only the direct colour reader"
            );
            assert_ne!(
                seeded, changed,
                "the seed leaves the shadow on the old colour"
            );
        }
        eprintln!("{name} seed refused: {why}");
    }
}
