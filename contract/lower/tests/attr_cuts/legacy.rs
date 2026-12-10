use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "4b988110b01886e47a627a3b525aeacf958b036f59a84b6af5b7cd1ca9577175",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "42d56cd19c5f1a901233d053d5f3da823c7e514c5eb14168532afef0be19dc3e",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "1f3cb8c96559063769822b3da91d42c3128d36bafb5729ed57fe38443dc9f542",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "2e2f56d4a44c11b0b2fe7789d4f5d0231d2e045c47b89d859e5dabfd4bd7ef7b",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "507212fcd8f95516bb539f5af575db83c544666fae9c86fef09263c4f7a89af3",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "2b3fb4d46eef5815731682766c86399fbcf0f86d19262d199e641df17b919f54",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "bfad2acf0a84aea4e1b3264c00f37c2dc8f08dd8f4001c64cdf1344ac5767b02",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "b97e7750b18e56c32b010792e4f8a92e2a0eee8a79f79052a4bdc8615aed738c",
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
            "0400d4a076689de4e9a7d6066f33dc45f4d18937b4d5a59c77d586c3600ce276",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "9d8a2ccdfee679f8415c818780405f5ac2068fd9c074eca4a9543592b528da17",
        ),
        (
            "feOrder",
            "29b4fe84490e76abe3d9c79ff8bc8ddb49c3853bd34a2c5e7033245cbe5e71ce",
        ),
        (
            "textX",
            "96f6622970ea33bf8482a29138ba500d9b3381241018042191d4281daf6a7858",
        ),
        (
            "textY",
            "505a1f6196e901fa6e82781f4946224d6210878f9bc515c22b70c8bff68e7bdd",
        ),
        (
            "textDx",
            "cd164e42f8139a264c4d461c65a8aace9296839fa60b464e00c5714941db6abb",
        ),
        (
            "textDy",
            "8fe088a045500f613b4e9a8f0cf107417f48f8b7cdce32eae3a0dcad2000d502",
        ),
    ];
    let lights = [
        (
            "lightX",
            "6157e206243eccb4cdcdf463de39c8ea46aa5cd90e876c8c97bb27fb4714f66e",
        ),
        (
            "lightY",
            "636cebbd7b71fccce03233c683d40fdc3aa4ceef44bda0557514c82337ace940",
        ),
        (
            "lightZ",
            "73e8b41af89e36f160e40ed1420182dd79fe55869a41b01d5afa60f2129bbf93",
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
