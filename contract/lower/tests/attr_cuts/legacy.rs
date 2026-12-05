use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests, including the implied ListStyle row.
    let legacy = [
        (
            "list appearance=\"auto\"",
            "4172630f310c9873f074ab53da770e8ab1cc6309889742a380a2fcdf8c6a2ab0",
        ),
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "ffe87de952c1c8f0899870d2f7f37715d2d088fc40871128e55a2b032b2edd62",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "9398991c4391ca8c47050f59dd95d6be90100d26ede6f021311f70a0ec502000",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "6b46cc0fe19c8e2a6ac46ae401ee9ccca87a9d28e32366582a5b87fada2f0ab9",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "98394bd734651705854e5bb620c489579d23a438a977f9cf9ed9f62fc706b5f4",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "96cceb54118cec87712c773a6dc8d2703aca0fab2054a12dbe6e0a67ec3ab7e2",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "9294df794026c80f8e246f0de77c9d9bc60e77ec7fe1e3bf336797ad0019211c",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "8555465e7eade919b85c899ee8bffa9caa92eb60350463bb22aa29650313257b",
        ),
        (
            "video \"/clip.mp4\" allowsPictureInPicturePlayback=false",
            "67b14f37a59599b26c0d2b6c7c8757cec7122a36c4365434dfb24082efa50ecb",
        ),
        (
            "video \"/clip.mp4\" entersFullScreenWhenPlaybackBegins=false",
            "8040b2819304be8fbafb4c030287cb631957b97552edfd4dd5782cab2e6b59cc",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "c638b6225c4061c29a0f65c6a66964225fdf6e15abe06e3a82ed57e2d6e8400a",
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
            "list listStyle=\"inset-grouped\"",
            "appearance=\"auto\"",
            mapped,
        );
        refused(
            "button \"OK\" -exact-press-opacity-to=0.5",
            "`:active`",
            mapped,
        );
    }
}

#[test]
fn grouped_list_preserves_the_implied_list_style() {
    for (view, written) in [
        ("list appearance=\"auto\"", false),
        ("list appearance=\"auto\" listStyle=\"inset-grouped\"", true),
    ] {
        for mapped in [false, true] {
            let plan = lower(view, mapped).unwrap();
            let style = plan
                .nodes
                .iter()
                .flat_map(|node| node.bindings.iter())
                .map(|id| plan.binding(id))
                .find(|row| row.kind == BindingKind::Prop && row.id == PropId::ListStyle as u16)
                .unwrap();
            assert_eq!(style.written, written, "{view}");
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
            "video \"/clip.mp4\" allowsPictureInPicturePlayback=false",
            "video \"/clip.mp4\" disablepictureinpicture=true",
        ),
        (
            "video \"/clip.mp4\" entersFullScreenWhenPlaybackBegins=false",
            "video \"/clip.mp4\" playsinline=true",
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
            "ba70a3c54d1066796edf03b5abc849388e4910191226392c2376f93db5c46054",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "dde27f180617876585ab74276a69e90acded2a81a00fca59d86513c6e96954c6",
        ),
        (
            "feOrder",
            "c730345de2bb1b2661223f78f71409e0e4a5fd11cf2c257debb82f3616d45b95",
        ),
        (
            "textX",
            "d127948158ebbfa92d9b7a276637dd84fe01f40675a90c6b79eb6b26862c8363",
        ),
        (
            "textY",
            "217a2cd8eaa70b2539e97033e1949181be42a457d9c7ada17634f811fc2c899c",
        ),
        (
            "textDx",
            "bd54321d66dcbe876b465605c616d7520b1b6b49ba85d2a359b04109c40392bd",
        ),
        (
            "textDy",
            "0cfb290dc7b6c2d5fc2a520cba0d331645e39bc10afd4e087780ebcc9f92402d",
        ),
    ];
    let lights = [
        (
            "lightX",
            "143bccefb6546819c14f3b5f564137c0e617b8e971e06bd0ae3c42a671ddc960",
        ),
        (
            "lightY",
            "fd0de8ff453bcfd869ce719a91a06bab5b1fe246bee4e6c87cfa699240a6015d",
        ),
        (
            "lightZ",
            "d35fa4a0b74c54e43d352c9a1ca454e161eba7b6d935bff8eb4db792a9961a37",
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
