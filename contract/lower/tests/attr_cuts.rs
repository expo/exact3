#[path = "attr_cuts/legacy.rs"]
mod legacy;
#[path = "attr_cuts/press.rs"]
mod press;

use contract_lower::{LowerError, Profile, Sites};
use exact_kernel_style::StyleId;
use exact_plan::Plan;
use sha2::{Digest, Sha256};

fn lower(view: &str, mapped: bool) -> Result<Plan, Vec<LowerError>> {
    compile(&format!("component App\n  view\n    {view}\n"), mapped)
}

fn compile(source: &str, mapped: bool) -> Result<Plan, Vec<LowerError>> {
    compile_with_sites(source, mapped).map(|(plan, _)| plan)
}

fn compile_with_sites(
    source: &str,
    mapped: bool,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    let file = contract_syntax::parse(source).unwrap();
    let checked =
        contract_types::check_all(&file, mapped, contract_lower::tags::style, None).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    contract_lower::lower_all(&checked, &analysis, None, mapped, Profile::Web, None)
}

const SVG: &str = "svg width=32 height=32\n      ";
const FILTER: &str = "svg width=32 height=32\n      defs\n        filter id=\"effect\"\n          ";
const SVG_WORDS: &[(&str, &str, &str, &str)] = &[
    ("feOffset", "feDx", "dx", "2"),
    ("feOffset", "feDy", "dy", "2"),
    ("feMorphology", "feRadius", "radius", "\"2\""),
    ("feDisplacementMap", "feScale", "scale", "2"),
    ("feConvolveMatrix", "feOrder", "order", "\"2\""),
    (
        "feDiffuseLighting\n            fePointLight",
        "lightX",
        "x",
        "2",
    ),
    (
        "feDiffuseLighting\n            fePointLight",
        "lightY",
        "y",
        "2",
    ),
    (
        "feDiffuseLighting\n            fePointLight",
        "lightZ",
        "z",
        "2",
    ),
    ("text \"words\"", "textX", "x", "\"2\""),
    ("text \"words\"", "textY", "y", "\"2\""),
    ("text \"words\"", "textDx", "dx", "\"2\""),
    ("text \"words\"", "textDy", "dy", "\"2\""),
];

fn svg(tag: &str, word: &str, value: &str) -> String {
    let container = if tag.starts_with("text") { SVG } else { FILTER };
    format!("{container}{tag} {word}={value}")
}

fn digest(view: &str, mapped: bool) -> String {
    sha(&lower(view, mapped).unwrap())
}

fn sha(plan: &Plan) -> String {
    format!("{:x}", Sha256::digest(plan.encode()))
}

fn refused(view: &str, hint: &str, mapped: bool) {
    let Err(errors) = lower(view, mapped) else {
        panic!("{view} compiled; expected a refusal naming {hint}");
    };
    assert!(
        errors.iter().any(|e| e.message.contains(hint)),
        "{view}\nexpected {hint:?}, got {errors:?}"
    );
}

// Plans emitted by the legacy spellings in their matching SVG contexts.
const SVG_DIGESTS: &[&str] = &[
    "de2c2adc36186ebc9f58e047383d89c8d7862118b9b08ae9723178e138260f68",
    "928003f0a7e46b050bde418cba81bf04c46709f26f560762fa0c9c5d2adb6472",
    "d756ed5347cc95256f2af131a21ed84fbd04d75a7911a59b634a9fe06bf1941c",
    "a32c74a77fd6850b7c9eb367352e53d566d362df42c121d80b1f0c7d785f83fc",
    "bc527ac0449db9cec8e6ed4c9159bccf1329e62831d3c27cf8b0456d5ee3d698",
    "087f0b0e0bed95c7fb424047c3e88b8fef7c30d96bc74dc99e8e761e82a9a988",
    "77211808d942c0c74631b37ec2d0e3ecf00b8dc1b098240141e64b58b53b193b",
    "4007de04d6dc7e2bbf6fa7c8ce9960ea5b0fadaeea6773e5e73c2ff1024173fd",
    "005641d73c55c199290c130a27b799f993d7378c467366fe32e820538689740d",
    "6fc673a4c8ef03da37f74c8ef887e19e555f78d604368448129a19a8a56af5df",
    "64bb92dd9154af6cb3ac309f67ee531fcd53ecaec42c4852cd88c3b06ca1b01a",
    "3fec943989a88337f776acf3d4c150de816dfed682f7ca05e97280bd8af242fe",
];

