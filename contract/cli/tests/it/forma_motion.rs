//! @ref LLP 1121 D3, D13 (stage 6 E) — duration and easing tokens: written
//! into a `transition` or `animation` value at build, so the plan holds the
//! values, a `when` on one is refused, and an edit to one rebuilds.

use std::path::PathBuf;

fn app(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("exact3-motion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir.join("app.contract")
}

const DESIGN: &str =
    "forma t\n\ntheme\n  duration.fast = 150ms\n  easing.standard = cubic-bezier(0.2, 0, 0, 1)\n";
const VIEW: &str = "keyframes appear\n  from opacity=0\n  to opacity=1\n\ncomponent App\n  view\n    column transition=\"background-color duration.fast easing.standard\"\n      text \"a\" animation=\"appear duration.fast easing.standard\"\n";

#[test]
fn a_motion_token_is_written_into_its_transition_and_animation() {
    let path = app("rows", &[("app.forma", DESIGN), ("app.contract", VIEW)]);
    let plan = contract::compile_path(&path).unwrap();
    let strings: Vec<&str> = plan.strings.iter().collect();
    assert!(
        strings.contains(&"background-color 150ms cubic-bezier(0.2, 0, 0, 1)"),
        "{strings:?}"
    );
    assert!(
        strings.contains(&"appear 150ms cubic-bezier(0.2, 0, 0, 1)"),
        "{strings:?}"
    );
    // The plan keeps no motion token: the rows hold the values.
    assert!(plan.theme.is_empty(), "{:?}", plan.theme.len());
    // An edit is structure: the plan the dev loop compares differs.
    std::fs::write(
        path.with_file_name("app.forma"),
        DESIGN.replace("150ms", "300ms"),
    )
    .unwrap();
    let edited = contract::compile_path(&path).unwrap();
    assert_ne!(
        exact_plan_kernel_helpers::design::structure(&plan),
        exact_plan_kernel_helpers::design::structure(&edited)
    );
}

#[test]
fn a_motion_token_varies_by_no_axis_and_is_no_other_rows() {
    let varying = "forma t\n\naxes\n  density = regular | compact\n\ntheme\n  duration.fast = 150ms\n    when density=compact: 100ms\n";
    let path = app(
        "axis",
        &[
            ("app.forma", varying),
            ("app.contract", "component App\n  view\n    text \"a\"\n"),
        ],
    );
    let e = contract::compile_path(&path).unwrap_err();
    assert_eq!(e.id, "forma-motion-axis", "{e:?}");
    let path = app(
        "other-row",
        &[
            ("app.forma", DESIGN),
            (
                "app.contract",
                "component App\n  view\n    column padding=\"duration.fast\"\n      text \"a\"\n",
            ),
        ],
    );
    let e = contract::compile_path(&path).unwrap_err();
    assert_eq!(e.id, "forma-kind", "{e:?}");
}

#[test]
fn motion_helpers_resolve_returned_tokens_only_for_motion_rows() {
    let view = r#"keyframes appear:
  from opacity=0
  to opacity=1
fn fade() -> string = "appear duration.fast easing.standard both"
fn intro(mode: string) -> string = (mode == "duration.fast" ? "none" : fade())
fn slide(on: bool) -> string = (on ? "translate duration.fast easing.standard" : "none")
component App:
  state on = true
  state mode = "go"
  view:
    column animation=(on ? intro(mode) : "none") transition=slide(on):
      text fade()
"#;
    let path = app("helpers", &[("app.forma", DESIGN), ("app.contract", view)]);
    let plan = contract::compile_path(&path).unwrap_or_else(|e| panic!("{e:?}"));
    let strings: Vec<&str> = plan.strings.iter().collect();
    for expected in [
        "appear 150ms cubic-bezier(0.2, 0, 0, 1) both",
        "translate 150ms cubic-bezier(0.2, 0, 0, 1)",
        "appear duration.fast easing.standard both",
        "duration.fast",
    ] {
        assert!(
            strings.contains(&expected),
            "missing {expected:?} in {strings:?}"
        );
    }
    assert!(!strings.contains(&"translate duration.fast easing.standard"));
    assert!(!strings.contains(&"150ms"));
}

/// An edit to a motion token, or to a dial it folds from, rebuilds: the
/// session's class, which scrubs and the live table read.
#[test]
fn a_motion_edit_proposes_a_rebuild() {
    let files = vec![("app.forma".to_string(), DESIGN.to_string())];
    let none: Vec<(String, bool)> = Vec::new();
    let synthetic = exact_forma::Synthetic {
        file: "app.forma",
        exprs: &none,
        retention: None,
        params: &exact_forma::params::NONE,
    };
    let ops = vec![(
        "app.forma".to_string(),
        exact_forma::Op::SetToken {
            name: "duration.fast".into(),
            when: Vec::new(),
            value: "200ms".into(),
            at: None,
            comment: None,
        },
    )];
    let planned = exact_forma::plan(
        &files,
        &ops,
        &contract_lower::forma_vocab(),
        false,
        synthetic,
    )
    .unwrap();
    assert_eq!(planned.class, exact_forma::Class::Rebuild);
}

/// a motion token's name is dotted, so a row reads a dotted word as
/// the token wherever it stands in the shorthand, and a property, a keyframes name or a
/// keyword never as one; written in before the keyframes' scoping and the longhands'
/// composing read the value, and through a component's prop, a shorthand's or a longhand's.
#[test]
fn a_motion_token_is_written_wherever_it_stands_before_anything_reads_it() {
    let design = "forma t\n\ntheme\n  duration.fast = 150ms\n  easing.standard = cubic-bezier(0.2, 0, 0, 1)\n";
    let view = "keyframes fast\n  from opacity=0\n  to opacity=1\n\ncomponent App\n  state on = true\n  view\n    column transition=\"1s opacity\"\n      text \"a\" transition=\"duration.fast opacity\"\n      text \"b\" animation=\"fast duration.fast\" animation-fill-mode=\"forwards\"\n      text \"c\" transition=`opacity ${on ? \"1s\" : \"2s\"} duration.fast`\n      text \"d\" animation=\"fast duration.fast easing.standard\"\n      Card(t=\"opacity duration.fast\", d=\"duration.fast\")\n\ncomponent Card\n  props\n    t: string\n    d: string\n  view\n    column transition=t\n      text \"e\" animation-name=\"fast\" animation-duration=d\n";
    let path = app("places", &[("app.forma", design), ("app.contract", view)]);
    let plan = contract::compile_path(&path).unwrap_or_else(|e| panic!("{e:?}"));
    let strings: Vec<&str> = plan.strings.iter().collect();
    assert!(strings.contains(&"1s opacity"), "{strings:?}");
    assert!(strings.contains(&"150ms opacity"), "{strings:?}");
    // Composed with its longhand: the token's time is the shorthand's.
    assert!(
        strings.contains(&"0.15s ease 0s 1 normal forwards running fast"),
        "{strings:?}"
    );
    assert!(strings.contains(&"opacity 150ms"), "{strings:?}");
    assert!(
        !strings
            .iter()
            .any(|s| s.contains("duration.fast") || s.contains("easing.standard")),
        "{strings:?}"
    );
}

/// an undotted motion token is refused; a profile's colour in the design leaves the motion
/// tokens written in; an inline `theme` (undotted names) declares none.
#[test]
fn an_undotted_name_is_refused_and_a_profile_keeps_substitution() {
    let path = app(
        "undotted",
        &[
            ("app.forma", "forma t\n\ntheme\n  fast = 150ms\n"),
            ("app.contract", "component App\n  view\n    text \"a\"\n"),
        ],
    );
    let e = contract::compile_path(&path).unwrap_err();
    assert_eq!(e.id, "forma-motion-name", "{e:?}");
    let profiled =
        "forma t\n\ntheme\n  ink = color(--brand 0.1 0.2 0.3 0.4)\n  duration.fast = 150ms\n";
    let view = "color-profile --brand src=\"assets/brand.icc\"\n\nkeyframes appear\n  from opacity=0\n  to opacity=1\n\ncomponent App\n  view\n    text \"a\" animation-name=\"appear\" animation-duration=\"duration.fast\" color=\"ink\"\n";
    let path = app(
        "profiled",
        &[("app.forma", profiled), ("app.contract", view)],
    );
    let plan = contract::compile_path(&path).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        !plan.strings.iter().any(|s| s.contains("duration.fast")),
        "{:?}",
        plan.strings
    );
    // An inline theme's names are undotted: it declares no motion token.
    let inline = "theme\n  fast = \"150ms\"\n\ncomponent App\n  view\n    text \"a\" transition=\"opacity fast\"\n";
    let e = contract::compile(inline).unwrap_err();
    assert_eq!(e.id, "forma-motion-name", "{e:?}");
}

