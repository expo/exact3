use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "a1042fcffdada813e6b2ad72b2e2891a8baf493cc36d322c5a9a6216d42b994a",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "087345192054bea1a04d534db139c486af4b7f4eeaed466b7577cff3de68235b",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "51a13e411a595312f991a50b6ce8380f6c11bf7b523551185a1ead6ac21ad9bf",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "47de0cd21490a5b11d1835c4f44de79444daa467315254726162085d7c4fadae",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "aaaf5574d3f15e945a4874da8aca531d7cff223af93f3bab8ef45a643d22ec35",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "5c60af7807ca90fdbe64f313d1ecc5f49d914e9e7318520accf5150d589ded45",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "fde2fd549365ed73dd42b63ac17bb1b1eed53c9bcd464d6a14887b918da855b6",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "693333a24553c1d748d3d581aa48a072392de8446f3b852fa9ca7a830bd6cab3",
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
            "03c6a3945655da9d57bf0073e2822a0746d140b7a7617fba3c79ae5cc5f4a90c",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "7c6870796512a6279a4c7a8e2ba6a14e9d66cf0524e4549b641e668dcb1eb673",
        ),
        (
            "feOrder",
            "5781ca2e18c15ec716e3763e9e3fe6106e3d2223b52f9bf1271d5219ee4860f4",
        ),
        (
            "textX",
            "54035ba0db16897ecb83afd3b442153b286c14d82f970d22f946ea5d2e4427ec",
        ),
        (
            "textY",
            "7e82bd641002b6a347801b620c4d82f37ee1fcd126c581bef870a85bb7a08176",
        ),
        (
            "textDx",
            "f0db130085d3a7c430c6c8867bc401c210b06d747084578ed8eb6def024c930c",
        ),
        (
            "textDy",
            "d5a85c1827d61357095fa647980ccbd0366af09a736ac5e6f0e7bb331f2f150e",
        ),
    ];
    let lights = [
        (
            "lightX",
            "c5c89aafafb4d87c5cd60a25d69fa14af52f441862980408dad20960bb25c769",
        ),
        (
            "lightY",
            "c50eb6e4d1246a8ce3b7ee94f6b1cd3bdc349bf7ff38f54fcaf670de06221a17",
        ),
        (
            "lightZ",
            "be7ce26bb7e9a495dc0b307ff1855aae2b012c2ff9efb5a194dcc7bac309ec3a",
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
