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
declaration!(Empty, &[], false);
declaration!(
    ScratchOnly,
    &[EffectStep {
        target: Some(("scratch", 1)),
        ..OUTPUT
    }],
    false
);
declaration!(DepthSteps, &[OUTPUT], true);
components! { looks: [Empty, ScratchOnly, DepthSteps], }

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
fn depth_reading_steps_are_accepted_at_registration() {
    let _ = Post::new().lit().effect::<DepthSteps>();
}