/// `uses`: the literals the token was written into, a component's argument
/// naming it, a package's, and one through a token naming it; never a
/// comment.
#[test]
fn uses_finds_a_motion_tokens_sites_from_the_loader() {
    let design = format!("{DESIGN}  duration.quick = duration.fast\n");
    let view = format!(
        "use Spinner from \"./lib/ui.contract\"\n{VIEW}      // transition=\"opacity duration.fast\"\n      Card(t=\"opacity duration.quick\")\n      Spinner()\n\ncomponent Card\n  props\n    t: string\n  view\n    column transition=t\n      text \"c\"\n"
    );
    let path = app("uses", &[("app.forma", &design), ("app.contract", &view)]);
    std::fs::create_dir_all(path.with_file_name("lib")).unwrap();
    std::fs::write(
        path.with_file_name("lib").join("ui.contract"),
        "component Spinner\n  view\n    text \"b\" transition=`opacity duration.fast`\n",
    )
    .unwrap();
    let aliases = vec!["duration.quick".to_string()];
    let sites = contract::forma_uses::motion_sites(&path, "duration.fast", &aliases).unwrap();
    let rows: Vec<String> = sites
        .iter()
        .map(|s| format!("{} {} {}", s["file"], s["row"], s["via"]))
        .collect();
    assert_eq!(sites.len(), 4, "{rows:?}");
    assert_eq!(sites[0]["row"], "transition", "{rows:?}");
    assert_eq!(sites[1]["row"], "animation", "{rows:?}");
    assert_eq!(sites[2]["argument"]["component"], "Card", "{rows:?}");
    assert_eq!(sites[2]["via"]["token"], "duration.quick", "{rows:?}");
    // The loader's path, which the server's reply names from the app (`shown`).
    let file = std::path::Path::new(sites[3]["file"].as_str().unwrap());
    let dir = path.parent().unwrap();
    assert_eq!(
        contract::forma_uses::shown(file, dir),
        "lib/ui.contract",
        "{rows:?}"
    );
}

