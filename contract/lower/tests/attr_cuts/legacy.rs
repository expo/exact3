use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "92aa4833a34017191ef6ec71de4af6a536bfa672387c307664b0a9976a99ef4c",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "2ac0b0e4cf2b74d1934c6175f25a0118096a6b92d9c01d175d648b3b3a2c7c37",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "e12158fe6cf3efee84f0b2d91341f4272be852f00aa330af2f12471721bb489c",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "629f4fbcf5560ff4b9c070a8907893ee3657082e10d0f476881b0b35ef2c85a4",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "1da8f031200bfc402e8305bf1c766ef7bae3836525ac1a822685492904f9e463",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "7e176f45b6d27d4030427e5a6fd6eab9eeab68ea08e8968c6372b617c0353c99",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "f508388eaef8699ccd929e41fbb180e6602568f3a1061ec77c35a65d04048b38",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "2de12e9ad14531c43258dc7b01a78a2af4d2ef3c356ec307dd00166f97dc6c4f",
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
            "d974fba2572cad2191bea48df0cc21f8e81f82d79570035cbd0c8c7ab0a02d55",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "bc111e1259d049a6bf30fefbed9e5a0be08040b6996bc69d320bdbbfe15c05b0",
        ),
        (
            "feOrder",
            "d12eee9989dcb498b0d830cf95079fb26a04edfa876e425e4927b64b1d0c1b44",
        ),
        (
            "textX",
            "2d0c01cfc0b2c146474f4fdc0c2df6588ffc8cdf0dc5d85f15d94325ccb5d614",
        ),
        (
            "textY",
            "0e451668267194260dfbf08905f9c43eb58cbabe70a085cdcb19af377e4ed24c",
        ),
        (
            "textDx",
            "fa017b80145af271ffe567e276244febcd313e649e32bba9d6399ab8c0f61eba",
        ),
        (
            "textDy",
            "d78df4449149ab39ba4119b2e74f0ebbbcdf2675e0a3f32f751834f5b506d12f",
        ),
    ];
    let lights = [
        (
            "lightX",
            "822a2f4cb820a69ad5471313b01a7ef0fefeee6b5e1a4f55a9dd83f57e8dac0e",
        ),
        (
            "lightY",
            "cc3e756df4d3fb5cf9faf3ea858793a24f3b739007f342f85e04883c2c0336ea",
        ),
        (
            "lightZ",
            "e8068ffe4c181f8978a86205be3e124fde6ae886b4c29b7e214378a4202ae13f",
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