#[test]
fn svg_legacy_spellings_are_refused_on_their_svg_owners() {
    for mapped in [false, true] {
        assert_eq!(SVG_WORDS.len(), SVG_DIGESTS.len());
        for (&(tag, old, new, value), prior) in SVG_WORDS.iter().zip(SVG_DIGESTS) {
            refused(&svg(tag, old, value), &format!("`{new}`"), mapped);
            assert_eq!(digest(&svg(tag, new, value), mapped), *prior, "{old}");
        }
    }
}

#[test]
fn computed_svg_props_keep_their_plan_beside_motion() {
    let source = r#"keyframes Move
  from x=4
  to x=8

component App
  state offset = 2
  view
    svg width=32 height=32
      defs
        filter id="effect"
          feOffset dx=offset dy="2" result="shifted"
      rect x=10 y=10 width=12 height=12 filter="url(#effect)" animation="Move 1s" transition="opacity 1s"
"#;
    for mapped in [false, true] {
        let (plan, sites) = compile_with_sites(source, mapped).unwrap();
        assert_eq!(
            sha(&plan),
            "5c29be2d6a76b0041fda5aee2780eccfcf8f244b60510394226f68f2c6e3d448",
        );
        if mapped {
            let sites = sites.unwrap();
            for (id, name, column) in [
                (StyleId::Animation, "animation", 63),
                (StyleId::Transition, "transition", 83),
            ] {
                let written = sites
                    .nodes
                    .iter()
                    .flat_map(|node| &node.rows)
                    .find_map(|(row, origin)| (*row == id).then(|| origin.written()).flatten())
                    .unwrap();
                assert_eq!(
                    (&*written.name, written.span.line, written.span.col),
                    (name, 12, column)
                );
            }
        }
    }
}

#[test]
fn prose_blocks_accept_paragraph_attributes() {
    for mapped in [false, true] {
        for view in [
            "p \"Words\" markup=\"markdown\" text-box=\"trim-both cap alphabetic\"",
            "blockquote\n      p \"Quoted words\" text-box-trim=\"trim-start\"",
            "ul\n      li\n        p \"Words\"",
            "ol\n      li\n        p \"Words\"",
        ] {
            lower(view, mapped).unwrap_or_else(|errors| panic!("{view}: {errors:?}"));
        }
        refused(
            "p\n      text \"Words\" text-box-trim=\"trim-start\"",
            "on an inline `text` run",
            mapped,
        );
    }
}

#[test]
fn paragraphs_cannot_be_inline_runs() {
    for mapped in [false, true] {
        for block in ["text", "p"] {
            refused(
                &format!("{block}\n      p \"One\"\n      p \"Two\""),
                "holds `text`, `strong`, `em` or `time` runs",
                mapped,
            );
        }
    }
}

#[test]
fn strong_and_em_compile_as_inline_runs_and_name_controls() {
    for mapped in [false, true] {
        for view in [
            "p\n      text \"Read \"\n      strong \"carefully\"\n      text \" and \"\n      em \"now\"",
            "p\n      strong\n        em \"very\"",
            "strong \"Standalone emphasis\"",
            "em \"Standalone stress\"",
            "button\n      strong \"Confirm\"",
            "link href=\"/help\"\n      em \"Details\"",
        ] {
            lower(view, mapped).unwrap_or_else(|errors| panic!("{view}: {errors:?}"));
        }
        refused(
            "p\n      strong \"Words\" color-scheme=\"dark\"",
            "color-scheme",
            mapped,
        );
        refused(
            "strong \"Words\" text-box-trim=\"trim-start\"",
            "text-box-trim",
            mapped,
        );
        // A run nested in a run is the paragraph's run too.
        for nested in [
            "p\n      strong\n        text \"Words\" text-box-trim=\"trim-start\"",
            "p\n      em\n        text \"Words\" text-box-trim=\"trim-start\"",
            "p\n      strong \"Words\" text-box-trim=\"trim-start\"",
        ] {
            refused(nested, "on an inline `text` run", mapped);
        }
        refused(
            "em\n      image \"/icon.png\"",
            "holds `text`, `strong`, `em` or `time` runs",
            mapped,
        );
    }
}

