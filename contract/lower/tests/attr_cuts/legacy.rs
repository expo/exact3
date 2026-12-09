use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "b53decb0c8dcce445f4cd67db870e98242ec898ee1a3b0c84660556970947beb",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "bffa87671a4eeb7d1d0e644d9d3d73a19018b5f597f220c168644ea6946f9ac9",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "4d555258ae0612541f6d27073abf0236dc291e277facad31b71c89795065eebc",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "d120d188ab9a8cf2ca2992147dc56c045fa637c7dc36010ec92731c2d3f82b04",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "e58bbabc50a31d0bc541a7b34f991f78e4a3e51d77cafbf53891e6df5dd9551d",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "872b831b8187d873bb376744545fc1695d4ee7ce65b7259b207cd90255d3b7b4",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "faa8e2450322a3132943f4fffc3ad46c666e5cf3cb3a577944c56b2ce73f5acd",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "fdd6283249cb7efa86827be7128a5e4e45bb18566bc2d8827c9289c7bab634ac",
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
            "7fbfdfe24cc891043e7268236d03251a3fd464b1ac667bb71403a0182ec61201",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "1f4e1c4e3cead20b1e9d37b0d1395a51004113a2bf8bd2bc40eda42bfe2e5290",
        ),
        (
            "feOrder",
            "1716ef23c10ad6d9ff7faa07415d4d6996b0ca068754b7e69a6f37007bb56f2e",
        ),
        (
            "textX",
            "68a95a56ae0b258dca7e44bc0e09a35816bea2a3c4a1c16ccfd372c7ccd87ad9",
        ),
        (
            "textY",
            "a00db89393f304260248a8a9e1f15977be1ee91f0d2016ba28d3fb071fa75cec",
        ),
        (
            "textDx",
            "bf72bfc9e5ee6992a2cafc8d4dcd3549872f0ba66ac093f85da57028b9a09153",
        ),
        (
            "textDy",
            "285c9b1af75a360ecc516e526c4092fe7605808597124f2b2c0f7a5933483d87",
        ),
    ];
    let lights = [
        (
            "lightX",
            "4203086d8a537b27342c465d43a08d0f2fbe37fca43339e7c732a104fd2c2d64",
        ),
        (
            "lightY",
            "17aefd6417bcdb53f86084ae3dd1ab12436a27a797e78359b80b7629563e5ae6",
        ),
        (
            "lightZ",
            "d09c3d15e0780025755069c9bf5a97f5f2b11878ed45e7474753ad05dcc420f0",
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
