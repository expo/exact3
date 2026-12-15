use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "b34a1e510615fee91075788888b61b87490c9a4ce33f3a910ec1c84335c338a6",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "93522276968ac711935ae514644534de7599b4676effa06ec24ae20c735e469b",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "2dfa7766be97b012f36ac84c7e7cb42e17dd99bf127f57657488a510f74c3c59",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "9923eba4ef8eb93768b79429151afeb15e6947a5e41209b112344c88a5a5fd7d",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "f155a28b2b0550f08da35e7b4852e7a604fb995c026e4ee10ead767b6862d473",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "a9c481f341f266066171a3bbf65062e8d45e273dea577008bb73353c7778b36f",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "a4c82f35677dd47a8a01353331a7f5f338685a37fcdd10b093812bbaa31b7df0",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "cfbbb25d6d9024ee05637f730c4c133a63515b8d8cc65b4bb8496147cde0aec3",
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
            "bfd0f991646269dc46665ad7a7122b9c7c2248e86a08b3986f1afe65b6474ca1",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "c23b7ee5cc62a70efef7ca71edb3697fae02569e642c44815381dfb8ccb8b295",
        ),
        (
            "feOrder",
            "a2ee46d1dfd0ac7653c8af02a330db02bfa13643550d7dc2508c29296ffdea8a",
        ),
        (
            "textX",
            "e2d0e6f8af296239b1fd644280bdf90ae1fa19dd5ba42b6004ded687acecb180",
        ),
        (
            "textY",
            "9366ff16f1545b60a5f99fbf5fcf205b83ed97c7e720cc7f826aff76a6a9e77c",
        ),
        (
            "textDx",
            "c325a49abc0227a0f65c258b97ebcdb42914e9213925262b447b50783b9e84ea",
        ),
        (
            "textDy",
            "b68bf255a717b275a066ebe46786a4ca7820c76621359af5098f2fbd524c2fd0",
        ),
    ];
    let lights = [
        (
            "lightX",
            "917003de3c59f416d95c5dffa57ec18e8f16d0159c241370dd3bb2b451516411",
        ),
        (
            "lightY",
            "db5e1f915cabd03664e2d26bd387b1c9bd9b9c8e086a38ae1c6cce11f902e2fd",
        ),
        (
            "lightZ",
            "259df4955ff9b3efdd674a6e6b306723f70f5ab2d54b4e47963faf8049a10c0a",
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
