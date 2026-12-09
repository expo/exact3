use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "5f6bb1395c9dcec88a0a1bc5e862395c12e3af4be1c859bcee231e9138c5e47b",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "d89ad9414e55c3bad748a517925dbe004939c580a552c5e1204a80640c730325",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "1013fcd52543f95f7b892ac5f39b6ca48e88bb2b9cb9dfbbbecc647918e000f3",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "089dd7759bb17ad547dbe8ccc25f4ccbb782d898665aae540b420f3c134e461d",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "9cd04806a09f56257f4b84696bb7a39450bc2efc86041f3ae42c6a713f036702",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "03dd0803961298dab1e43665f7c6b096a1420b73b81b140aebbe397366e63553",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "92fd7ea02889859912bdc2ddad9dc50ef55be78da6dd1fa8620b80e510cab28f",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "ad26bb489e24a23770817e0df0553c50b070db096f67b75e3e5e96baedaa22f9",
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
            "eaaf8618873e294162cbcd63633639b6eada8babf879e1078c9c505e3de94b01",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "2878c687469428562541d6dae6a2fabdba572b7cc2fa6c442d1ceee59b5e2a09",
        ),
        (
            "feOrder",
            "3aa38a4d198a2ad545ea342dbb3163b2d2b85c8cf567788003332384c4e67535",
        ),
        (
            "textX",
            "6016d5b50e7a6c098914570d9cd1ae91e60728dcdd857420a48042e4344a9fef",
        ),
        (
            "textY",
            "7d4ccfd0ba300356edd90962338768b10fc04557bef5bf12a32c8f25488eea5f",
        ),
        (
            "textDx",
            "ab19656e303e37ff96bd4a28a25b7df91d50e44cde28dce0888ba1370340e213",
        ),
        (
            "textDy",
            "308ff15ef187322d46f71b57c398f7a0f9cd03a6c90fe8287b6ae106203510d0",
        ),
    ];
    let lights = [
        (
            "lightX",
            "7b8529a09b4f38b3bfefb804012f6217e39818b74cc4b7b4fda9a15a5f40b24e",
        ),
        (
            "lightY",
            "fbe737508859021065ee0754ac3a9d9d9c7047f1b5f6b22498b8428ac9ec1fe5",
        ),
        (
            "lightZ",
            "2f8dc9b4751adf5929a6d36a0bb2b0afecb570ad2f9df589efb9710226e1d16a",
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