#[test]
fn authatt2_retired_spellings_are_refused_with_replacements() {
    for mapped in [false, true] {
        // DOM `keydown` replaces Exact-only `key=` handler.
        let key_old = "component App\n  action hear(k: string)\n  view\n    input key=hear aria-label=\"Key\"\n";
        let key_new = "component App\n  action hear(k: string)\n  view\n    input keydown=hear aria-label=\"Key\"\n";
        let Err(errors) = compile(key_old, mapped) else {
            panic!("`key=` handler compiled");
        };
        assert!(
            errors.iter().any(|e| e.message.contains("`keydown`")),
            "{errors:?}"
        );
        let plan = compile(key_new, mapped).unwrap();
        assert_eq!(plan.handlers.len(), 1);
        assert_eq!(plan.handlers[0].event, exact_plan::EventKind::Key);

        // `:active { scale=... }` replaces `-exact-press-scale`.
        refused("button \"OK\" -exact-press-scale=0.97", ":active", mapped);
        refused("button \"OK\" press-scale=0.97", ":active", mapped);
        let press_plan = lower("button \"OK\"\n      :active\n        scale=0.97", mapped).unwrap();
        assert!(press_plan.nodes.iter().any(|n| n.bindings.iter().any(|id| {
            let b = press_plan.binding(id);
            b.kind == exact_plan::BindingKind::Style && b.id == StyleId::PressScale as u16
        })));
        refused(
            "button \"OK\"\n      :active\n        scale=0",
            "positive scale",
            mapped,
        );

        // Inverted-boolean AVKit media aliases name HTML's standard attributes with inversion warning.
        refused(
            "video \"/clip.mp4\" allowsPictureInPicturePlayback=false",
            "disablepictureinpicture",
            mapped,
        );
        refused(
            "video \"/clip.mp4\" allowsPictureInPicturePlayback=false",
            "inverted boolean",
            mapped,
        );
        refused(
            "video \"/clip.mp4\" entersFullScreenWhenPlaybackBegins=false",
            "playsinline",
            mapped,
        );
        refused(
            "video \"/clip.mp4\" entersFullScreenWhenPlaybackBegins=false",
            "inverted boolean",
            mapped,
        );
        assert!(contract_lower::tags::renamed("allowsPictureInPicturePlayback").is_none());
        assert!(contract_lower::tags::renamed("entersFullScreenWhenPlaybackBegins").is_none());

        // Standalone `list listStyle="..."` replaces `list appearance="auto"`.
        refused(
            "list appearance=\"auto\"\n      section\n        text \"Row\"",
            "listStyle",
            mapped,
        );
        refused(
            "list appearance=\"none\" listStyle=\"inset-grouped\"\n      section\n        text \"Row\"",
            "appearance=\"none\"",
            mapped,
        );
        refused(
            "column listStyle=\"plain\"\n      text \"Row\"",
            "listStyle",
            mapped,
        );
        for style in ["inset-grouped", "grouped", "plain"] {
            let plan = lower(
                &format!("list listStyle=\"{style}\"\n      section\n        text \"Row\""),
                mapped,
            )
            .unwrap();
            let row = plan
                .nodes
                .iter()
                .flat_map(|node| node.bindings.iter())
                .map(|id| plan.binding(id))
                .find(|row| {
                    row.kind == exact_plan::BindingKind::Prop
                        && row.id == exact_kernel_style::PropId::ListStyle as u16
                })
                .unwrap();
            assert!(row.written, "{style}");
        }
    }
    // `alertPart` and retired spellings are absent from authorable vocab.
    let listed: Vec<&str> = contract_lower::vocab::attrs()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    for retired in [
        "key",
        "-exact-press-scale",
        "allowsPictureInPicturePlayback",
        "entersFullScreenWhenPlaybackBegins",
        "alertPart",
    ] {
        assert!(
            !listed.contains(&retired),
            "`{retired}` still in vocab::attrs()"
        );
    }
    assert!(listed.contains(&"keydown"));
    let tags: Vec<&str> = contract_lower::vocab::tags()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert!(tags.contains(&"strong") && tags.contains(&"em"));
}

