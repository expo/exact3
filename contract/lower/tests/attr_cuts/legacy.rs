use super::{compile, digest, lower, refused, sha, svg};
use exact_plan::BindingKind;
use exact_scene_schema::PropId;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests, including the implied ListStyle row.
    let legacy = [
        (
            "list appearance=\"auto\"",
            "f60b7c3c62477248e2e7df50d040aa8c667f53ad4e8dab4a3fce7d59b01153bc",
        ),
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "23a8923319c3ca425ec9f42a9696f6482c002cbac543d98f739968e64b5cc72f",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "f1b2b3310745445d5174252eda237dca0c3b55ebfe3838b75feca8b5f6a9b170",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "4fff9af8f426975e8007e08266ae2cc59275083dc09b01b3581dd5e640ab3da7",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "7f72333b2d3fb8285e876c5d519168c1cd683c2589037e27d111bc145097b416",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "acdf4bfd39591e6b2b2f649da9036772120a9cdd3a57c2fb9b2a32d4b6a06bd8",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "32cfce9e60c7564aa9568953f1d328f4b846dacfd288732e6186534f32e0897f",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "74552f2ee5dfad948b56599acdda8bbdc14ae14695bc4279a26709d906bc8ad8",
        ),
        (
            "video \"/clip.mp4\" allowsPictureInPicturePlayback=false",
            "27ba054713f0b05e15f1be46f7397f2dee8ebda9091b4fd8bdceac7e29ff9505",
        ),
        (
            "video \"/clip.mp4\" entersFullScreenWhenPlaybackBegins=false",
            "621203c274e80ae1d8ac8ce70e0c3058a4b2f04944d09c08ffb2bda13c7f5252",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "9b6523db6b54deb87015c98ddcd016ac1b34813d800b26e10e8f617fb59358d0",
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
            "d559f6c7d14d221796e8bd53625d0e76544d2ec17c6a530aa4ce31475465592a",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "991c5197fb494cefbde8ca943d075f4742288103cdd071731c2d89a32aeaccdb",
        ),
        (
            "feOrder",
            "044224c1d2d32bf8f8d00d5e676ccc6b14d328e8f29767eb647a164a6d2069a1",
        ),
        (
            "textX",
            "960c33976afc10ca55f29993ffdbeb8f4baf1a929bb810f785f89fa0bb0289c0",
        ),
        (
            "textY",
            "eb207593ca52dbc799c161a5e43235176bbb1520f50a39685369dbfeabcd4fc3",
        ),
        (
            "textDx",
            "b48aab818a7899fe4205ae5ad8644439ba8d2bb48e47b29c88daf6d567b97299",
        ),
        (
            "textDy",
            "07be354bc7b4bd6776b8b0ec26e0501d877990fadd4e014e6c9a2ec1a1a37a31",
        ),
    ];
    let lights = [
        (
            "lightX",
            "207072583a953ae3bb9a9dbbfd3c849518302ba1f6f9e6f37956863a86c8cedb",
        ),
        (
            "lightY",
            "b252e30b55f1132487730c66ecd030fce6d2a6b40c0440611449c3ad0402bda7",
        ),
        (
            "lightZ",
            "39852a0cb6ce9496468ae07898a6ea141b013e408e9d5880a0d0ec69350f3fd8",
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
