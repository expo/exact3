use exact_game_core::{components, Data};
use exact_game_post::{Effect, EffectStep, EffectSteps, Parameters, Post, SnippetField};
use exact_game_render_core::Blend;

macro_rules! declaration {
    ($effect:ident, $steps:expr, $depth:expr) => {
        #[derive(Clone, Copy, PartialEq, Debug, Data)]
        struct $effect;
        impl Effect for $effect {
            const NAME: &'static str = stringify!($effect);
            const DEPTH: bool = $depth;
            const STEPS: Option<&'static EffectSteps> = Some(&EffectSteps {
                vertex: "vertex",
                single: "single",
                steps: $steps,
            });
            const FIELDS: &'static [SnippetField] = &[];
            const WGSL: &'static str = "";
            fn parameters(&self, _: &mut Parameters) {}
        }
    };
}
const OUTPUT: EffectStep = EffectStep {
    fragment: "finish",
    reads: [&["post.scene"], &["post.a"], &["post.b"]],
    level: 1,
    target: None,
    filtered: false,
    blend: Blend::Opaque,
};
const DEPTH_OUTPUT: EffectStep = EffectStep {
    fragment: "finish_depth",
    reads: [
        &["post.scene", "post.depth"],
        &["post.a", "post.depth"],
        &["post.b", "post.depth"],
    ],
    level: 1,
    target: None,
    filtered: false,
    blend: Blend::Opaque,
};
declaration!(Empty, &[], false);
declaration!(
    ScratchOnly,
    &[EffectStep {
        target: Some(("scratch", 1)),
        ..OUTPUT
    }],
    false
);
declaration!(DepthFlagMissingRead, &[OUTPUT], true);
declaration!(DepthReadMissingFlag, &[DEPTH_OUTPUT], false);
declaration!(
    DepthFilteredStep,
    &[EffectStep {
        filtered: true,
        ..DEPTH_OUTPUT
    }],
    true
);
declaration!(
    TooManyReads,
    &[EffectStep {
        reads: [
            &["post.scene", "post.depth", "a", "b", "c"],
            &["post.a", "post.depth", "a", "b", "c"],
            &["post.b", "post.depth", "a", "b", "c"],
        ],
        ..DEPTH_OUTPUT
    }],
    true
);
declaration!(ValidDepthSteps, &[DEPTH_OUTPUT], true);

components! {
    looks: [
        Empty,
        ScratchOnly,
        DepthFlagMissingRead,
        DepthReadMissingFlag,
        DepthFilteredStep,
        TooManyReads,
        ValidDepthSteps,
    ],
}

fn refused<E: Effect>(fix: &str) {
    let reason = std::panic::catch_unwind(|| Post::new().effect::<E>())
        .err()
        .expect("registration accepted a broken declaration");
    let message = reason.downcast_ref::<String>().unwrap();
    assert!(
        message.contains(E::NAME) && message.contains(fix),
        "{message}"
    );
}

#[test]
fn empty_declaration_is_refused_at_registration() {
    refused::<Empty>("chain output");
}

#[test]
fn scratch_only_declaration_is_refused_at_registration() {
    refused::<ScratchOnly>("chain output");
}

#[test]
fn depth_steps_without_depth_read_are_refused_at_registration() {
    refused::<DepthFlagMissingRead>("post.depth");
}

#[test]
fn depth_read_without_depth_flag_is_refused_at_registration() {
    refused::<DepthReadMissingFlag>("DEPTH = true");
}

#[test]
fn filtered_depth_step_is_refused_for_vulkan_safety() {
    refused::<DepthFilteredStep>("filtered: false");
}

#[test]
fn step_exceeding_max_reads_is_refused_at_registration() {
    refused::<TooManyReads>("at most 4 textures");
}

#[test]
fn valid_depth_steps_declaration_is_accepted() {
    let _ = Post::new().effect::<ValidDepthSteps>();
}
