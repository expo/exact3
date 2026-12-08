use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "b9c94a875b2b3c4bb43c18e1b985385001a92be23582bf521c5f8ae38d9ca2f1",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "6a367f0ac792ce46dfa0f033265f7f13b9c4bb97b50fd12276a06126156ea665",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "d7d0917c7d2afa70363c6fd11d85e78d200930a6865a882180cf121c5505a300",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "fe5dff87e426e4521e479e77d89ad5c6c55de1fc02cc0962140936ae5a7622ce",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "e789e00dbe4be4ffe5a29226881ac4886b1cf024adec9d928d628276075d346c",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "b46e456c72c0704b7426ab7f0a8140b24aa8c3a8bcd208ef26218a5da9adc8b8",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "2b80a55909e87c4c02385e51febd4e0dc5abf96a66a58bcc4f01ea9f42758117",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "b7decea04c75bed582763cb6761355a35f9c887498be557ffe96003bfedc924d",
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
            "4dc5f517740169f815ff49573ea9adb3a0a6706b57127513f45cf2aa0af92e52",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "e0f46c1f80178d0af9a5b4044010f33277e60e2a69440d358106bc955b71b510",
        ),
        (
            "feOrder",
            "f404e2c179dfe79def999b3929691e8eda19cf6e0b251b830b280dc05503865b",
        ),
        (
            "textX",
            "33879e9f5f98023c43f3f9b619a86c3e9a80fd75aef09ac28487fe9dbf8f7ac1",
        ),
        (
            "textY",
            "ecebef0030903512eb7c93b473a9efd9a7e9a790c633b118de85d529635ed31d",
        ),
        (
            "textDx",
            "0e8c9706470f568bd69dfb978cfa12a926a016d548685c3c7807dec901f2ee19",
        ),
        (
            "textDy",
            "3dda106afae0b4a3f943c0dee73c704561d8b6d40d54d408917a514839b35dc2",
        ),
    ];
    let lights = [
        (
            "lightX",
            "63163477625090fc5b911435251632ac3dd0a759ae87b79763d13f7d01d2080d",
        ),
        (
            "lightY",
            "53aa412d08a2d609236c4d4af9e1fa5540297f898c3d25e00d208f24d975039e",
        ),
        (
            "lightZ",
            "b9b4127f371e6e13e783aae4a641bb5e901b9e2c10e29458c5d7f35d73e28193",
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
