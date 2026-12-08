use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "0cb347a748fcd39e17c31c7fa1e7f1109ac06d378a361cff35dc56812bc8dd36",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "09d1953bb2ddbeda1320cebca1f5943c4869c26bf1a4f725c8f1af4bfeda5577",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "73ff014102a1454b0c9d61606a66f69eda6336b3c5b6f2c73349ca361323070d",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "ae359d1d74993a8c6ab5d967b6863142db091788f0cc8c93154be8af99758bf8",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "05c6e7792f4f5a3a5d1f9c1bc1498a3b47e9704aecdb89c56f63dae9baf99167",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "78b1eb5c0a5407701667a5479a9859b7f83779f35359686ef30b7d30419ef4c4",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "dbcaad4b3cff6a1ff30e5ca820f7d8c0c01d0c74cdd871f6340e02b6f8a61500",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "6ab92a993f0a46f8c9c21ccb3bc9f0ee2c191920eaf1c61418f918ee54b9927b",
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
            "7d97f44f31465aa5806d39f37038ad63b6a32fd959af89a592c66f23fefaaea0",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "3e0896993297115de53b8d6a2e5e2ff1b09144bd582e9cee1a446a89ac912a96",
        ),
        (
            "feOrder",
            "4587e0504760760fc9baae6a9845dd5dcf465879b0d0cd314508448cbcc0cd3f",
        ),
        (
            "textX",
            "2b3d0c1e4d74a51b04c05f76ffd5099b2e4c01866b1c919bddd22b007666d34b",
        ),
        (
            "textY",
            "786ec53d83bb8b3ab54ea2bbfc24054bea0fed7f7d5656faa1b2c23f075dbca3",
        ),
        (
            "textDx",
            "99ede128fd20018737bacdb6241fe5b7bf97fa01848effa6a0156072a8785977",
        ),
        (
            "textDy",
            "3aebd232f7b239d95e8a0e8e1a1121818c5de8e383d2fae4f662c48765bf315e",
        ),
    ];
    let lights = [
        (
            "lightX",
            "73538d516fb66358e35bea54a72bec2ec3693843225a0d6172bff7c398b83148",
        ),
        (
            "lightY",
            "1bb6c31f434a27c98f99dffcaf7bdf74e17b4840c3eaa329249f92997a08b54a",
        ),
        (
            "lightZ",
            "d8f9f60e2a3a571fda6e3b4edc328023ecbe479f48b40c9d71abaf4e13948206",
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
