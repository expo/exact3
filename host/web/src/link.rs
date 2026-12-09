//! What this artifact links beyond the core (CSS/kernel-grammar/markdown hooks).
//!
//! @ref LLP 1047 D3 (the generated entry links what the plan uses)
//! @ref LLP 1230 D5 (retire `exact-runner` vtables from `exact-web`)

use std::cell::Cell;

/// The capabilities an artifact links: one registration per capability.
#[derive(Clone, Copy)]
pub struct Linked {
    /// Markdown: a source, its `atoms` and its `atomFaces` (LLP 1045.000)
    /// as the batch's `markupPieces` JSON.
    pub markup: Option<fn(&str, &str, &str) -> String>,
    /// Motion: the spring engine a host holds instead of [`crate::motion::Still`].
    pub motion: Option<fn() -> Box<dyn crate::motion::Motion>>,
    /// The wide colour forms (LLP 1056 §8.2), registered at [`link`].
    pub wide_colors: Option<fn()>,
    /// `backgroundMaterial` (LLP 1053.000 D4): a material's CSS variables
    /// appended to a node's style, and the line to log, once, for a name
    /// the table lacks.
    pub materials: Option<Materials>,
    /// `backdrop-filter`'s grammar (LLP 1053.000 D1): linked at [`link`].
    pub backdrop: Option<fn()>,
    /// Drag timelines' grammar (LLP 1057.003): linked at [`link`].
    pub timelines: Option<fn()>,
    /// `text-transform`'s case mapping (LLP 1064 D5): linked at [`link`].
    pub text_transform: Option<fn()>,
    /// `filter`'s and `clip-path`'s grammars (LLP 1055.000 D10, D14):
    /// linked at [`link`].
    pub effects: Option<fn()>,
    /// CSS animations (LLP 1055 D5): their grammars, linked at [`link`],
    /// and the page's CSS for them.
    pub animations: Option<AnimationsLink>,
    /// `background-image`'s gradient grammar (LLP 1066): linked at [`link`].
    pub gradients: Option<fn()>,
    /// CSS grid's grammar, validation and serialization: linked at [`link`]
    /// when any grid row is bound.
    pub grid: Option<fn()>,
    /// Shadow grammars (LLP 1077 D3, D4), linked at [`link`].
    pub shadows: Option<fn()>,
    /// Corner shape grammar (LLP 1077 D1), linked at [`link`].
    pub corners: Option<fn()>,
    /// Rotation grammars (LLP 1077 D8), linked at [`link`].
    pub rotate: Option<fn()>,
    /// Text stroke grammar (LLP 1077 D7), linked at [`link`].
    pub text_stroke: Option<fn()>,
    /// Symbol palette grammar (LLP 1077 D10), linked at [`link`].
    pub symbol_palette: Option<fn()>,
    /// `env(viewport-segment-*)`'s grammar (LLP 1078 D3): linked at [`link`].
    pub segments: Option<fn()>,
    /// `data-*` words (LLP 1075.003 §3.3): a `dataset` row's pairs, each
    /// written as its own attribute.
    pub dataset: Option<DatasetPairs>,
}

/// A `dataset` row's `(word, value)` pairs.
pub type DatasetPairs = fn(&str) -> Vec<(String, String)>;

/// `backgroundMaterial`'s pair: a material's CSS variables appended to a
/// style, and the line to log, once, for a name the table lacks.
pub type Materials = (fn(&mut String, &str), fn(&str) -> Option<String>);

/// CSS animations on the page (LLP 1055 D5, D7): the grammars' link, a node's
/// `animation` list as CSS, and each entry's `@keyframes` rule by name and body.
#[derive(Clone, Copy)]
pub struct AnimationsLink {
    /// Link the grammars.
    pub grammars: fn(),
    /// A node's `animation` (or `-exact-exit-animation`) list as CSS.
    pub list: fn(&exact_motion::animation::Animations, bool) -> String,
    /// The name of the rule an entry plays.
    pub name: fn(&exact_motion::animation::Animation, bool) -> String,
    /// That rule's body.
    pub body: fn(&exact_motion::animation::Animation, bool) -> String,
}

impl Linked {
    /// The core alone.
    pub const CORE: Linked = Linked {
        markup: None,
        motion: None,
        wide_colors: None,
        materials: None,
        backdrop: None,
        timelines: None,
        text_transform: None,
        effects: None,
        animations: None,
        gradients: None,
        grid: None,
        shadows: None,
        corners: None,
        rotate: None,
        text_stroke: None,
        symbol_palette: None,
        segments: None,
        dataset: None,
    };
}

thread_local! {
    static LINKED: Cell<Linked> = const { Cell::new(Linked::CORE) };
}

/// Register what this artifact links: its entry does before every boot.
pub fn link(linked: Linked) {
    if let Some(link) = linked.wide_colors {
        link();
    }
    if let Some(link) = linked.backdrop {
        link();
    }
    if let Some(link) = linked.timelines {
        link();
    }
    if let Some(link) = linked.text_transform {
        link();
    }
    if let Some(link) = linked.effects {
        link();
    }
    if let Some(a) = linked.animations {
        (a.grammars)();
    }
    if let Some(link) = linked.gradients {
        link();
    }
    if let Some(link) = linked.grid {
        link();
    }
    if let Some(link) = linked.shadows {
        link();
    }
    if let Some(link) = linked.corners {
        link();
    }
    if let Some(link) = linked.rotate {
        link();
    }
    if let Some(link) = linked.text_stroke {
        link();
    }
    if let Some(link) = linked.symbol_palette {
        link();
    }
    if let Some(link) = linked.segments {
        link();
    }
    LINKED.with(|cell| cell.set(linked));
}

/// What this artifact links; the core alone until an entry registers.
pub fn linked() -> Linked {
    LINKED.with(Cell::get)
}

/// Refuse compiled-once component sites before a web host builds their views.
pub fn check_component_uses(plan: &exact_plan::Plan) -> Result<(), String> {
    let subject = if let Some(site) = plan.component_uses.first() {
        let name = plan.str(plan.component_def(site.def).name);
        format!(
            "compiled-once component `{name}` at component use 0 (sibling order {})",
            site.order
        )
    } else if let Some(def) = plan.component_defs.first() {
        format!("compiled-once component `{}`", plan.str(def.name))
    } else {
        return Ok(());
    };
    Err(format!(
        "the web runtime cannot run {subject}. Rebuild for web from Contract source."
    ))
}
