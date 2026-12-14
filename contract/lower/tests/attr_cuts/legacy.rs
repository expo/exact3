use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "768ed9c7879704ccaf1c4cd95023635afaf0cb6f87884b7bd9047ff1a39d9d6f",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "b474c5312b422a1add42e1083fc4c5c74d2f823658acf31505332d9ac5ff34d2",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "f9d1598f5fe0da0c2e5b5350ebbc2c93156b476c8473ddcbeeb3375798ca3038",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "02dc2b4193aa86db7bf1897c0c96ef8b713454e551e81388dcdaf55f4dfdf61b",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "d7899f6e9aa26b8c08be13e5ca8a328d002e9650e09dfdd1727e42b5f2e98d3e",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "97423d13aaa2f9767f70b7847eb42ad9eb90afaa8279dd70a28b80bfb708de01",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "d38f7e7e69be0f5b6d4ceb024edfff47c3417b87734e94a3089ca0bf000395b8",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "c66333d14ff8b0a6022194b5609e73c56ecf6b69b7137170cfecfbf9d8c60142",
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
            "b07f89e5f3340fb7883b6aa7676bade9f0bc94d68311d976e03be43179badb5f",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "0a754806b8d910402c7f975ba4098e5eca93f3e705b5db0cb808e49d66f3c616",
        ),
        (
            "feOrder",
            "543fa84f38c061c66b5ae75ff4c9055797a0484f0548b18762203b54e20aa616",
        ),
        (
            "textX",
            "c2fc1f181c7765cac92891a718a1277a21d122c7b8d470692e3b2ee89939dd49",
        ),
        (
            "textY",
            "3d597d2928760abf100cc73a1f20aa47d4b38704d8c7eec928143d0536fba8ef",
        ),
        (
            "textDx",
            "d8db7bc79d00d9938d41abd3a20105aaed5a97b236ff138e95d6b73517ae3bab",
        ),
        (
            "textDy",
            "216efb6d9fa812a04b923a4b551a29868c7a727bfe22bec6058cd318ea9f26fc",
        ),
    ];
    let lights = [
        (
            "lightX",
            "b10097cfa295391cd0ee00d37d060a3b006e26521ed1cbf464b27d0283e5c170",
        ),
        (
            "lightY",
            "37f59ee8b17e632b49d5ecdf4c7dbc24c9d66f534d93e90f7f96cc3d74280488",
        ),
        (
            "lightZ",
            "d405dae069bb08c01b6eb049c5717ed44be7f2cc2c423c5cc9f2752ecd3bc88c",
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
