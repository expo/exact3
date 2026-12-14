use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "ed0ce6b8b4567249fb83f0fc2c5556750f0e535350dd568254d8f8ea9b74d420",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "4ac176cb4171fda2025848bc74b7316cf480e782264901b0b0ecf7dc70c2172d",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "fbb2c3d524782693ca2cb9f98ea0c34e9d2a3940896e09fea6b355fe76048fb9",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "5d5ee41fbb83e86b1c4c270028ac35cfc867a3cdd79c2fe7a9d1098596cd60fe",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "209e1a189a8bee78016a39aff522ec80042906d23d834a665f8bbf0e44cfd1d8",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "b710d3bb28503cf003e11ba8ef14b70a812620febc51752ea6f15fdef143e968",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "a22c6e07aaf5c1ffbd903cb5a0a5c5fa8fb7cb51356b0b08a948b682b103c30d",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "ffb7d98f607d15800993fac0d33ececd6e303f1b6c09927a0c554aea11b3aca0",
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
            "c212e6f0e0a204029801e6cbc4d2a2cb658b791824f2e0e89edacb1e043ff006",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "a76c351c639b2755907df35312f2d7e537c21e809369f3e7d5a2ac3ef9d7a687",
        ),
        (
            "feOrder",
            "01e29b6c7d9ca33eebe94bcb8770bc7bee9ef64026129ea611377d6f43fc4f90",
        ),
        (
            "textX",
            "71d2f85abc23ff1969349d7fc8d76779d5b53ac658fe3602e2a100ea849aced3",
        ),
        (
            "textY",
            "ce79a51ae32a44d9691f60462ad2204ac4ea8b6d72e175d518147916261830df",
        ),
        (
            "textDx",
            "13327e5675aab736d293f8764c245ce865d14b0829c3610d3f518af303822034",
        ),
        (
            "textDy",
            "6c2ca5b06953220621acceff36281c74957ab48d94ab026d735d2de89199ebe5",
        ),
    ];
    let lights = [
        (
            "lightX",
            "f4291f3e254a37d6cf77e8c6f03f7f693540439cc9319d9529518771a0840593",
        ),
        (
            "lightY",
            "a2026a251784d03628823acecdb46236191a07b8d1eb310ccfb3593109317514",
        ),
        (
            "lightZ",
            "9a143a3b7e25c8ccebc7eed816682967c08ff992fa9418e6b080a0da485c19c9",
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
