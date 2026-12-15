//! `data-*` (@ref LLP 1075.003 §3.3): the app's own words on any element,
//! as HTML's custom data attributes. A node's words lower to one `dataset`
//! row — keys sorted, values strings — through the `NativeProps` opcode
//! (LLP 1024 §9), so a new word never touches the schema or the tag table.
//! On the web they are real attributes (`el.dataset`); a native hatch reads
//! a route's (LLP 1075.003 §3.2). A word names the app's meaning, not a
//! platform property, and never makes a view (§1.2). The app declares its
//! words in `app.json` (`"data"`), and the bake refuses one it lacks.

use crate::{err, LowerError, Lowerer};
use contract_syntax::{Attr, Expr, File, Node, Span};
use contract_types::{Scope, Ty};
use exact_kernel_style::PropId;
use exact_plan::asm::Asm;
use exact_plan::BindingsRow;

/// Words the web targets write as `data-<word>` on their elements:
/// explicit DOM markers and props without a DOM name, whose fallback is
/// `data-<the prop's name, lowercased>`. `host/web`'s element tests and
/// `host/web-js`'s row tests check the names their Rust writers emit; the
/// markers the JS glue writes (`agent.js`, `modes.js`, `gpu-refusal.js`)
/// and the render host's `audio-session` are kept here by hand.
const HOST_WORDS: [&str; 126] = [
    "accept",
    "accessibilitybusy",
    "accessibilitydisabled",
    "accessibilitymodal",
    "accessibilityvaluetext",
    "action",
    "activate",
    "agent-part",
    "agent-view",
    "alertpart",
    "app-poster",
    "app-src",
    "atom-faces",
    "atom-styles",
    "atomfaces",
    "atoms",
    "atomstyles",
    "audio-session",
    "autofocus",
    "bitmapheight",
    "bitmapwidth",
    "boot",
    "boot-ms",
    "button-style",
    "carry-type",
    "color-space",
    "color-type",
    "colorspace",
    "colortype",
    "context-preview",
    "dataset",
    "decorations",
    "decoration-styles",
    "decorationstyles",
    "defaultsurface",
    "disabledstyled",
    "depth",
    "destructive",
    "digest",
    "done",
    "error",
    "estimateditemheight",
    "estimateditemwidth",
    "exiting",
    "fetchpriority",
    "flow-fragment",
    "flow-hold",
    "focusable",
    "fontshorthand",
    "frame-callback-ms",
    "gpu-input",
    "gpu-ms",
    "gpu-refusal",
    "groupedrowseparator",
    "hatch",
    "headcanonical",
    "headdescription",
    "headedited",
    "headimage",
    "headrobots",
    "headstatus",
    "headtitle",
    "heightdragfor",
    "hyphen",
    "initialitemcount",
    "intersectmargin",
    "keepmounted",
    "keyboarddismissmode",
    "listitemkey",
    "listrows",
    "liststyle",
    "loading",
    "module",
    "module-ready",
    "multiple",
    "native",
    "nativeid",
    "nativeviewmodulename",
    "nativeviewprops",
    "navigationbar",
    "navigationdetent",
    "navigationgrabber",
    "navigationhistory",
    "navigationinitialdetent",
    "navigationscroll",
    "num",
    "paragraph-dirs",
    "pressed",
    "quote",
    "reachmargin",
    "refreshing",
    "reorderfor",
    "reordergroup",
    "returnpresses",
    "scroll",
    "scrolldocument",
    "scrolllocked",
    "scrollrestoration",
    "scrollstart",
    "selectable",
    "seq",
    "shared-element",
    "showsscrollindicator",
    "site",
    "surface",
    "svgrelativefontweight",
    "symbol-fill",
    "symbol-path",
    "symboleffectvalue",
    "testid",
    "time-end",
    "time-format",
    "time-reservation",
    "time-shown",
    "time-start",
    "toolbarplacement",
    "transformdragfor",
    "view",
    "virtualized",
    "wasm",
    "wrap-flow",
    "x-accent",
    "x-b",
    "x-modes",
    "x-pin",
    "x-scrub",
];

