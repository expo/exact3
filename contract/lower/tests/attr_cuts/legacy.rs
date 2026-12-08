use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "dbadf9ed6be3631e72792e7fd294ccffedb1594245685c911c94de404102c731",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "4e2d01e42345d27be9abe3d12436002c343f5dd60ebc9f88399ee0442c5a5232",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "e46eabb187a1d7b75ce228c9286c72153ff6e99ca141cda39e023246c5b43be7",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "38777dadbe29ec6e788f94e1ccddd8ae6e6f6c42151125e06910704829a382ae",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "6681f91d52d3b05fe66cf4346385f4e738949be31ec4ab2b01370c6f2fc9caf3",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "3c6b65dcea0de2a271ee6126a3be274f7a9286a29465e148b4d938de1c2eca60",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "89ae8daf68d444ae3d1b2de6d44ab69edbb1b32d6bfb1cc47ee9dfaf64aa6720",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "87fd7edb1386babbe17ab759af0ae0bdbecf173cbb7f37c81f6a2ae240ffd9b7",
        ),
    ];
    for mapped in [false, true] {
        let outcomes: Vec<_> = legacy
            .iter()
            .filter_map(|(view, expected)| match lower(view, mapped) {
                Ok(plan) if sha(&plan) == *expected => None,
                Ok(plan) => Some(format!("{view}: {} != {expected}", sha(&plan))),
                Err(errors) => Some(format!("{view}: {errors:?}")),
            })
            .collect();
        assert!(outcomes.is_empty(), "{}", outcomes.join("\n"));
        refused(
            "button \"OK\" -exact-press-opacity-to=0.5",
            "`:active`",
            mapped,
        );
    }
}

#[test]
fn grouped_list_requires_list_style_directly() {
    for style in ["inset-grouped", "grouped", "plain"] {
        let view = format!("list listStyle=\"{style}\"");
        for mapped in [false, true] {
            let plan = lower(&view, mapped).unwrap();
            let row = plan
                .nodes
                .iter()
                .flat_map(|node| node.bindings.iter())
                .map(|id| plan.binding(id))
                .find(|row| row.kind == BindingKind::Prop && row.id == PropId::ListStyle as u16)
                .unwrap();
            assert!(row.written, "{view}");
        }
    }
}

#[test]
fn proposed_replacements_select_different_bindings() {
    for (old, new) in [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "image \"/icon.png\" accent-color=\"red\"",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "image \"symbol:add\" color=\"red\"",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "button \"OK\" accent-color=\"red\"",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "svg width=32 height=32 color=\"red\"",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "button \"OK\" appearance=\"none\"\n      :active\n        opacity=0.5",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "video \"/clip.mp4\" wakelock=\"screen\"",
        ),
    ] {
        for mapped in [false, true] {
            assert_ne!(digest(old, mapped), digest(new, mapped), "{old}\n{new}");
        }
    }
}

#[test]
fn tint_keeps_motion_and_the_shared_and_disabled_values() {
    let source = r#"keyframes Tint
  from -exact-tint-color="red"
  to -exact-tint-color="blue"

style Ink
  -exact-tint-color="red"

component App
  state muted = true
  view
    image "/icon.png" class=Ink disabled=muted transition="-exact-tint-color 1s" animation="Tint 1s"
      :disabled
        -exact-tint-color="gray"
"#;
    for mapped in [false, true] {
        assert_eq!(
            sha(&compile(source, mapped).unwrap()),
            "fe07b213daec2427b3f8b5ddde53f7409a50908149ec1f79dc4f2b331e7a3f91",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "d7ea8149862e4d3b21c1592495e64fb09b52942e81cee735b49025f797eefbe3",
        ),
        (
            "feOrder",
            "52562772e63be8c183d2f605f3733c63189900600344ce2fa94d241f542761fc",
        ),
        (
            "textX",
            "867485d0fb74cd58d4d185c315cd319eee2fbc0b629a0e54d555d145a7e69494",
        ),
        (
            "textY",
            "885b943680177ec492e4a9bdd4ee8f3b85832ce984f48b3714deefcb27339199",
        ),
        (
            "textDx",
            "b475c1bad010f370bd3647a18b0d81ac179ec636e6ac5e36af3def1ce35dd9e5",
        ),
        (
            "textDy",
            "b3f1cddd925ed251f04d87a858bf869fd547bec4e9ec39adf7297e244bb13b59",
        ),
    ];
    let lights = [
        (
            "lightX",
            "3454203cc8c8e85e29a12a86540007ba4df9a72eb2f76183a81ba9226b038407",
        ),
        (
            "lightY",
            "6438304f7711436d4939709a65369980d3b1eeb9bb49efe47ab03047a838aa1f",
        ),
        (
            "lightZ",
            "72e2f83dd46296fb964ad0d6f1c9053775f997e0a62b7b3bcf92fd9da6fc3897",
        ),
    ];
    for mapped in [false, true] {
        for (old, prior) in text {
            assert_eq!(
                digest(&format!("text \"Words\" {old}=\"2\""), mapped),
                prior,
                "{old}"
            );
        }
        for (old, prior) in lights {
            assert_eq!(digest(&svg("feOffset", old, "2"), mapped), prior, "{old}");
        }
    }
}
