#[path = "attr_cuts/legacy.rs"]
mod legacy;
#[path = "attr_cuts/press.rs"]
mod press;

use contract_lower::{LowerError, Profile, Sites};
use exact_kernel::StyleId;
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

// Plans emitted by the spellings in their matching SVG contexts (Format 7).
const SVG_DIGESTS: &[&str] = &[
    "108b5de25181cd78e7680eaf876f88b3ebfbac8a51a632bd2ad19b48cf0caac1",
    "9a9bded6ffdfebc0794d7135ae242377f7d4352bf1fbafc8465792dea630cd47",
    "1683e131cc567395d512c73f6537fbf1948352580c47bae09c850d8d4ab21db5",
    "65580757aa76f5ed26857b011c44ccf51d1b0d292c98fef6137b67cfa969013c",
    "1a372e81ff206f99f6d759af255c8e270a4706ba4eee3bbeaf4e241c2edefbf6",
    "97e27f541f493d0079ae06e22547440b88a5e063458010443d83bb68bc46414f",
    "15c03dd30dae87bb6b1c871e7c1823a631486222aebea7d185a0113225f35a04",
    "958c19ac05c9e794b08294982d41c8806de40a59e51f55ede324db921ce8b907",
    "512646514f1c58c9331659f5bd263ed7e120ff5d3d1bc6c35d1cc2a78540377c",
    "d866735939b59532d8de2c29f71ce6003f38ea26b7c0b1c4dd39369737a34047",
    "b491d72bd339dfdb0477027df016fdc5cf70f413f19c5f53577c956d286e13bb",
    "2b4051192fe7fd17cbd99121bef6c24b85d7d6aadefc75146fdb9fc272b27150",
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
            "cfd2575b75b1a6952ecbf912363f2c3ec26a76de4bd173fe0f4b665784317ea9",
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
                        && row.id == exact_kernel::PropId::ListStyle as u16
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
const OWN_ROWS_DIGEST: &str = "e61885e17579a07d455c952489a3ee163a856f9aa6d026a7bd16e9147b10177c";

#[test]
fn a_lists_projection_is_its_list_style() {
    let rows = |plan: &Plan| {
        plan.nodes
            .iter()
            .flat_map(|node| node.bindings.iter())
            .map(|id| plan.binding(id))
            .any(|row| {
                row.kind == exact_plan::BindingKind::Prop
                    && row.id == exact_kernel::PropId::ListRows as u16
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
        include_str!("../../../host/web-js/conformance/press.contract"),
        "2941fef849aac8ef5c5529acc0d57075b614703bd62ce503c97547ca08a4451d",
    ),
    (
        "press-paint",
        include_str!("../../../host/web-js/conformance/press-paint.contract"),
        "6e898f51ecb80638f46c7a4c692d83d9e7431ca00f3f3480b8c0cb569f25a4fb",
    ),
    (
        "rowsmore",
        include_str!("../../../host/web-js/conformance/rowsmore.contract"),
        "8f048c322d7c4174cd6678d9c3676fffec54856f7d7f66a12ebc54e0698bbf00",
    ),
    (
        "motion-feel",
        include_str!("../../corpus/motion-feel.contract"),
        "418486f309e01073609a35943735ff4935496aa65d8ddc82788490636c094625",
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
        let part = lines[i].trim() == ":active"
            && lines
                .get(i + 1)
                .is_some_and(|l| l.trim().starts_with("scale="))
            && lines
                .get(i + 2)
                .is_some_and(|l| depth(l) == depth(lines[i]));
        if part {
            let value = lines[i + 1].trim().trim_start_matches("scale=");
            let owner = out.last_mut().expect("the owner's line");
            *owner = format!(
                "{owner} -exact-press-scale={value} {}",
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
            // spelling, byte for byte, and so the same plan.
            let (before, folded) = retired(source);
            assert_eq!(folded, parts, "{name}: the retired rows");
            assert!(before.contains("-exact-press-scale="), "{name}");
            let after = contract_syntax::migrate::migrate(&before)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(after, *source, "{name}");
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
            "      button press=press testId=\"shrinks\" width=200 height=80 background-color=\"#2563eb\" border-width=0 border-radius=12\n        :active\n          scale=0.8\n",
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