/// The word of a `data-` attribute, or `None` for any other name.
pub fn word(name: &str) -> Option<&str> {
    name.strip_prefix("data-")
}

/// HTML's lowercase spelling of a custom data attribute's name:
/// `[a-z][a-z0-9]*` words joined by `-` (the lexer joins a `-` only to a
/// following letter).
pub fn is_word(word: &str) -> bool {
    !word.is_empty()
        && word.split('-').all(|w| {
            let mut chars = w.chars();
            chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// Whether a host already writes `data-<word>`: one of `HOST_WORDS`, or
/// `exact`, `bitmap` or `symbol` and anything under them.
pub fn reserved(word: &str) -> bool {
    let under = |prefix: &str| word == prefix || word.starts_with(&format!("{prefix}-"));
    HOST_WORDS.contains(&word) || under("exact") || under("bitmap") || under("symbol")
}

/// A `data-` attribute's refusal: a word HTML does not spell, or one a
/// host already writes. `None` when it is a word the app may use.
pub(crate) fn refused(a: &Attr) -> Option<LowerError> {
    let w = word(&a.name)?;
    let message = if !is_word(w) {
        format!(
            "`{}` is not a data attribute name: `data-` then lowercase words of letters and digits joined by `-`",
            a.name
        )
    } else if reserved(w) {
        format!(
            "`{}` is written by the web host on its own elements; give the app's word another name (LLP 1075.003 §3.3)",
            a.name
        )
    } else {
        return None;
    };
    Some(LowerError {
        id: "lower-data-word",
        message,
        span: a.span,
    })
}

/// Every `data-` word the file's views use, with where: the driver checks
/// them against the app's declared words (`bake-undeclared-data`).
pub fn data_words(file: &File) -> Vec<(String, Span)> {
    attr_words(file, |a| word(&a.name).map(str::to_owned))
}

/// Every `hatch` word the file's views use, with where (LLP 1075.003.000
/// Q1): the driver checks them against `app.json` `hatches`
/// (`bake-undeclared-hatch`). Only a literal is a word; lowering refuses the
/// rest.
pub fn hatch_words(file: &File) -> Vec<(String, Span)> {
    attr_words(file, |a| match &a.value {
        Expr::Str(w, _) if a.name == "hatch" => Some(w.clone()),
        _ => None,
    })
}

fn attr_words(file: &File, pick: impl Fn(&Attr) -> Option<String> + Copy) -> Vec<(String, Span)> {
    fn walk(
        nodes: &[Node],
        out: &mut Vec<(String, Span)>,
        pick: impl Fn(&Attr) -> Option<String> + Copy,
    ) {
        for n in nodes {
            match n {
                Node::Element {
                    attrs, children, ..
                } => {
                    out.extend(attrs.iter().filter_map(|a| pick(a).map(|w| (w, a.span))));
                    walk(children, out, pick);
                }
                node => {
                    for list in node.child_lists() {
                        walk(list, out, pick);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for c in &file.components {
        walk(&c.view, &mut out, pick);
    }
    out
}

/// A `hatch` the lowering refuses (LLP 1075.003.000 §3.1): on a module tag,
/// whose instance is already the module's; anything but a literal, since a
/// node hatched at run time would need its view made mid-row; a value that is
/// not a word.
fn hatch_refusal(tag: &str, a: &Attr) -> Option<LowerError> {
    let refused = |id: &'static str, message: String| err::<()>(id, message, a.span).err();
    if crate::is_module_tag(tag) {
        return refused(
            "lower-hatch-module",
            format!("`{tag}` is a module view, already the module's own: it takes no `hatch`"),
        );
    }
    match &a.value {
        Expr::Str(w, _) if is_word(w) => None,
        Expr::Str(w, _) => refused(
            "lower-hatch-word",
            format!("`hatch=\"{w}\"` is not a word: lowercase words of letters and digits joined by `-`"),
        ),
        _ => refused(
            "lower-hatch-value",
            "`hatch` takes a literal word, never a binding: the build decides which nodes leave the fast path".to_owned(),
        ),
    }
}

fn gesture_refusal(tag: &str, a: &Attr) -> Option<LowerError> {
    if tag == "head" {
        return Some(LowerError {
            id: "lower-attr-tag",
            message: "`head` takes no `gesture` declaration".into(),
            span: a.span,
        });
    }
    if let Expr::Str(text, _) = &a.value {
        if let Err(e) = exact_motion::gesture::parse_gesture_dsl(text) {
            return Some(LowerError {
                id: "lower-gesture-spec",
                message: format!("`gesture` declaration refused: {e}"),
                span: a.span,
            });
        }
    }
    None
}

/// Reserved dataset keys carry literal part paint without adding layout nodes.
pub const PAINT_PARTS: &[(&str, &str, &str)] = &[
    (
        "::slider-track height",
        "exact-slider-track-height",
        "height",
    ),
    (
        "::slider-track background-color",
        "exact-slider-track-color",
        "background-color",
    ),
    (
        "::slider-fill background-color",
        "exact-slider-fill",
        "background-color",
    ),
    (
        "::slider-thumb box-shadow",
        "exact-slider-thumb-shadow",
        "box-shadow",
    ),
    (
        ":hover::slider-thumb box-shadow",
        "exact-slider-thumb-hover-shadow",
        "box-shadow",
    ),
    (
        ":active::slider-thumb box-shadow",
        "exact-slider-thumb-active-shadow",
        "box-shadow",
    ),
    (
        "::slider-thumb transition",
        "exact-slider-thumb-transition",
        "transition",
    ),
    ("::slider-thumb width", "exact-slider-thumb-size", "width"),
    (
        "::slider-thumb background-color",
        "exact-slider-thumb-color",
        "background-color",
    ),
    (
        "::color-swatch border-width",
        "exact-swatch-border",
        "border-width",
    ),
    (
        "::color-swatch border-radius",
        "exact-swatch-radius",
        "border-radius",
    ),
    (
        "::backdrop background-color",
        "exact-backdrop-color",
        "background-color",
    ),
    (
        "::backdrop backdrop-filter",
        "exact-backdrop-filter",
        "backdrop-filter",
    ),
];

/// Check the literal before using it in both a CSS attribute selector and a declaration.
pub fn part_value(property: &str, value: &str) -> bool {
    match property {
        "transition" => {
            use exact_motion::{Property, TimingFunction, TransitionProperty, Transitions};
            !value.contains(['"', '\\', '<', '>'])
                && !value.chars().any(char::is_control)
                && Transitions::parse(value).is_ok_and(|ts| {
                    matches!(ts.0.as_slice(), [t]
                        if t.property == TransitionProperty::Property(Property::BoxShadow)
                        && matches!(t.timing, TimingFunction::Easing(_)))
                })
        }
        "box-shadow" => {
            !value.contains(['"', '\\', '<', '>'])
                && !value.chars().any(char::is_control)
                && exact_kernel_style::style::BoxShadows::check(value).is_ok()
        }
        "background-color" => value.strip_prefix('#').is_some_and(|hex| {
            matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
        }),
        "border-width" | "border-radius" | "height" | "width" => {
            let pixels = value.strip_suffix("px").unwrap_or(value);
            pixels.bytes().all(|b| b.is_ascii_digit()) && pixels.parse::<u16>().is_ok()
        }
        "backdrop-filter" => value
            .strip_prefix("blur(")
            .and_then(|s| s.strip_suffix("px)"))
            .is_some_and(|s| {
                s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                    && !s.ends_with('.')
                    && s.parse::<f32>().is_ok_and(|n| (0.0..=64.0).contains(&n))
            }),
        _ => false,
    }
}

pub(crate) fn paint_part(name: &str) -> bool {
    name.starts_with("::selection ")
        || name == "scrollbar-color"
        || name.starts_with("::backdrop ")
        || name.starts_with("::color-swatch ")
        || name.starts_with("::slider-")
        || name.starts_with(":hover::slider-thumb ")
        || name.starts_with(":active::slider-thumb ")
}

impl Lowerer<'_> {
    /// An element's `data-` words (and declarative `gesture` attribute, `LLP 1215.002` D1),
    /// lowered beside its other bindings (a refusal joins the run's errors); `head` takes none.
    pub(crate) fn data_row(
        &mut self,
        tag: &str,
        attrs: &[Attr],
        scope: &Scope,
        locals: u16,
        bindings: &mut Vec<BindingsRow>,
        origins: &mut Option<Vec<crate::Origin>>,
    ) {
        if let Some(e) = attrs
            .iter()
            .find(|a| a.name == "hatch")
            .and_then(|a| hatch_refusal(tag, a))
        {
            self.errors.push(e);
        }
        let gesture_attr = attrs.iter().find(|a| a.name == "gesture");
        let mut gesture_ok = false;
        if let Some(g) = gesture_attr {
            if let Some(e) = gesture_refusal(tag, g) {
                self.errors.push(e);
            } else {
                gesture_ok = true;
            }
        }
        let mut words: Vec<&Attr> = attrs.iter().filter(|a| word(&a.name).is_some()).collect();
        for a in attrs.iter().filter(|a| paint_part(&a.name)) {
            if let Some((_, property)) = crate::part_colors::declaration(&a.name) {
                match self.check_part_colors(property, a, scope) {
                    Ok(()) => words.push(a),
                    Err(error) => self.errors.push(error),
                }
                continue;
            }
            let swatch = a.name.starts_with("::color-swatch ");
            let slider = a.name.contains("::slider-");
            let owner = if swatch || slider {
                let input_type = if slider { "range" } else { "color" };
                tag == "input"
                    && attrs.iter().any(|a| {
                        a.name == "type" && matches!(&a.value, Expr::Str(s, _) if s == input_type)
                    })
            } else {
                tag == "dialog"
            };
            let literal = match &a.value {
                Expr::Str(text, _) => Some(text.clone()),
                Expr::Number(n, _) if swatch || slider => Some(n.to_string()),
                _ => None,
            };
            if owner
                && PAINT_PARTS.iter().any(|&(name, _, property)| {
                    name == a.name && literal.as_deref().is_some_and(|v| part_value(property, v))
                })
            {
                words.push(a);
            } else {
                self.errors.push(LowerError {
                    id: "lower-attr-tag",
                    message: if a.name.starts_with("::selection ") {
                        "Use color or background-color in ::selection.".into()
                    } else if slider {
                        "Use a range input with a literal track height, thumb width, thumb box-shadow, thumb transition on box-shadow or part background-color.".into()
                    } else if swatch {
                        "Use literal border-width or border-radius in whole pixels on an input type=\"color\" ::color-swatch.".into()
                    } else {
                        "A dialog's `::backdrop` accepts literal `background-color` (#RRGGBB or #RRGGBBAA) and `backdrop-filter` (blur from 0px to 64px).".into()
                    },
                    span: a.span,
                });
            }
        }
        if gesture_ok {
            if let Some(g) = gesture_attr {
                words.push(g);
            }
        }
        if words.is_empty() {
            return;
        }
        let lowered = if tag == "head" {
            err(
                "lower-attr-tag",
                format!(
                    "`head` takes only {}; `{}` is not one",
                    crate::tags::HEAD_FIELDS.join(", "),
                    words[0].name
                ),
                words[0].span,
            )
        } else {
            self.dataset_bindings(&words, scope, locals, bindings)
        };
        if let Err(e) = lowered {
            self.errors.push(e);
        }
        if let Some(origins) = origins {
            origins.resize(bindings.len(), crate::Origin::Own(None));
        }
    }

    /// A node's `data-` words as its one `dataset` row: keys sorted, the
    /// last binding of a word winning, each value a string, number or bool
    /// (or an option of one, absent when none), evaluated with the node's
    /// bindings — the module props' rule (LLP 1024 D1).
    pub(crate) fn dataset_bindings(
        &mut self,
        attrs: &[&Attr],
        scope: &Scope,
        locals: u16,
        bindings: &mut Vec<BindingsRow>,
    ) -> Result<(), LowerError> {
        let mut keyed: std::collections::BTreeMap<&str, &Attr> = Default::default();
        for a in attrs {
            if a.name == "gesture" {
                keyed.insert("exact-gesture", a);
                continue;
            }
            if let Some(&(_, key, _)) = PAINT_PARTS.iter().find(|&&(name, ..)| a.name == name) {
                keyed.insert(key, a);
                continue;
            }
            if let Some((key, _)) = crate::part_colors::declaration(&a.name) {
                keyed.insert(key, a);
                continue;
            }
            if let Some(e) = refused(a) {
                return Err(e);
            }
            keyed.insert(word(&a.name).expect("a data attribute"), a);
        }
        let mut asm = Asm::new();
        let mut depth = locals;
        for (key, a) in &keyed {
            asm.str(self.b.str(key));
            let ty = crate::expr::compile(self, &mut asm, &a.value, scope, &mut depth)?;
            let scalar = |t: &Ty| {
                matches!(
                    t,
                    Ty::String | Ty::Enum(_) | Ty::Number | Ty::Bool | Ty::Unknown
                )
            };
            let admitted = match &ty {
                Ty::Option(inner) => scalar(inner),
                t => scalar(t),
            };
            if !admitted {
                return err(
                    "lower-data-value",
                    format!(
                        "`{}` is a string, number or bool, or an option of one",
                        a.name
                    ),
                    a.span,
                );
            }
        }
        let at = keyed.values().last().map_or_else(Span::default, |a| a.span);
        asm.native_props(crate::expr::members(keyed.len(), at)?);
        let written = attrs.iter().any(|a| a.written);
        bindings.push(crate::prop_row(PropId::Dataset, self.b.code(asm), written));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{is_word, reserved};

    #[test]
    fn thumb_transition_is_one_literal_shadow_easing() {
        assert!(super::part_value("transition", "box-shadow 110ms ease"));
        for other in [
            "all 1s",
            "width 1s",
            "box-shadow 1s, opacity 1s",
            "box-shadow 1s; color:red",
            "box-shadow 1s\n",
        ] {
            assert!(!super::part_value("transition", other), "{other}");
        }
    }

    #[test]
    fn words_are_lowercase_html_data_names() {
        for ok in ["title", "trailing", "large-title", "h1", "a-b2-c"] {
            assert!(is_word(ok), "{ok}");
        }
        for bad in ["", "Title", "-x", "x-", "x--y", "1x", "x_y", "x.y"] {
            assert!(!is_word(bad), "{bad}");
        }
    }

    #[test]
    fn words_a_host_writes_are_reserved() {
        for taken in [
            "testid",
            "view",
            "exact",
            "exact-id",
            "bitmap-width",
            "nativeviewprops",
            "native",
            "dataset",
            "decorations",
            "decoration-styles",
            "decorationstyles",
            "scroll",
        ] {
            assert!(reserved(taken), "{taken}");
        }
        for free in [
            "title",
            "trailing",
            "tint",
            "large-title",
            "exactly",
            "id",
            "value",
            "mode",
        ] {
            assert!(!reserved(free), "{free}");
        }
    }

    #[test]
    fn gesture_attr_lowers_to_exact_gesture_dataset_and_refuses_invalid_dsl() {
        let lower_src = |src: &str| {
            let file = contract_syntax::parse(src).expect("parse");
            let checked = contract_types::check(&file, crate::tags::style).expect("type check");
            let analysis = contract_analyze::check(&checked).expect("analyze");
            crate::lower(&checked, &analysis, None)
        };

        let ok_src = r#"component App
  view
    column gesture="detents(translate, 0, 300, 600, resistance=0.2, scroll=yield)"
      text "Sheet"
"#;
        let plan = lower_src(ok_src).expect("valid gesture DSL must lower");
        let has_dataset = (0..plan.bindings.len()).any(|i| {
            let b = plan.binding(exact_plan::BindingsId(i as u32));
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel_style::PropId::Dataset as u16
        });
        assert!(
            has_dataset,
            "gesture attr must emit PropId::Dataset binding"
        );
        let has_key = (0..plan.strings.len())
            .any(|i| plan.str(exact_plan::StrId(i as u32)) == "exact-gesture");
        assert!(
            has_key,
            "dataset binding must carry reserved key exact-gesture"
        );

        // Unsorted detents must fail closed at compile time with lower-gesture-spec.
        let bad_detents = r#"component App
  view
    column gesture="detents(translate, 300, 100)"
      text "Broken"
"#;
        let err = lower_src(bad_detents).expect_err("unsorted detents must fail closed");
        assert_eq!(err.id, "lower-gesture-spec", "got {err:?}");

        // Combinator cycle must fail closed at compile time.
        let bad_cycle = r#"component App
  view
    column gesture="tap(); pan(); sequence(0, 1); require-failure(0, 1)"
      text "Cycle"
"#;
        let cyc_err = lower_src(bad_cycle).expect_err("combinator cycle must fail closed");
        assert_eq!(cyc_err.id, "lower-gesture-spec", "got {cyc_err:?}");
    }

    #[test]
    fn gesture_commit_pairing_and_refusals() {
        let lower_src = |src: &str| {
            let file = contract_syntax::parse(src).expect("parse");
            let checked = contract_types::check(&file, crate::tags::style).expect("type check");
            let analysis = contract_analyze::check(&checked).expect("analyze");
            crate::lower(&checked, &analysis, None)
        };

        // Valid pairings: swipe, detents(translate)->detentrelease, detents(height)->heightrelease,
        // and photo-transform->transformrelease (relaxed without transformgeometry!).
        let ok = r#"component App
  state count = 0
  state detent = 0
  state h = 200
  state scale = 1
  action onRight
    count = count + 1
  action onLeft
    count = count - 1
  action onDetent(target: number, velocity: number)
    detent = target
  action onHeight(height: number, velocity: number)
    h = height
  action onTransform(x: number, y: number, s: number, vx: number, vy: number, vs: number)
    scale = s
  view
    column
      column gesture="swipe(both, knee=64, commit=110)" swiperight=onRight swipeleft=onLeft
        text "Swipe"
      column gesture="detents(translate, -220, -110, 0)" detentrelease=onDetent
        text "Sheet"
      column gesture="detents(height, 100, 300, 500)" heightrelease=onHeight
        text "Drawer"
      column gesture="photo-transform(min-scale=0.6, max-scale=3.0)" transformrelease=onTransform
        text "Photo"
"#;
        let plan = lower_src(ok).expect("valid gesture commit pairings must lower");
        assert!(plan
            .handlers
            .iter()
            .any(|h| h.event == exact_plan::EventKind::Detentrelease));
        assert!(plan
            .handlers
            .iter()
            .any(|h| h.event == exact_plan::EventKind::Transformrelease));

        // Mismatched swipe(right) + swipeleft must fail closed with lower-gesture-handler.
        let bad_swipe = r#"component App
  action onLeft
    let x = 1
  view
    column gesture="swipe(right, knee=64)" swipeleft=onLeft
      text "Bad"
"#;
        let err = lower_src(bad_swipe).expect_err("swipe(right) + swipeleft must fail");
        assert_eq!(err.id, "lower-gesture-handler", "got {err:?}");

        // Mismatched detents(translate) + heightrelease must fail closed.
        let bad_detent = r#"component App
  action onH(height: number, velocity: number)
    let x = height
  view
    column gesture="detents(translate, -200, 0)" heightrelease=onH
      text "Bad"
"#;
        let err = lower_src(bad_detent).expect_err("detents(translate) + heightrelease must fail");
        assert_eq!(err.id, "lower-gesture-handler", "got {err:?}");

        // Combining pan= with gesture="detents(...)" must fail closed.
        let bad_pan = r#"component App
  action onPan(dx: number, dy: number)
    let x = dx
  view
    column gesture="detents(translate, -200, 0)" pan=onPan
      text "Bad"
"#;
        let err = lower_src(bad_pan).expect_err("pan + detents must fail");
        assert_eq!(err.id, "lower-gesture-handler", "got {err:?}");
    }
}
