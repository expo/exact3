use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests, including the implied ListStyle row.
    let legacy = [
        (
            "list appearance=\"auto\"",
            "3e1d76ebb401b744fca987a11c53f25b15c087262876041f28ca725889c44a10",
        ),
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "ab1dc6e04400064c47b6e4518939572176dd9edaa38ac03bd0782477921cbf64",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "55531d7ad44abf7af01d31641b29f87244c591a51aaad95f5cc9030994fcb7cc",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "91f5502a53b4264f113bdf830355372390b2e9fb4e7706ff447f70a7894947b4",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "fa0dd289f1b79a2cf6b05d73f11922b0a19a6979b855cb11c3557fe1df05d07b",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "8c1f4c2b5f5b528f930dc9f592eb60fc2b6e120ce9ad5ecc322fa63ba2129a46",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "5af4b9a89d994da53300720a5315ef1eaf60ce7d84696830d25981070f26cf7d",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "3ab480da4fc857db87f286cc0d03639fde2a3a9833d91b78408a94d2694c3b15",
        ),
        (
            "video \"/clip.mp4\" allowsPictureInPicturePlayback=false",
            "04e58d08190caf51166bff1a6cba6945038696e72761a7f9e0f1dc84722a9f5d",
        ),
        (
            "video \"/clip.mp4\" entersFullScreenWhenPlaybackBegins=false",
            "ee44754458b31e2a38788481b92b220704b7445e1551e8d72ceb2f77f8955ad3",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "31ab34693fbf972656c52723c87a59bbf7853abd28290d35d29ba19a656ffa22",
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
            "648cab0fba48ad1c5d29a63e9985e8161b5e950e1ab7fe93c3986fe437ebea71",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "6b1d012a76e125815d54bf7cbc68de72dc8928d2052914ae0e4b15077ae0b825",
        ),
        (
            "feOrder",
            "77e72664f22f86443ec694da6752bc78291f769926afec7420258424d473e1b0",
        ),
        (
            "textX",
            "2277fa0b6b0c56ed70a64814087cd3fdab5cdff2a903b1abb60a6421d0127fe2",
        ),
        (
            "textY",
            "e74b6b2cf89e4f22f2618820c7bf5aae8e8cf3624ed0cc3bdb6e0a3fd0712a42",
        ),
        (
            "textDx",
            "d535a35528222bbb12603f52e2940b583347f0e9dc6cc3179862f27a4a9c3b44",
        ),
        (
            "textDy",
            "f94ff38a7a8337fc210e966a714170eac896e3814e0e7b6382c3033c915f680c",
        ),
    ];
    let lights = [
        (
            "lightX",
            "f0364685c486f175301daf601097da19303c2049bc6457377b1d55467c275571",
        ),
        (
            "lightY",
            "a1e252d7f89f9eb20be4e9bf91e2c97bd3d705062467c9d84e588849aac811c7",
        ),
        (
            "lightZ",
            "6a54845b65e165fb1588bbdd9bcbeeaa4f3451e1e99064ea65db3b949fd8427e",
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
