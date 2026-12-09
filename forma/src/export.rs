//! DTCG export (LLP 1121 D14, stage 5): a design as DTCG Format 2025.10
//! with the Resolver Module 2025.10, and the round trip of that export.
//!
//! The document has one modifier, `mode`, whose contexts are the design's
//! full tuples (every app-axis tuple, then `light` and `dark`), each a
//! complete set of the colour tokens, checked against the folded table
//! before it is written. The resolver's root takes no `$extensions`, so the
//! export's header (what it is, its conversions, the axes, each context's
//! tuple, the dials) is the root `$extensions["exact"]` of the one token
//! document of a set `exact`, first in the resolution order.
//!
//! Re-importing the export ([`reimport`]) compares each context's incoming
//! `$value` with the baseline, what the export it came from wrote (kept in
//! the app's `.exact/`, [`BASELINES`]): an unchanged value keeps its source, an
//! expression or a role included, and a changed one is proposed as a
//! `set-token` for its tuple.

mod refs;
mod reimport;
use crate::export_batch::{Planned, Taken};
use crate::export_dials::{alike, last_by_name, read_css, Lasts};
use crate::import::{counted, dtcg::colour, Import, Unmapped};
use crate::syntax::Token;
use crate::{fallback, Diagnostic, Folded, Folding, Half, Host, Op, Vocab};
use exact_color::{Parsed, Space, Wide};
pub(crate) use refs::ByContext;
use refs::{context_map, header, tokens_by_context};
use reimport::Modes;
pub use reimport::{reimport, reimport_against};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// The header's `export`: what the document is, for the importer.
pub const MARK: &str = "forma-dtcg/1";

/// The directory in the app's `.exact/` that keeps each export's baseline,
/// as `<digest>.json` by the design's digest.
pub const BASELINES: &str = "forma-dtcg";

/// What the export says it converted, in its header and its description.
const CONVERSIONS: &[&str] = &[
    "a colour token: `$type: color`, its folded value per context as a 2025.10 colour object, `hex` its 8-bit sRGB fallback",
    "an expression (a reference, a function, `light-dark()`): its folded value, its source in `$extensions.exact.source`",
    "a value that is a role: the role's fallback for the context, with `$extensions.exact.role`",
    "a platform colour: its fallback for the context, with `$extensions.exact.platform`",
    "a role override (`AccentColor = …`): a token named for the role's row, with `$extensions.exact.overrides`",
    "a colour outside DTCG's spaces or ranges: oklab; one past oklab's lightness (HDR) clipped, with its CSS in `$extensions.exact.lossy`",
    "dials: this header's `dials`, each its source and folded value",
    "icons: not tokens, not exported",
    "a length: `$type: dimension`, px or `rem`; an `em`, a text style, the hairline or a base name the design leaves unset (its neutral column, the web's look) as px at the default root size (16), its source in `$extensions.exact.lossy`",
    "a number: `$type: number`; a family: `$type: fontFamily`, its members unquoted",
    "a type: `$type: typography`, every property written; what the token leaves unsaid (the text style's weight and leading, the family) as the web's default, named in `$extensions.exact.unsaid`; a style in `fontStyle`, a line height that is no number in `leading`",
    "a shadow: `$type: shadow`, a text shadow marked `kind: text-shadow`, `currentcolor` as black marked `currentcolor`, a length over a base name the design leaves unset as a length's, the shadow's source in `lossy`",
    "a duration: `$type: duration` in ms; an easing: `$type: cubicBezier`, a keyword as its curve, `steps()`, `linear()` and a spring as `linear`'s, the source in `lossy`",
];

/// One context: a full tuple and a side of the scheme.
pub(crate) struct Context {
    /// Its name in the modifier: `light`, or `axis=value, …, dark`.
    pub name: String,
    pub tuple: usize,
    pub dark: bool,
    /// Every axis and its value in the tuple.
    pub modes: Vec<(String, String)>,
}

/// Each context, a tuple's light side then its dark side, in tuple order.
pub(crate) fn contexts(f: &Folding) -> Vec<Context> {
    let mut out = Vec::new();
    for tuple in 0..f.tuples {
        let modes = modes(f, tuple);
        for dark in [false, true] {
            let side = if dark { "dark" } else { "light" };
            let name = modes
                .iter()
                .map(|(a, v)| format!("{a}={v}"))
                .chain([side.to_string()])
                .collect::<Vec<_>>()
                .join(", ");
            out.push(Context {
                name,
                tuple,
                dark,
                modes: modes.clone(),
            });
        }
    }
    out
}

