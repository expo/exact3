use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "3c83a185c32d5502a8663173f1be11c5ad5c9d3eb759fbb44ee9af27b46ab534",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "c67b825984a399742ef00ad300f6559f8c99aaeebe3b1b7165e73461ed746cbd",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "14c8621be2f53eeb076b2fa163f091b61250f6cc2570a066993d869cd604c477",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "5bbedc5ff21973390d9ea6c86f800efcb19b860ae2fe9049e025bc7101c4cbc8",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "adf78a88eadbca488b1769e22f87733da3857dcb9924e6470afefb60b3329026",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "aa2c91103b494cdf6e452b8e35a2fb85cee26723fd96d16e542fb1946c1420cf",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "f31fc0b84781555408959607ef71b7ab134dd7c69be44746a8eca325959b76a8",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "f6eea90c24fab6ff7ef22b2372511b27a17e6c9b98f576358fc23de81aa3fe97",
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
            "1353c90c9da5b61169a1379cc868c2e67b3687baf2fae048723f1f82ec150a59",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "1b13f2d5f4be605f0b50480d77f48962480c9eff9e1b0eab1f58da4aca94f45a",
        ),
        (
            "feOrder",
            "ef62299fcd7383603cd392dde6800092ec9bc94349e825de9df69b841c1d77f9",
        ),
        (
            "textX",
            "a64191f95a180321663b28f19a12c7630cc5b0a880a00459ce61fa80b43d57d8",
        ),
        (
            "textY",
            "c91fb797bb6c6fd025b534e5ef6f4b460d9b8e9a57bb701ec79c6cf1eb34376b",
        ),
        (
            "textDx",
            "79c6a8eb90afcf1d8ccf95b7cc3126c766c1d69fff69b4804129ba573b764868",
        ),
        (
            "textDy",
            "6e4a3b6f88d172e6cf3e038b6e465592a3a6163fa16e989f4efe3ca041b700cb",
        ),
    ];
    let lights = [
        (
            "lightX",
            "80034cbb77c6babc428b4205c281f6bfcae36528f614a780141c3125f046e083",
        ),
        (
            "lightY",
            "668cf8c0612ccc77045c976fe025bdc293e80f4f724dae967ddb3580bb69f700",
        ),
        (
            "lightZ",
            "91c216d7e47cadaf9398952f5a043e880ed71a4de842400b6106e09caed70edc",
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
