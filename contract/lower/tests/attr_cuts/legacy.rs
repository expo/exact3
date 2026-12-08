use super::{compile, digest, lower, refused, sha, svg};
use exact_kernel::PropId;
use exact_plan::BindingKind;

#[test]
fn incompatible_replacements_keep_the_legacy_plan() {
    // These are the legacy digests for spellings whose semantics remain distinct.
    let legacy = [
        (
            "image \"/icon.png\" -exact-tint-color=\"red\"",
            "c35fcd06a7ed55a431e4723031bdc61a6556504e45e70597d217ef15b51c08ed",
        ),
        (
            "image \"/icon.png\" accent-color=\"red\"",
            "801aabd11e78ec04c2851bd89dd2862a24a80a3611fbb311cfc2ebadff52d308",
        ),
        (
            "image \"/icon.png\" accent-color=\"auto\"",
            "8365f30eb97d56e31db5e513a099b7a9a62d55bd3ef676a91d2988dc315c7b1b",
        ),
        (
            "image \"symbol:add\" -exact-tint-color=\"red\"",
            "df94075365e00d29b9e40b1ae05f1bdb248d490f5c12a07a47d77de05657de4f",
        ),
        (
            "button \"OK\" -exact-tint-color=\"red\"",
            "7f4a743d6fbf5246d53d6aaa1216f7fcd586040f7ba912f0189ce455e188a60f",
        ),
        (
            "svg width=32 height=32 -exact-tint-color=\"red\"",
            "5bca89f592b1f195a0c986dddae422a52ba847bac9dfc2b2e13cf36ecc57e443",
        ),
        (
            "button \"OK\" appearance=\"none\" -exact-press-opacity=0.5",
            "a3be08455f4ba558963633b481bb0746d315f847b477ba6fa7604aa3bb6a6774",
        ),
        (
            "video \"/clip.mp4\" preventsDisplaySleepDuringVideoPlayback=true",
            "89d45cc85d12971857ff3e3da5c8154a77e52dc2c94b88049092bc3e376add93",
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
            "0da23dccecea17ecad1267a5cddd40992a79ba771da99c0d2b0a9dd9aadd2988",
        );
    }
}

#[test]
fn svg_names_keep_their_legacy_rows_elsewhere() {
    let text = [
        (
            "feRadius",
            "eac4a9be307d4f3e01ce7c637bca20bbd3410c5adeda3a9248522217fce31393",
        ),
        (
            "feOrder",
            "7f87271c886b74ed4e843daa13173f3b15aee3e0a60c2f4b6660a0f2550edcdc",
        ),
        (
            "textX",
            "91e06cec1f825384d8e664665d33200000a7b5cd7033e94b201ccaf1275b3b9a",
        ),
        (
            "textY",
            "36f3e4860129d48ff9b9c111fa0202182a8c8353802377d7fdc4f1a961641069",
        ),
        (
            "textDx",
            "157abfe15f9b7c1206a166a1c68e72a39b20a4bc270317dba63a0fe1a0cf2a65",
        ),
        (
            "textDy",
            "7c3b71d0cde7e4af91be30035cbc382f38c4b12b84706f0720245b01242c0be1",
        ),
    ];
    let lights = [
        (
            "lightX",
            "b22dcc9ab7272a02f27fdc6c88d6666c79fdbf17b2f7b7d1356488b7d10711b9",
        ),
        (
            "lightY",
            "899621be9d4695878a8bc6f09a7ad56df58a5c785489f4fb4d25d78011996b6f",
        ),
        (
            "lightZ",
            "edc0a1182f9392d78cb4fb368c51f2f06aaf61d6d231a1edae6eba053b5f0e32",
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