/// Tuple `tuple`'s value of every axis, the first axis slowest.
fn modes(f: &Folding, mut tuple: usize) -> Vec<(String, String)> {
    let axes = &f.design.axes;
    let mut out = vec![(String::new(), String::new()); axes.len()];
    for (i, a) in axes.iter().enumerate().rev() {
        let n = a.values.len().max(1);
        out[i] = (a.name.value.clone(), a.values[tuple % n].clone());
        tuple /= n;
    }
    out
}

/// The source text a side of a tuple takes from token `t`: the `when` the
/// checker selects (the one naming the most axes among those that hold),
/// and for the light side of one naming an axis `under scheme=dark`, the
/// line that tuple's light side comes from.
fn source<'a>(f: &Folding, t: &'a Token, modes: &[(String, String)], dark: bool) -> &'a str {
    let under = |axis: &str| {
        f.design
            .axes
            .iter()
            .any(|a| a.name.value == axis && a.under_dark)
    };
    let select = |base: bool| {
        let holding = (0..t.whens.len()).filter(|&i| {
            let w = &t.whens[i];
            !(base && w.conds.iter().any(|(a, _)| under(a)))
                && w.conds.iter().all(|c| modes.contains(c))
        });
        let most = holding.clone().map(|i| t.whens[i].conds.len()).max()?;
        holding
            .into_iter()
            .find(|&i| t.whens[i].conds.len() == most)
    };
    let mut chosen = select(false);
    if !dark && chosen.is_some_and(|w| t.whens[w].conds.iter().any(|(a, _)| under(a))) {
        chosen = select(true);
    }
    chosen.map_or(&t.value.value, |w| &t.whens[w].value.value)
}