/// The plan `list appearance="none"` lowered to before `listStyle` held the
/// projection choice (the base control's build of the same view).
const OWN_ROWS_DIGEST: &str = "0a65fe3d962c4a1980fe32029d19105539fb5fc39aa1721c01f2076bf6ff6dcb";

#[test]
fn a_lists_projection_is_its_list_style() {
    let rows = |plan: &Plan| {
        plan.nodes
            .iter()
            .flat_map(|node| node.bindings.iter())
            .map(|id| plan.binding(id))
            .any(|row| {
                row.kind == exact_plan::BindingKind::Prop
                    && row.id == exact_kernel_style::PropId::ListRows as u16
            })
    };
    let own = "list listStyle=\"none\" testId=\"feed\"\n      text \"Row\"\n      text \"Row\"";
    for mapped in [false, true] {
        // Rows of the author's own drawing: no cells, and the plan the old
        // spelling made, byte for byte.
        let plan = lower(own, mapped).unwrap();
        assert!(!rows(&plan));
        assert_eq!(sha(&plan), OWN_ROWS_DIGEST);
        // A list that says nothing is a list of cells, `appearance` or not
        // being no part of the choice.
        assert!(rows(
            &lower("list testId=\"feed\"\n      text \"Row\"", mapped).unwrap()
        ));
        for written in ["appearance=\"none\"", "appearance=\"auto\""] {
            refused(
                &format!("list {written}\n      text \"Row\""),
                "listStyle=\"none\"",
                mapped,
            );
        }
        refused(
            "column listStyle=\"none\"\n      text \"Row\"",
            "listStyle",
            mapped,
        );
        // A shared style chooses it too, and the list-owner check holds
        // after the class is expanded.
        for style in ["inset-grouped", "none"] {
            let source = format!("style Look\n  listStyle=\"{style}\"\n\ncomponent App\n  view\n    list class=Look\n      section\n        text \"Row\"\n");
            compile(&source, mapped).unwrap_or_else(|e| panic!("{style}: {e:?}"));
        }
        let Err(errors) = compile(
            "style Look\n  listStyle=\"inset-grouped\"\n\ncomponent App\n  view\n    column class=Look\n      text \"Row\"\n",
            mapped,
        ) else {
            panic!("a column took a list style");
        };
        assert!(
            errors.iter().any(|e| e.id == "lower-grouped-list"),
            "{errors:?}"
        );
    }
}

/// The press fixtures moved from `-exact-press-scale` to `:active` `scale`,
/// each with the plan the base control's build of its old spelling encoded:
/// the `:active` part written where the old row stood among the node's rows
/// lowers at that place.
const PRESS_FIXTURES: &[(&str, &str, &str)] = &[
    (
        "press",
        include_str!("fixtures/press.contract"),
        "0cdcbaf7bba9e3678694bf5ff9ca36bb8bd4a1d30e9b10ff2215df3c9685212e",
    ),
    (
        "press-paint",
        include_str!("fixtures/press-paint.contract"),
        "9b160f8cf3dec5f13f88a69ab085264f4d634553942779dad76c2da07bde44a3",
    ),
    (
        "rowsmore",
        include_str!("fixtures/rowsmore.contract"),
        "12cbd8ae9b014996a2375aeb2cea79278d697f455fb5a13b06e4a19fd66882d3",
    ),
    (
        "motion-feel",
        include_str!("../../corpus/motion-feel.contract"),
        "0c8a04a17fe7dcee01e4b8058fb4c2fe6e08d34538dd8fc7a5a0f171eda495ea",
    ),
];

