//! What this artifact links beyond the core (LLP 1047 D3, D6; LLP 1210.004 D4).

use exact_engine_api::host_seams::bridge::KeyframesTable;
use exact_engine_api::host_seams::uses::{Capability, Uses};
use exact_engine_api::host_seams::{DataError, FormatLink, Picked, Routing};
use exact_plan::{Plan, Value};
use std::cell::Cell;

/// Error returned when a plan uses capabilities not linked into this artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// A plan used capabilities beyond what [`link`] registered.
    Unlinked(String),
}

/// Answer entry for GPU canvas surface records.
pub type SurfaceAnswer = fn(
    &Plan,
    &exact_scene_schema::dom::SortedMap<String, String>,
    usize,
) -> Result<Value, DataError>;

/// Router factory entry for plans declaring routes.
pub type RouterLink = fn(&Plan) -> Result<Option<Box<dyn Routing>>, String>;

/// The capabilities an artifact links: one registration per capability.
#[derive(Clone, Copy)]
pub struct Linked {
    /// Markdown: a source, its `atoms` and its `atomFaces` as `markupPieces` JSON.
    pub markup: Option<fn(&str, &str, &str) -> String>,
    /// Motion: the spring engine a host holds instead of [`crate::motion::Still`].
    pub motion: Option<fn() -> Box<dyn crate::motion::Motion>>,
    /// Lists the host windows (LLP 1047.000 section 9).
    pub collections: bool,
    /// Drags: the host's hooks for them.
    pub drag: bool,
    /// GPU canvas surfaces: the answer for a surface's record.
    pub surface_answer: Option<SurfaceAnswer>,
    /// Canvas 2D (LLP 1056), linked with surfaces.
    pub canvas: bool,
    /// The router (LLP 1038): routing for a plan with routes.
    pub router: Option<RouterLink>,
    /// `formatDate` and `formatNumber` (LLP 1054.000.003 D8).
    pub format: FormatLink,
    /// Inspection (LLP 1012): the agent API's reads.
    pub inspection: bool,
    /// Wide colour forms (LLP 1056 section 8.2).
    pub wide_colors: Option<fn()>,
    /// `backgroundMaterial` (LLP 1053.000 D4).
    pub materials: Option<Materials>,
    /// `backdrop-filter`'s grammar (LLP 1053.000 D1).
    pub backdrop: Option<fn()>,
    /// `openAuthSession` (LLP 1069.006).
    pub auth: bool,
    /// `share(...)` (LLP 1069.003).
    pub share: bool,
    /// `saveFile` and the file pickers (LLP 1069.010).
    pub documents: bool,
    /// `input type="file"` and `showPicker` (LLP 1069.002).
    pub picker: Option<PickedPayload>,
    /// Drag timelines' grammar (LLP 1057.003).
    pub timelines: Option<fn()>,
    /// `text-transform`'s case mapping (LLP 1064 D5).
    pub text_transform: Option<fn()>,
    /// `filter`'s and `clip-path`'s grammars (LLP 1055.000 D10, D14).
    pub effects: Option<fn()>,
    /// CSS animations (LLP 1055 D5).
    pub animations: Option<AnimationsLink>,
    /// `background-image`'s gradient grammar (LLP 1066).
    pub gradients: Option<fn()>,
    /// CSS grid's grammar, validation and serialization.
    pub grid: Option<fn()>,
    /// Shadow grammars (LLP 1077 D3, D4).
    pub shadows: Option<fn()>,
    /// Corner shape grammar (LLP 1077 D1).
    pub corners: Option<fn()>,
    /// Rotation grammars (LLP 1077 D8).
    pub rotate: Option<fn()>,
    /// Text stroke grammar (LLP 1077 D7).
    pub text_stroke: Option<fn()>,
    /// Symbol palette grammar (LLP 1077 D10).
    pub symbol_palette: Option<fn()>,
    /// `env(viewport-segment-*)`'s grammar (LLP 1078 D3).
    pub segments: Option<fn()>,
    /// `frame` and `measure` (LLP 1051.000 D4).
    pub geometry: bool,
    /// `data-*` words (LLP 1075.003 section 3.3).
    pub dataset: Option<DatasetPairs>,
    /// A navigation root's tabs (LLP 1075.003 section 3.7).
    pub tabs: Option<crate::document::TabRoutes>,
}