/// A side of a folded value as a colour, and what the export notes of it:
/// a role or platform colour at its fallback.
fn side(
    value: &Folded,
    dark: bool,
    vocab: &Vocab,
) -> Option<(Half, Option<(&'static str, String)>)> {
    let pick = |pair: [String; 2]| match exact_color::parse(&pair[usize::from(dark)])? {
        Parsed::Legacy(c, _) => Some(Half::legacy(c)),
        Parsed::Wide(w) => Some(Half::Wide(w)),
        _ => None,
    };
    match value {
        Folded::One(_) | Folded::Pair(..) => value.side(dark).ok().map(|h| (h, None)),
        Folded::Host(Host::Role(row)) => {
            Some((pick(fallback(value, vocab)?)?, Some(("role", row.clone()))))
        }
        Folded::Host(Host::Platform(name, pair)) => {
            Some((pick(pair.clone())?, Some(("platform", name.clone()))))
        }
    }
}

/// A colour's side as 2025.10's object, for a shadow's colour (stage 6 G).
pub(crate) fn colour_side(value: &Folded, dark: bool, vocab: &Vocab) -> Option<Value> {
    side(value, dark, vocab).map(|(h, _)| colour_json(h).0)
}

/// Within a space's 2025.10 ranges: RGB and XYZ components 0–1, Lab's and
/// LCh's lightness 0–100, Oklab's 0–1, a chroma at least 0.
fn in_range(w: &Wide) -> bool {
    let unit = |c: f64| (0.0..=1.0).contains(&c);
    match w.space {
        Space::Srgb
        | Space::SrgbLinear
        | Space::DisplayP3
        | Space::A98Rgb
        | Space::ProphotoRgb
        | Space::Rec2020
        | Space::XyzD50
        | Space::XyzD65 => w.c.iter().all(|&c| unit(c)),
        Space::Lab => (0.0..=100.0).contains(&w.c[0]),
        Space::Lch => (0.0..=100.0).contains(&w.c[0]) && w.c[1] >= 0.0,
        Space::Oklab => unit(w.c[0]),
        Space::Oklch => unit(w.c[0]) && w.c[1] >= 0.0,
        // A legacy colour is exported from its bytes, in sRGB.
        Space::DisplayP3Linear
        | Space::Rec2100Pq
        | Space::Rec2100Hlg
        | Space::Rec2100Linear
        | Space::Hsl
        | Space::Hwb => false,
    }
}

/// A colour as 2025.10's object, and whether it lost anything: its own
/// space where DTCG has it and its components fit, else Oklab, its
/// lightness clipped past 1 (an HDR colour).
fn colour_json(h: Half) -> (Value, bool) {
    let hex = h.clip()[..7].to_string();
    let mut w = rendered(h);
    let mut lossy = false;
    if !in_range(&w) {
        let [l, a, b] = exact_color::linear_to_oklab(w.linear_srgb());
        lossy = l > 1.0;
        w = Wide {
            space: Space::Oklab,
            c: [l.clamp(0.0, 1.0), a, b],
            alpha: w.alpha,
            missing: [false; 4],
        };
    }
    if matches!(w.space, Space::Lch | Space::Oklch) {
        w.c[2] = w.c[2].rem_euclid(360.0);
    }
    let mut obj = Map::new();
    obj.insert("colorSpace".into(), json!(w.space.name()));
    obj.insert("components".into(), json!(w.c));
    if w.alpha < 1.0 {
        obj.insert("alpha".into(), json!(w.alpha));
    }
    obj.insert("hex".into(), json!(hex));
    (Value::Object(obj), lossy)
}

/// The colour a host renders for `h`: a wide one as the kernel reads its
/// CSS back, which clamps what an unclamped relative colour carries (a
/// negative chroma), as `Half::clip` does.
fn rendered(h: Half) -> Wide {
    match h {
        Half::Wide(w) => match exact_color::parse(&w.css()) {
            Some(Parsed::Wide(read)) => read,
            _ => w,
        },
        // Its 8-bit bytes and alpha byte, as the plan carries it (`#rrggbbaa`),
        // not the unquantised value.
        Half::Legacy(c, _) => {
            let mut w = Half::legacy(c).wide();
            w.alpha = (c.a * 255.0).round() / 255.0;
            w
        }
    }
}

/// Whether a colour object reads back as the colour a host renders for `h`
/// (DTCG's numbers are f64, so to a rounding).
fn reads_as(value: &Value, h: Half) -> bool {
    let Some(read) = colour(value).and_then(|c| exact_color::parse(&c)) else {
        return false;
    };
    let read = match read {
        Parsed::Legacy(c, _) => Half::legacy(c).wide(),
        Parsed::Wide(w) => w,
        _ => return false,
    };
    let want = rendered(h);
    let (a, b) = (read.linear_srgb(), want.linear_srgb());
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6) && (read.alpha - want.alpha).abs() < 1e-3
}

/// Put `token` at `name` in a token tree: dotted segments as groups, and a
/// name that is also a group (`surface` beside `surface.card`) at `$root`.
fn insert(tree: &mut Map<String, Value>, name: &str, group: bool, token: Value) {
    let segs: Vec<&str> = name.split('.').collect();
    let mut at = tree;
    for s in &segs[..segs.len() - 1] {
        at = at
            .entry((*s).to_string())
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .expect("a group");
    }
    let last = segs[segs.len() - 1].to_string();
    if group {
        at.entry(last)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .expect("a group")
            .insert("$root".into(), token);
    } else {
        at.insert(last, token);
    }
}

