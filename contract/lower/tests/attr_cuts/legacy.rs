use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "359c55701a656c45cf38f7b680256202b5d1eda767532d069509e37e66424544",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "acdb764d1ea261ec0c16d1deacc8b5b1ef547ff08d06479622239fe3dc4d6139",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "1ae06c419949c84183a10f417be76295a9611c211c94fd61ca477a555cde5d21",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "919e2670650190506fe2fd739e934b3131bc1b34a222ae6f315e17eb2a79238e",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "b63369a30719e8d85d930a1f93b2d50b7ef33284fc3e6bc0dfd2f5f0c26fc897",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "e06ec5c490016be63c8954dda7bb10b0e36ede547968e660d06315678e396dfb",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "7dd38f9be3132d9a07f83a361bd8518fef785c21957628b698e781c2ee637c51",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "c05cfffa0a6b4822b18fa582d6b26aba148e0fc3c7eee9742650164cbe64b57f",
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
            "7ac31b002967f13190b59a03b969fe7bb73691738b01648f60a43a72fd743885",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "b61935069c21c99e1f09e5176b36f188be01f1ac4c531ef21b412eb7c961beb6",
        ),
        (
            "feOrder",
            "dd5bf7660f17122036b9e7055c206edce5dc89f60d1c81e7ea65b56cf1efdb78",
        ),
        (
            "textX",
            "7ac007ac3a34539e7ab989066dcea92968b206f60951429f23ca24a7738178ce",
        ),
        (
            "textY",
            "446d3fc60d2f17509d2944fff50230332ec1c8c42fdf34b76548cb7bf9a92a61",
        ),
        (
            "textDx",
            "5c39d13ea1fe45e0620cc65cf8b179c25cc4bff29db8716d72e2945e5602a809",
        ),
        (
            "textDy",
            "ffec235b72ad23089cbe7a37e228ea0b925a9fa5bc0f9d6227b4e5e719bc26fe",
        ),
    ];
    let lights = [
        (
            "lightX",
            "4b3c82c0430ddba6bb1fd2f36c9f80088903ddf774a3f85ef2f6df2f07c2334f",
        ),
        (
            "lightY",
            "91a9214d8a93b7efa7b81b18a3864a5ea22fe804ee7395833ccde92ce86c9e09",
        ),
        (
            "lightZ",
            "9c480201781e882bd59ff1ec0d6c2da1d2d039f5260484952dff2b9c13a189cb",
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
