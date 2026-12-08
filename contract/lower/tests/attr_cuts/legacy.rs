use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "a8b520c8bba3b1eafde21f3227b26d3fe92059a1b5ac084c05ab80213a990921",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "f710ecbeb5ad6041dcbd01340cdb013f630d5d4dd3dd3b4eea0106f09519c12f",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "a32a777a90fddd56df75c21939c62e05a0daf0334ab37770a6d7d31a1704cfea",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "ac1c3d44769beb5e6aca17ad0ea0e08469334866b224a546f1d3fa783acc9881",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "16c9378f61a38fa48cf5497133438ffbe63aea6c5933a234f42cf79b50ca6ca5",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "ba636db85b4922f1c6e7c040dc21a9cef6fdae7e3b928c4435e40ce6bf18be3c",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "031acc14fe8c70e52a1c9f9b6043b20fc7abdf8f5f0767aa53fbc66ad6049d13",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "3d9d496f646415ff4de9e9505815b4a1891e66e857271d982373570a78319aae",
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
            "957211ebd0cdf7e66819e398499a1b3e96b8a131e57c6a00d1f6eef80aa983eb",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "f2149e38a30b98f7b76b716672570619af7321f82ccb1b7265aa0504875f49f0",
        ),
        (
            "feOrder",
            "e6ece6fbaf108a9ac7b83e5598fe04335ca8da4cdb9a6c3b8896a6927b640498",
        ),
        (
            "textX",
            "9d760f647294ff91b7fe7748ef9f6a5aa76f3cf026b2b83486605b0a6e0c2ead",
        ),
        (
            "textY",
            "bc74d350c5b02f4b16c180b91e4b2c55c8776ef1744fe79137aeeb8de9ca47a3",
        ),
        (
            "textDx",
            "dfcf47fd9fe6ab1c4a340f4c73b92a596bebdd3d808e3100f8f6fa48b58aa393",
        ),
        (
            "textDy",
            "46cfea5df38401d8ee8c61244fff901ddbe9cf3feeb39e1c65074afaa0563e87",
        ),
    ];
    let lights = [
        (
            "lightX",
            "19d6a3b4067c0d9dd3d74ff0edf82d61a3d7c751f424e72d70bd89f1fa75fac9",
        ),
        (
            "lightY",
            "7fcb92a60b695eb9dd485bcac4d3a3aaecba52bd6d83a499d2931e12b89979ed",
        ),
        (
            "lightZ",
            "0eb2cff0aca8547612fd3102c914062c36d496fc5d1b70ac5d0845b3d274d5b4",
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
