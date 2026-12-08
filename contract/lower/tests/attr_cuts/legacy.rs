use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "9cbbca256b70b94021f79ae7217ab8db4cd9c8ed41e732e47c987d819e9a3d16",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "5e7fdc8434a991247ca3f86f09a9e4a32f1b6b0abdf49d0bec11781ce9f0cfcb",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "2326d9421e57bc9ff0f36a79ec11e3fba41b98cb72ee252c622a68f14536417f",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "02ac0d7d5e8892bd54b97772d367acc598b40e18c90cf7acae302d60173744aa",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "678a0be77450fe8b479e4b5f262f36d5cf5a9d38b943fb6a891469e4d418e5b1",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "978220ceaf11f0a3076f619dc565fb40adf15fe4618cea43a61de95cc9083b7e",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "288987fa1fb5149d66483df49db819f2f7ee097ccc1b91a809d9948bfbc52b2b",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "9dbe61263bf8e4e8ce1e7b8feff9ca11fb882fe8cb90d44e89889a041b3eab39",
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
            "83be51c3e1fba94e7be2659cf959fae873a61de3f0659f82bfe0d5fec3741de3",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "8dcfa768ba701b2b7afb1e37dc1163b607cd662bc7bd72376623ff953aff9b38",
        ),
        (
            "feOrder",
            "2e88be7cdeb956e14e68e0202c6043b011ad5715cafc8f058a63369495339a83",
        ),
        (
            "textX",
            "9df9026419ed2624c19474580d7fa43d6897547461d80bd3ea31b5634537e302",
        ),
        (
            "textY",
            "0f42771f91c4f8de3d598b7854ad3a0a4cf8dc1f5da6e6c3ed03cddb99c53311",
        ),
        (
            "textDx",
            "3d6b79588cc7ccf64490a0fe04604ec843fe910d57163bf6ef9a95fa5dd60bf5",
        ),
        (
            "textDy",
            "436fa529a21a805d93e0b2dc728a2e7cfd26cdaf1dc3fd5104a3932324a11f56",
        ),
    ];
    let lights = [
        (
            "lightX",
            "71102a8463eb08266d44fa5cbdcab7cef2aa92b9ecf55e715b3ca99856d76ec1",
        ),
        (
            "lightY",
            "fd0ebcfe820498e417f99904342d716a774221e504dbc79f6ccc07ef4eadbdc0",
        ),
        (
            "lightZ",
            "096d8adde36207b989b02a68ea634b84103acbf30914977427eca6e08b3739ad",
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