/// A `dataset` row's `(word, value)` pairs: [`crate::document::dataset`].
pub type DatasetPairs = fn(&str) -> Vec<(String, String)>;

/// `backgroundMaterial`'s pair: CSS variables appender and unknown-name log line.
pub type Materials = (fn(&mut String, &str), fn(&str) -> Option<String>);

/// CSS animations on the page (LLP 1055 D5, D7).
#[derive(Clone, Copy)]
pub struct AnimationsLink {
    /// Link the grammars.
    pub grammars: fn(),
    /// Resolve an `animation` list's names against the plan's `@keyframes`.
    pub keyframes: fn(&KeyframesTable, &mut exact_motion::Animations) -> Vec<String>,
    /// A node's `animation` (or `-exact-exit-animation`) list as CSS.
    pub list: fn(&exact_motion::animation::Animations, bool) -> String,
    /// The name of the rule an entry plays.
    pub name: fn(&exact_motion::animation::Animation, bool) -> String,
    /// That rule's body.
    pub body: fn(&exact_motion::animation::Animation, bool) -> String,
}

/// A file input's `change` payload, read: [`Picked::payload`].
pub type PickedPayload = fn(&str) -> Option<Vec<Picked>>;

impl Linked {
    /// The core alone.
    pub const CORE: Linked = Linked {
        markup: None,
        motion: None,
        collections: false,
        drag: false,
        surface_answer: None,
        canvas: false,
        router: None,
        format: None,
        inspection: false,
        wide_colors: None,
        materials: None,
        backdrop: None,
        auth: false,
        share: false,
        documents: false,
        picker: None,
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
        geometry: false,
        segments: None,
        dataset: None,
        tabs: None,
    };

    /// The capabilities registered here.
    pub fn uses(&self) -> Uses {
        let mut uses = Uses::NONE
            .with(Capability::GroupedLists)
            .with(Capability::Io)
            .with(Capability::Transitions)
            .with(Capability::Numerals)
            .with(Capability::Dates)
            .with(Capability::Sqlite)
            .with(Capability::Tips);
        if self.markup.is_some() {
            uses = uses.with(Capability::Markdown);
        }
        if self.motion.is_some() {
            uses = uses.with(Capability::Motion);
        }
        if self.collections {
            uses = uses.with(Capability::Collections);
        }
        if self.drag {
            uses = uses.with(Capability::Drag);
        }
        if self.surface_answer.is_some() {
            uses = uses.with(Capability::Surfaces);
        }
        if self.router.is_some() {
            uses = uses.with(Capability::Router);
        }
        if self.format.is_some() {
            uses = uses.with(Capability::Format);
        }
        if self.materials.is_some() {
            uses = uses.with(Capability::Materials);
        }
        if self.backdrop.is_some() {
            uses = uses.with(Capability::Backdrop);
        }
        if self.share {
            uses = uses.with(Capability::Share);
        }
        if self.documents {
            uses = uses.with(Capability::Documents);
        }
        if self.picker.is_some() {
            uses = uses.with(Capability::Picker).with(Capability::MediaPicker);
        }
        if self.timelines.is_some() {
            uses = uses.with(Capability::Timelines);
        }
        if self.text_transform.is_some() {
            uses = uses.with(Capability::TextTransform);
        }
        if self.effects.is_some() {
            uses = uses.with(Capability::Effects);
        }
        if self.animations.is_some() {
            uses = uses.with(Capability::Animations);
        }
        if self.gradients.is_some() {
            uses = uses.with(Capability::Gradients);
        }
        if self.grid.is_some() {
            uses = uses.with(Capability::Grid);
        }
        if self.shadows.is_some() {
            uses = uses.with(Capability::Shadows);
        }
        if self.corners.is_some() {
            uses = uses.with(Capability::Corners);
        }
        if self.rotate.is_some() {
            uses = uses.with(Capability::Rotate);
        }
        if self.text_stroke.is_some() {
            uses = uses.with(Capability::TextStroke);
        }
        if self.symbol_palette.is_some() {
            uses = uses.with(Capability::SymbolPalette);
        }
        if self.geometry {
            uses = uses.with(Capability::Geometry);
        }
        if self.segments.is_some() {
            uses = uses.with(Capability::Segments);
        }
        if self.dataset.is_some() {
            uses = uses.with(Capability::Dataset);
        }
        if self.tabs.is_some() {
            uses = uses.with(Capability::Tabs);
        }
        if self.auth {
            uses = uses.with(Capability::AuthSession);
        }
        uses
    }
}