/// a used file's animation naming its own keyframes and a motion token keeps its keyframes
/// (scoping reads the value after the token is written in).
#[test]
fn a_used_files_animation_keeps_its_own_keyframes() {
    let path = app(
        "scoped",
        &[
            ("app.forma", DESIGN),
            ("app.contract", "use Spinner from \"./lib/ui.contract\"\nkeyframes spin\n  to opacity=0\ncomponent App\n  view\n    column\n      text \"a\" animation=\"spin 1s\"\n      Spinner()\n"),
        ],
    );
    std::fs::create_dir_all(path.with_file_name("lib")).unwrap();
    std::fs::write(
        path.with_file_name("lib").join("ui.contract"),
        "keyframes spin\n  to opacity=1\ncomponent Spinner\n  view\n    text \"b\" animation=\"spin duration.fast easing.standard\"\n",
    )
    .unwrap();
    let plan = contract::compile_path(&path).unwrap();
    let strings: Vec<&str> = plan.strings.iter().collect();
    let used = strings
        .iter()
        .find(|s| s.contains("150ms"))
        .unwrap_or_else(|| panic!("{strings:?}"));
    assert!(
        used.starts_with("spin") && !used.starts_with("spin "),
        "renamed keyframes: {used}"
    );
}

/// the other copies of the grammars take tokens too: an exit animation, a layout transition,
/// a keyframe's timing.
#[test]
fn an_exit_animation_a_layout_transition_and_a_keyframes_timing_take_tokens() {
    let view = "keyframes appear\n  from opacity=0 animation-timing-function=\"easing.standard\"\n  to opacity=1\n\ncomponent App\n  state on = true\n  view\n    column -exact-layout-transition=\"duration.fast easing.standard\"\n      if on\n        text \"a\" -exact-exit-animation=\"appear duration.fast\"\n";
    let path = app("copies", &[("app.forma", DESIGN), ("app.contract", view)]);
    let plan = contract::compile_path(&path).unwrap_or_else(|e| panic!("{e:?}"));
    let strings: Vec<&str> = plan.strings.iter().collect();
    assert!(
        !strings
            .iter()
            .any(|s| s.contains("duration.fast") || s.contains("easing.standard")),
        "{strings:?}"
    );
}

/// an easing token in a timing longhand (its function's commas are not a list's), a quoted
/// name across a template's hole, a prop or a `?:` in a template's hole, a concatenation, a
/// keyframe's timing a function returns; and `uses` says when the app does not load.
#[test]
fn an_easing_longhand_a_hole_and_a_folded_keyframe_take_tokens() {
    let view = "keyframes fade:\n  from opacity=0 animation-timing-function=curve()\n  to opacity=1\n\nfn curve() -> string = \"easing.standard\"\n\ncomponent App:\n  state name = \"fade\"\n  state on = true\n  view:\n    column animation=`'${name}' duration.fast`:\n      text \"a\" animation-name=\"fade\" animation-timing-function=\"easing.standard\"\n      Card(d=\"duration.fast\")\n      text \"c\" transition=`opacity ${on ? \"duration.fast\" : \"1s\"}`\n      text \"d\" transition=\"opacity \" + \"duration.fast\"\n\ncomponent Card:\n  props:\n    d: string\n  view:\n    text \"b\" transition=`opacity ${d}`\n";
    let path = app("round3", &[("app.forma", DESIGN), ("app.contract", view)]);
    let plan = contract::compile_path(&path).unwrap_or_else(|e| panic!("{e:?}"));
    let strings: Vec<&str> = plan.strings.iter().collect();
    assert!(
        !strings
            .iter()
            .any(|s| s.contains("duration.fast") || s.contains("easing.standard")),
        "{strings:?}"
    );
    assert!(
        strings
            .iter()
            .any(|s| s.contains("cubic-bezier(0.2, 0, 0, 1)") && s.contains("fade")),
        "{strings:?}"
    );
    std::fs::write(&path, format!("use Gone from \"./gone.contract\"\n{view}")).unwrap();
    let e = contract::forma_uses::motion_sites(&path, "duration.fast", &[]).unwrap_err();
    assert!(e.contains("gone"), "{e}");
}