/// The export of a checked design: DTCG 2025.10 with the Resolver Module,
/// as pretty JSON. Refused where a context would be incomplete or a value
/// would not read back as the folded table has it.
pub fn dtcg(f: &Folding, vocab: &Vocab) -> Result<String, Vec<Diagnostic>> {
    let contexts = contexts(f);
    // A name another one continues (`a` beside `a.b`): each name's dotted
    // prefixes, read once.
    let groups: std::collections::HashSet<&str> = f
        .tokens
        .iter()
        .flat_map(|t| t.name.match_indices('.').map(|(i, _)| &t.name[..i]))
        .collect();
    let group = |name: &str| groups.contains(name);
    let mut errors = Vec::new();
    let mut map = Map::new();
    for c in &contexts {
        let mut tree = Map::new();
        let mut count = 0;
        for (checked, t) in f.tokens.iter().zip(&f.design.tokens) {
            // Every other kind as its DTCG type (stage 6 G).
            if checked.kind != crate::Kind::Color {
                let Some(w) = checked
                    .values
                    .get(c.tuple)
                    .and_then(|v| crate::export_kinds::written(v, c.dark, vocab))
                else {
                    errors.push(Diagnostic::new(
                        "forma-export",
                        format!(
                            "`{}` has no value DTCG writes in `{}`",
                            checked.name, c.name
                        ),
                        t.name.line,
                        t.name.col,
                    ));
                    continue;
                };
                let mut exact = w.exact;
                let text = source(f, t, &c.modes, c.dark).trim();
                if text != checked.values[c.tuple].css() {
                    exact.insert("source".into(), json!(text));
                }
                let mut token = Map::new();
                token.insert("$type".into(), json!(w.ty));
                token.insert("$value".into(), w.value);
                if !exact.is_empty() {
                    token.insert("$extensions".into(), json!({ "exact": exact }));
                }
                insert(
                    &mut tree,
                    &checked.name,
                    group(&checked.name),
                    Value::Object(token),
                );
                count += 1;
                continue;
            }
            let Some(folded) = checked.values.get(c.tuple).and_then(crate::Value::color) else {
                continue;
            };
            let Some((half, note)) = side(folded, c.dark, vocab) else {
                errors.push(Diagnostic::new(
                    "forma-export",
                    format!("`{}` has no colour in `{}`", checked.name, c.name),
                    t.name.line,
                    t.name.col,
                ));
                continue;
            };
            let (value, lossy) = colour_json(half);
            if !lossy && !reads_as(&value, half) {
                errors.push(Diagnostic::new(
                    "forma-export",
                    format!(
                        "`{}` in `{}` would not read back as `{}`",
                        checked.name,
                        c.name,
                        half.css()
                    ),
                    t.name.line,
                    t.name.col,
                ));
            }
            let mut exact = Map::new();
            let text = source(f, t, &c.modes, c.dark).trim();
            if exact_color::parse(text).is_none() {
                exact.insert("source".into(), json!(text));
            }
            if let Some((key, what)) = note {
                exact.insert(key.into(), json!(what));
            }
            if let Some(role) = &checked.role {
                exact.insert("overrides".into(), json!(role));
            }
            if lossy {
                exact.insert("lossy".into(), json!(half.css()));
            }
            let mut token = Map::new();
            token.insert("$type".into(), json!("color"));
            token.insert("$value".into(), value);
            if !exact.is_empty() {
                token.insert("$extensions".into(), json!({ "exact": exact }));
            }
            insert(
                &mut tree,
                &checked.name,
                group(&checked.name),
                Value::Object(token),
            );
            count += 1;
        }
        // Complete: every token in every context.
        if count != f.tokens.len() {
            errors.push(Diagnostic::new(
                "forma-export",
                format!(
                    "`{}` has {count} of the design's {} tokens",
                    c.name,
                    f.tokens.len()
                ),
                1,
                1,
            ));
        }
        map.insert(c.name.clone(), json!([crate::budget::tree(tree)?]));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let digest = serde_json::from_str::<Value>(&f.ir())
        .ok()
        .and_then(|ir| ir["digest"].as_str().map(str::to_string))
        .unwrap_or_default();
    let header = json!({
        "export": MARK,
        "design": f.design.name,
        "digest": digest,
        "conversions": CONVERSIONS,
        "axes": f.design.axes.iter().map(|a| json!({
            "name": a.name.value,
            "values": a.values,
            "under": a.under_dark.then_some("dark"),
        })).collect::<Vec<_>>(),
        "contexts": contexts.iter().map(|c| (c.name.clone(), json!({
            "modes": c.modes.iter().map(|(a, v)| (a.clone(), json!(v))).collect::<Map<_, _>>(),
            "scheme": if c.dark { "dark" } else { "light" },
        }))).collect::<Map<_, _>>(),
        "dials": f.design.dials.iter().zip(&f.dials).map(|(d, folded)| json!({
            "name": d.name.value,
            "kind": d.kind.name(),
            "source": d.value.value,
            "value": folded,
            "range": d.range.as_ref().map(|(lo, hi)| [lo, hi]),
        })).collect::<Vec<_>>(),
    });
    let description = format!(
        "The Forma design `{}` (LLP 1121 D14): one modifier, `mode`, whose contexts are the design's full tuples, each a complete set. Conversions: {}.",
        f.design.name,
        CONVERSIONS.join("; ")
    );
    let doc = json!({
        "name": f.design.name,
        "version": "2025.10",
        "description": description,
        "sets": { "exact": { "sources": [ { "$extensions": { "exact": header } } ] } },
        "modifiers": { "mode": { "contexts": map, "default": contexts[0].name } },
        "resolutionOrder": [ { "$ref": "#/sets/exact" }, { "$ref": "#/modifiers/mode" } ],
    });
    Ok(serde_json::to_string_pretty(&doc).expect("JSON") + "\n")
}

/// Whether `text` is a Forma DTCG export, which [`reimport`] reads: one
/// with its header, or a tool's copy with the export's shape.
pub fn is_own(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|doc| context_map(&doc).is_some())
}