thread_local! {
    static LINKED: Cell<Linked> = const { Cell::new(Linked::CORE) };
}

/// Register what this artifact links: its entry does before every boot.
pub fn link(linked: Linked) {
    if let Some(f) = linked.wide_colors {
        f();
    }
    if let Some(f) = linked.backdrop {
        f();
    }
    if let Some(f) = linked.timelines {
        f();
    }
    if let Some(f) = linked.text_transform {
        f();
    }
    if let Some(f) = linked.effects {
        f();
    }
    if let Some(a) = linked.animations {
        (a.grammars)();
    }
    if let Some(f) = linked.gradients {
        f();
    }
    if let Some(f) = linked.grid {
        f();
    }
    if let Some(f) = linked.shadows {
        f();
    }
    if let Some(f) = linked.corners {
        f();
    }
    if let Some(f) = linked.rotate {
        f();
    }
    if let Some(f) = linked.text_stroke {
        f();
    }
    if let Some(f) = linked.symbol_palette {
        f();
    }
    if let Some(f) = linked.segments {
        f();
    }
    LINKED.with(|cell| cell.set(linked));
}

/// What this artifact links; the core alone until an entry registers.
pub fn linked() -> Linked {
    LINKED.with(Cell::get)
}

/// Refuse compiled-once component sites before a web host builds their views.
pub fn check_component_uses(plan: &Plan) -> Result<(), String> {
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

/// Admit a plan only if this artifact links everything it uses (D6).
pub fn admit(plan: &Plan) -> Result<(), HostError> {
    check_component_uses(plan).map_err(HostError::Unlinked)?;
    let missing = exact_engine_api::host_seams::uses(plan).beyond(linked().uses());
    if missing.is_empty() {
        Ok(())
    } else {
        Err(HostError::Unlinked(missing.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoration_shadows_are_refused_when_unlinked_and_admitted_when_linked() {
        let plan = contract::compile(
            "decoration glow text-shadow=\"0 0 1px #000\"\ncomponent A\n  view\n    textarea aria-label=\"Text\" decorations=TextDecorations(value=\"a\", spans=[TextDecorationSpan(name=\"glow\", start=0, end=1)])\n",
        )
        .unwrap();
        link(Linked::CORE);
        let refused = admit(&plan);
        assert!(
            matches!(refused, Err(HostError::Unlinked(ref m)) if m.contains("shadows")),
            "expected shadows refusal, got {refused:?}"
        );
        link(Linked {
            shadows: Some(exact_style_api::css::link_shadows),
            ..Linked::CORE
        });
        assert!(admit(&plan).is_ok());
    }

    #[test]
    fn unlinked_capabilities_are_refused_by_name() {
        link(Linked::CORE);
        for (source, name) in [
            (
                "component A\n  view\n    text \"x\" box-shadow=\"0 2px 4px #000\"\n",
                "shadows",
            ),
            (
                "component A\n  view\n    view corner-shape=\"squircle\"\n",
                "corners",
            ),
            (
                "component A\n  view\n    box grid-template-columns=\"1fr 1fr\"\n",
                "grid",
            ),
            (
                "component A\n  view\n    view backdrop-filter=\"blur(8px)\"\n",
                "backdrop",
            ),
        ] {
            let plan = contract::compile(source).unwrap();
            let refused = admit(&plan);
            assert!(
                matches!(refused, Err(HostError::Unlinked(ref m)) if m.contains(name)),
                "expected {name} refusal, got {refused:?}"
            );
        }
    }

    #[test]
    fn core_admits_format_time_and_refuses_format_number() {
        link(Linked::CORE);
        let count =
            contract::compile("component A\n  view\n    text formatNumber(1250, \"compact\")\n")
                .unwrap();
        let refused = admit(&count);
        assert!(
            matches!(&refused, Err(HostError::Unlinked(names)) if names == "format"),
            "{refused:?}"
        );
        let time = contract::compile("component A\n  view\n    text formatTime(0, 0, \"short\")\n")
            .unwrap();
        assert!(admit(&time).is_ok());
    }
}
