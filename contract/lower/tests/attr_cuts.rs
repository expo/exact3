#[path = "attr_cuts/legacy.rs"]
mod legacy;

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

// Plans emitted by the legacy spellings in their matching SVG contexts.
const SVG_DIGESTS: &[&str] = &[
    "1201de73795f20f82cb764f27da631c5952b08ceaf536eff94cdf52effc0f0ee",
    "a43ea4b60f47b58a6cd34de8e7d6775721045df4920874f2df1b497543796a33",
    "1c28985cb0458f23914f577a3083b3b9ac1c7b5502b91d43bd9324d4e1eb9667",
    "5edcc309f67975153371ba64eb1187c3ee4a1512aa689231bd94d62a928c743a",
    "9f52af502931f62e36ba344d526359b8183d7351643b34b11eff7223e1a6ab86",
    "043f66e55bb784f16682ff919ca9564506c49a1f2532c302209de1443577c1f5",
    "9aef4179ced38bc374b19aa756965b31fea5eb5dc21f1501e4be645409f4c0ea",
    "1d86b243e094c5775a9e5043914acc9c6ab2b43f8a9f91f3f9e5c5ccfbdccc8b",
    "ecbe349cdd358ce7abbb38960777b286e923f40c5aa8cfc5fc8220a53c710605",
    "6ae79c653d04d65677446cdd406eb8d6313b9e3ce21bb77f5767d805ea266856",
    "22d7dd190c452e35eed1d02362bd986f712287b9c531817554ce3c4e1d6156e1",
    "8f86ee4ce99d66aa436993dafa3f85aa789d63c1952bc7c4d36da500ac46c9ea",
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
            "371eadb63aae644f7c84447574cfdc1e6c633d7362409593821469b7cc83d497",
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
                "holds `text` or `time` runs",
                mapped,
            );
        }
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
