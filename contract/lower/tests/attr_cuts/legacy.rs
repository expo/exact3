use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "521edc6934e2cd7d87639a526ae604be594d8da8f04142cb543e75bcc492bbfd",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "52851a5197441a1a084b1da98b93ce899dc3b8011daf5a86838a160e74fb84cb",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "fa2ccb7b87b4b9c7c17f12e0cd46fb9b4127f1d1abeaad45975275b06f5c5850",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "de6d89faf3208686cd1666eb0e9eb7d79293de39319679635c1cd195fcc5f32f",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "850795ac165351b9573392da1c9a733fe17f38ef0fb8ab8b1f163a721428e758",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "50bf1a78cdb413fbeb499d263af9f46c22a0ee70309f29f426f0ec80bac301a4",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "48780d9cee79c3df1a4456fdeda516d868f254c7923350bab5f4bb8f660ad40d",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "c4be62289562ad5b8311686577b3d7b1bc3a8a47f561daadf40f27a6c574b3df",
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
            "fe9b4ed1189bdf68cda933b6340f0c8eb2a5b36a91746109b4b09bf090f86a29",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "7ec290be38c1c41984940361bd48dba404989837eb876cf0b8ea9b402feea5a4",
        ),
        (
            "feOrder",
            "daf12fcc3291d6759b42f271c03b3ea1b414b7ddf1d1673d29e337770d4d9cde",
        ),
        (
            "textX",
            "a106df0b8fa2470425181bfa1b374153a927e5f70253666bfb1cd89ccc93b8ca",
        ),
        (
            "textY",
            "cb8dfaf67f699f0d9458147c5774c7495065b579f7fd64f427ebc52ce8c36e9f",
        ),
        (
            "textDx",
            "0575a59002562bbfe911b9634c5d5f24ef9d373830c6c199b0a8a0efe5307532",
        ),
        (
            "textDy",
            "2b22e3dafeab64e5e5abc45f18afd0d5cdd397f2cd8faa8cc2eed73c85e567c7",
        ),
    ];
    let lights = [
        (
            "lightX",
            "ce4c4dd9e9c87b4fa160bf015bfded9cacee439a4da5ef308d3f938ca8b00439",
        ),
        (
            "lightY",
            "ad7fadca070971dc2dc8d276dec260156845353ef5a2415a6ac48eaf84627d9d",
        ),
        (
            "lightZ",
            "9efe648dae83bd52e323a0e8a67ed920639b1687754277027fb06993c3a98730",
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