/// The design digest an export names in its header.
pub fn digest(text: &str) -> Option<String> {
    let doc: Value = serde_json::from_str(text).ok()?;
    header(&doc)?["digest"].as_str().map(str::to_string)
}

/// A colour object as Forma writes it: its `hex` where that, and its alpha
/// in steps of a byte, are exactly what its sRGB components say (an 8-bit
/// colour, as a design writes one), else what the DTCG importer reads.
fn written_colour(value: &Value) -> Option<String> {
    let byte = |hex: &str, i: usize| {
        hex.get(1 + 2 * i..3 + 2 * i)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
    };
    let short = (|| {
        let hex = value["hex"]
            .as_str()
            .filter(|h| h.len() == 7 && h.is_ascii() && h.starts_with('#'))?;
        let parts = value["components"].as_array().filter(|p| p.len() == 3)?;
        let exact = value["colorSpace"] == "srgb"
            && parts.iter().enumerate().all(|(i, c)| {
                matches!((c.as_f64(), byte(hex, i)), (Some(c), Some(b)) if (c * 255.0 - f64::from(b)).abs() < 1e-6)
            });
        if !exact {
            return None;
        }
        match value.get("alpha").map(Value::as_f64) {
            None => Some(hex.to_ascii_lowercase()),
            Some(Some(a)) if a >= 1.0 => Some(hex.to_ascii_lowercase()),
            Some(Some(a)) if a >= 0.0 && (a * 255.0 - (a * 255.0).round()).abs() < 1e-6 => {
                Some(format!(
                    "{}{:02x}",
                    hex.to_ascii_lowercase(),
                    (a * 255.0).round() as u8
                ))
            }
            _ => None,
        }
    })();
    short.or_else(|| colour(value))
}

/// A colour value as the colour it reads as.
fn read(value: &Value) -> Option<Wide> {
    colour(value).and_then(|c| read_css(&c))
}

/// Two colour values the same: as written, or as the colours they read as
/// (a tool that drops `hex`, or prints the components again).
fn same(a: &Value, b: &Value) -> bool {
    a == b
        || matches!((read(a), read(b)), (Some(x), Some(y)) if alike(&x, &y))
        // Another kind's numbers by their value: a tool's `27` is `27.0`.
        || crate::export_kinds::alike(a, b)
}

/// The line of token `t` a tuple's side takes (`None` the default), as the
/// checker selects it: the `when` naming the most axes among those that
/// hold; for the light side of one naming an axis `under scheme=dark`, the
/// line without such axes.
pub(crate) fn branch(t: &Token, under: &[&str], modes: &Modes, dark: bool) -> Option<usize> {
    let select = |base: bool| {
        let holding = (0..t.whens.len()).filter(|&i| {
            let w = &t.whens[i];
            !(base && w.conds.iter().any(|(a, _)| under.contains(&a.as_str())))
                && w.conds.iter().all(|c| modes.contains(c))
        });
        let most = holding.clone().map(|i| t.whens[i].conds.len()).max()?;
        holding
            .into_iter()
            .find(|&i| t.whens[i].conds.len() == most)
    };
    let chosen = select(false);
    if !dark
        && chosen.is_some_and(|w| {
            t.whens[w]
                .conds
                .iter()
                .any(|(a, _)| under.contains(&a.as_str()))
        })
    {
        return select(true);
    }
    chosen
}

/// The two sides of a top-level `light-dark(a, b)`, as written.
fn sides_of(text: &str) -> Option<[String; 2]> {
    let inner = text.strip_prefix("light-dark(")?.strip_suffix(')')?;
    let mut depth = 0;
    for (i, c) in inner.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                return Some([
                    inner[..i].trim().to_string(),
                    inner[i + 1..].trim().to_string(),
                ])
            }
            _ => {}
        }
    }
    None
}
