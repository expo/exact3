use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel_style::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "edea4fd9f0094fb8d5781bbc509447bd526153959ac17c58faa9a0a1635f5d9a",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "be94f8282d07776a717342c1c0ac78bfcfa059f367d3b6c3520e649a313e417d",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "49b83554cfb9e864ea93aa4270a6e2e6cefd8e6474de323180cc968f782cbd62",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "eaa19933a19c92f834654620f5456cbaf46b9bc20f52dbd2dd09960aa974bea9",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "c4e2cfbfd5af927257652e01201b31c1ccfe13b6171ad0bad6046f0910c96799",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "f395f3d0c364bcd6bc10bb9bb39996da5cc76e06ed47229c1a3a27d2926c11bc",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "a84ae14e0274f40c46944156d4b76d5cef42f2fb5b2ea215fd11a99312270e82",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "628a82ffd1d0494fffd548b9b555d82796ed830b14756110bb0f028466c9c2b2",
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
            "3d8b07791e8278558c796c52286e8e102bde9a7fd14a976326a0abbd3eb82e31",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "5dd6fb66b8b392ee783f42829ffb1cc094d0bced4be85936e6a9fc6c27317be0",
        ),
        (
            "feOrder",
            "f16699577781d4560025a3aa10644c341c4198425aaf7669cd45848d0e457d60",
        ),
        (
            "textX",
            "78eb8da7b35fddf4943aed31b116893d68a7242ddf84d25fffddf1105d861e94",
        ),
        (
            "textY",
            "36d182334a8995b93a189218e90fed03b5c4c57bba9fc4192414b6a3838a852e",
        ),
        (
            "textDx",
            "51c206525235646f8ab71c3e93e5f59ec8ea4ba3b12b4862ed465a162e237ccc",
        ),
        (
            "textDy",
            "1522f5c9f631a09a2e423b1c2e320b5052460ce64ea94381bc5f9e8c453352c5",
        ),
    ];
    let lights = [
        (
            "lightX",
            "515e5e246c64f59c9ed74d0dd2e7541ea0a2b5f636e21782510808e0b3a27ae4",
        ),
        (
            "lightY",
            "c5b1931792e1ee0787f06ade3f5d2c5b51c9f32da83a703e9a8e5a3c2efa8928",
        ),
        (
            "lightZ",
            "b6e04bc517aa86de2e01b7033f547ee1441e5806f6e118eb5ee04dc2b421544d",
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