/// `source` with each `:active` part holding only a `scale` folded back to
/// the retired row on the line above, the rows below it joined there: the
/// spelling the fixture had before it was migrated. Also how many it folded.
fn retired(source: &str) -> (String, usize) {
    let lines: Vec<&str> = source.lines().collect();
    let (mut out, mut folded, mut i) = (Vec::<String>::new(), 0, 0);
    while i < lines.len() {
        let depth = |l: &str| l.len() - l.trim_start().len();
        let part = matches!(lines[i].trim(), ":active" | ":active:")
            && lines
                .get(i + 1)
                .is_some_and(|l| l.trim().starts_with("scale="))
            && lines
                .get(i + 2)
                .is_some_and(|l| depth(l) == depth(lines[i]));
        if part {
            let value = lines[i + 1].trim().trim_start_matches("scale=");
            let owner = out.last_mut().expect("the owner's line");
            let base = owner.strip_suffix(':').unwrap_or(owner).to_string();
            *owner = format!(
                "{base} -exact-press-scale={value} {}",
                lines[i + 2].trim_start()
            );
            folded += 1;
            i += 3;
        } else {
            out.push(lines[i].to_string());
            i += 1;
        }
    }
    (out.join("\n") + "\n", folded)
}

#[test]
fn migrated_press_fixtures_keep_their_plans() {
    for mapped in [false, true] {
        for ((name, source, digest), parts) in PRESS_FIXTURES.iter().zip([1, 1, 2, 2]) {
            let plan = compile(source, mapped).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(sha(&plan), *digest, "{name}");
            // `contract migrate` writes the fixture from its retired
            // spelling and yields the exact same plan.
            let (before, folded) = retired(source);
            assert_eq!(folded, parts, "{name}: the retired rows");
            assert!(before.contains("-exact-press-scale="), "{name}");
            let after = contract_syntax::migrate::migrate(&before)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(sha(&compile(&after, mapped).unwrap()), *digest, "{name}");
        }
        // Seed: the part after the node's other rows, where the migrator
        // once put it, lowers after them: another plan, which the digest
        // check refuses.
        let (_, press, digest) = PRESS_FIXTURES[0];
        let (before, _) = retired(press);
        let line = "      button press=press -exact-press-scale=0.8 testId=\"shrinks\" width=200 height=80 background-color=\"#2563eb\" border-width=0 border-radius=12\n";
        assert_eq!(before.matches(line).count(), 1, "the seed's anchor");
        let trailing = before.replace(
            line,
            "      button press=press testId=\"shrinks\" width=200 height=80 background-color=\"#2563eb\" border-width=0 border-radius=12:\n        :active:\n          scale=0.8\n",
        );
        assert_ne!(sha(&compile(&trailing, mapped).unwrap()), digest);
    }
}

#[test]
fn time_names_a_link_from_datetime() {
    for mapped in [false, true] {
        lower(
            "link href=\"/schedule\"\n      time datetime=0 format=\"date-full\"",
            mapped,
        )
        .unwrap();
    }
}

#[test]
fn detail_search_requires_a_header_search_and_a_named_result_root() {
    let source = r#"column:
      header:
        input type="search" aria-label="Find" aria-controls="results" searchResultsPlacement="detail"
      column id="results":
        text "Results""#;
    for mapped in [false, true] {
        lower(source, mapped).unwrap();
        for bad in [
            source.replace("header:", "column:"),
            source.replace("\"search\"", "\"text\""),
            source.replace("\"detail\"", "\"sidebar\""),
            source.replace("aria-controls=\"results\"", ""),
            source.replace("aria-controls=\"results\"", "aria-controls=\" \""),
        ] {
            let errs = lower(&bad, mapped).err().expect("invalid placement");
            assert!(
                errs.iter()
                    .any(|e| e.message.contains("searchResultsPlacement")),
                "{errs:?}"
            );
        }
    }
}

#[test]
fn spring_loading_belongs_to_a_link_with_a_destination() {
    for mapped in [false, true] {
        let source = r#"component App
  state loading = true
  view:
    link href="/collections" springload=loading:
      text "Collections"
"#;
        compile(source, mapped).unwrap();
        for bad in [
            source.replace("link href=\"/collections\"", "view"),
            source.replace("href=\"/collections\" ", ""),
            source.replace("springload=loading", "springload=1"),
        ] {
            let errors = compile(&bad, mapped).err().expect("invalid spring loading");
            assert!(
                errors.iter().any(|e| e.message.contains("springload")),
                "{errors:?}"
            );
        }
    }
}
