use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "a332213996d4453978a6ad364756ccd82ba82789dfc260d1314f7f75dc5a8930",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "ace08fedadfbd5f5774c27e06783da8f10f0a87fde05d8d3510b59e9c6084e95",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "f7b4ebb06ecfd0a683569249bcb9d5784e78434039ca0329eaedee9aa886625d",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "b16576250d8e1168e6fe8aba0fa222ba38dd08afcd26ec72ebb6cc65f8da96f1",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "994db3934feb1642bf641868530fa1c8fc0e6b3b481e59bb934546d75607e420",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "5c2a71218253f5166d56ad071df580a8375290926f68d76fff6704a4aa514a65",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "dfac347928cf775fb8fe74d79d3f0410cb51159988f9edcc01f4d395dd209b0e",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "08d5390f08b9dc3d66cc239b9179ebb2bf887a00060653d410fe9d5a214f490d",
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
            "be833626511f072e1983644cecbb5fa816d1030b42b258b896158f20010e620a",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "56cd4156817d862aec01a18c17c6f25158c3fcd12dd1a6e46c97881d20f0586e",
        ),
        (
            "feOrder",
            "330ff09c33ea996bc45188c2b58d0bf6090fb3de6fca390daa4a5caacb28c440",
        ),
        (
            "textX",
            "ada58db09b258aea327b032482f75a3ca6ebf69881c1f70bd6a8927a8c873cf2",
        ),
        (
            "textY",
            "25c213d17f690b8e468524f0180580557efa6b837a75c52932e9316fff95fe12",
        ),
        (
            "textDx",
            "8807e4d8fcf01bf557a1be88513305c3604e651a21f7e2efbb02d73489810ad3",
        ),
        (
            "textDy",
            "a6d1ad58a0e913761d0b1b9e7b103f29c326d12fc9d45e88b75ca2f2d6e7ac4c",
        ),
    ];
    let lights = [
        (
            "lightX",
            "356f0827a88f2533f94702b9046b293a835d28710005eca06eef6cdc6d524fbc",
        ),
        (
            "lightY",
            "db57ea4da5d8a1921e88903b0c4e76f540cfa0e2efdd5cad234eb95a5075be3c",
        ),
        (
            "lightZ",
            "1a325c48913d6491c20ad2c31112c99eddd5702be4c2fcbfdb3da0ba840622e0",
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
