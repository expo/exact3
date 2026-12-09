//! A node's `:hover` and `:focus-visible` looks on the page (LLP 1121 D8), as one rule a state in the page's looks sheet, composed in
//! that order over the node's inline base, so rows a look doesn't name show
//! the base. They show at once (no transition: a look's colours snap, under
//! Reduce Motion too), and under the shell's pressed paint, which `:active`
//! lowers to (LLP 1061 D7, the input glue's important rule per painting node).

use super::*;
use exact_kernel::{StyleId, StyleProps, LOOK_HOVER};

/// A node's press as its looks hold it (LLP 1061 D7): its own resting
/// `scale`, which the press's factor `--exact-press` (the node's own, a
/// computed one and 1 included) holds at `:active`'s scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    rest: f32,
}

impl Press {
    /// The press of a node that writes one, or whose binding writes it
    /// (`bound`: a computed `:active` `scale`, which a static style leaves
    /// out); `None` for any other node.
    pub fn of(style: &StyleProps, bound: bool) -> Option<Self> {
        (bound || style.mask.has(StyleId::PressScale)).then_some(Self { rest: style.scale })
    }

    /// A look's `scale`, `look`, under the press: the line from `look` to the
    /// held scale (the rest times `--exact-press`) at the input glue's press
    /// progress Q, over the factor F that [`rules`] multiplies it by, as the
    /// node's own rule does. Pressed, the node holds `:active`'s scale over
    /// the look's as over its own, a held scale equal to the rest included,
    /// and released it shows the look's.
    fn scale(self, look: f32) -> String {
        let (l, r) = (crate::css::num(look), crate::css::num(self.rest));
        let (p, q, f) = (
            "var(--exact-press,1)",
            "var(--exact-press-progress,0)",
            "var(--exact-press-factor,1)",
        );
        format!("scale:calc(({l} + ({r} * {p} - {l}) * {q}) / {f});")
    }
}

/// Each look's declarations; a look with none is left out. `css` writes
/// them ([`crate::css::css_text`], or the JS target's relative form);
/// `press` is the node's ([`Press::of`]), which a look's `scale` holds.
pub fn declarations(
    looks: &[(u8, StyleProps)],
    press: Option<Press>,
    css: impl Fn(&StyleProps) -> String,
) -> Vec<(u8, String)> {
    (looks.iter())
        .map(
            |(state, look)| match press.filter(|_| look.mask.has(StyleId::Scale)) {
                Some(press) => {
                    let mut rest = look.clone();
                    rest.mask.clear(StyleId::Scale);
                    rest.written.clear(StyleId::Scale);
                    (*state, css(&rest) + &press.scale(look.scale))
                }
                None => (*state, css(look)),
            },
        )
        .filter(|(_, css)| !css.is_empty())
        .collect()
}

/// The looks' [`declarations`] for the element `at` selects, as page rules,
/// empty for none: `:hover` (where a pointer hovers and the last one used
/// was no finger, the input glue's `data-exact-input`), then
/// `:focus-visible`, the last winning, each also where it is held; a
/// disabled node takes none.
pub fn rules(at: &str, looks: &[(u8, String)]) -> String {
    let mut out = String::new();
    for (state, css) in looks {
        let (shadow, own): (Vec<_>, Vec<_>) = css
            .split_terminator(';')
            .partition(|row| row.trim_start().starts_with("box-shadow:"));
        let mut rows: String = own.into_iter()
            .map(|row| match row.strip_prefix("scale:") {
                Some(scale) => format!("--exact-scale:{scale}!important;scale:calc(var(--exact-scale,1) * var(--exact-press-factor,1))!important;"),
                None => format!("{row}!important;"),
            })
            .collect();
        // A hover look is the whole hover, as `:active` is the whole press: it
        // replaces the neutral look's unsaid wash on this node, and a bar
        // button's dim (neutral.css, LLP 1129), and no image of the author's.
        if *state == LOOK_HOVER {
            rows.push_str("--exact-hover-wash:none!important;--exact-hover-dim:1!important;");
        }
        holding(&mut out, *state, at, &rows, str::to_string);
        if !shadow.is_empty() {
            // A grouped section owns the state, including hover over its
            // header, but casts on the card. `each` may wrap the section.
            let section =
                ":where(:is([data-liststyle],[data-liststyle]>[data-exact-list-item])>section)";
            let rows = shadow
                .iter()
                .map(|row| format!("{row}!important;"))
                .collect::<String>();
            holding(&mut out, *state, at, &rows, |owner| {
                format!("{owner}:not({section}),{owner}{section}>div")
            });
        }
    }
    out
}

/// How many looks, nearest first, whose colour reaches a boundary `modes.js`
/// names by position (`data-x-lc="1:M 2:N"`); one further out takes the last.
pub const LOOK_DEPTH: usize = 3;

/// A selector, for [`colour_below`], of the boundaries under a holder that
/// the JS target marks with look set `set` (`modes.js`, `data-x-lc`). A
/// nearer position repeats its attribute more, so the nearest look that
/// holds wins, as CSS inheritance would have it.
pub fn marked(set: usize) -> impl Fn(&str) -> String {
    let below: Vec<String> = (1..=LOOK_DEPTH)
        .map(|k| format!("[data-x-lc~=\"{k}:{set}\"]").repeat(LOOK_DEPTH + 1 - k))
        .collect();
    move |holder| {
        (below.iter())
            .map(|b| format!(":where({holder}) {b}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Each look's `color` as page rules, in [`rules`]' order, on the
/// boundaries that `below` selects under the holder `at` selects; `below`
/// takes the holder's selector while the state holds. Empty for none. A mode
/// or `color-scheme` boundary that does not set its own colour writes an
/// inherited token colour again on itself, in its own modes (LLP 1121 D7),
/// which would stop the look's; a rule on the boundary gives it the look's
/// colour, which its subtree inherits. The holder is in `:where()`, so the
/// boundary's own look wins.
pub fn colour_below(at: &str, looks: &[(u8, String)], below: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    for (state, css) in looks {
        let row = (css.split_terminator(';')).find(|row| row.trim_start().starts_with("color:"));
        if let Some(row) = row {
            holding(&mut out, *state, at, &format!("{row}!important;"), &below);
        }
    }
    out
}

/// `rows` as look `state`'s rule on what `selector` makes of each selector
/// of the element `at` selects while the state holds (that selector itself,
/// for the element's own rule).
fn holding(out: &mut String, state: u8, at: &str, rows: &str, selector: impl Fn(&str) -> String) {
    // A disabled box says `disabled` (a bool's text; none, or "false", is enabled).
    let on = ":not(:disabled,[disabled]:not([disabled=\"false\"]))";
    match state {
        // A held state (LLP 1122 D8, `data-exact-held`) is the state's own
        // rule, whatever the pointer (the input glue's `hold`).
        LOOK_HOVER => write!(
            out,
            "@media (any-hover:hover){{{}{{{rows}}}}}{}{{{rows}}}",
            selector(&format!(
                ":where(html:not([data-exact-input=touch])) {at}:hover{on}"
            )),
            selector(&format!("{at}[data-exact-held~=hover]{on}")),
        ),
        _ => write!(
            out,
            "{},{}{{{rows}}}",
            selector(&format!("{at}:focus-visible{on}")),
            selector(&format!("{at}[data-exact-held~=focus-visible]{on}")),
        ),
    }
    .expect("a String");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text`'s value, its `var()`s resolved by `var` and its `calc()`s
    /// evaluated: numbers, `+ - * /` and brackets.
    fn value(text: &str, var: &dyn Fn(&str) -> Option<String>) -> f32 {
        let mut text = text.replace("calc(", "(");
        while let Some(at) = text.find("var(") {
            let end = at + text[at..].find(')').expect("a closed var()");
            let (name, fallback) = text[at + 4..end].split_once(',').expect("a fallback");
            let v = value(&var(name).unwrap_or_else(|| fallback.into()), var);
            text.replace_range(at..=end, &v.to_string());
        }
        let tokens: Vec<String> = text
            .replace('(', " ( ")
            .replace(')', " ) ")
            .split_whitespace()
            .map(str::to_string)
            .collect();
        fn sum(t: &[String], i: &mut usize) -> f32 {
            let mut v = product(t, i);
            while let Some(op @ ("+" | "-")) = t.get(*i).map(String::as_str) {
                *i += 1;
                let r = product(t, i);
                v = if op == "+" { v + r } else { v - r };
            }
            v
        }
        fn product(t: &[String], i: &mut usize) -> f32 {
            let mut v = atom(t, i);
            while let Some(op @ ("*" | "/")) = t.get(*i).map(String::as_str) {
                *i += 1;
                let r = atom(t, i);
                v = if op == "*" { v * r } else { v / r };
            }
            v
        }
        fn atom(t: &[String], i: &mut usize) -> f32 {
            *i += 1;
            if t[*i - 1] != "(" {
                return t[*i - 1].parse().unwrap_or_else(|_| panic!("{t:?} at {i}"));
            }
            let v = sum(t, i);
            assert_eq!(t[*i], ")", "{t:?}");
            *i += 1;
            v
        }
        let mut i = 0;
        let v = sum(&tokens, &mut i);
        assert_eq!(i, tokens.len(), "{tokens:?}");
        v
    }

    /// The `scale` the node shows: its inline `style` and, `hovered`, its
    /// hover rule from `rules`, with the press glue's progress at `q` and
    /// `--exact-press-factor` where the same ease has it, 1 + (P - 1) Q for
    /// the node's own press P. An important inline row wins over an
    /// important rule's, and an important row over a normal one.
    fn shown(style: &str, rules: &str, hovered: bool, q: f32) -> f32 {
        let rows = |text: &str| -> Vec<(String, String, bool)> {
            (text.split_terminator(';'))
                .map(|row| {
                    let (name, v) = row.split_once(':').expect("a row");
                    let (v, important) = match v.strip_suffix("!important") {
                        Some(v) => (v, true),
                        None => (v, false),
                    };
                    (name.trim().into(), v.trim().into(), important)
                })
                .collect()
        };
        let held = "[data-exact-held~=hover]";
        let look = &rules[rules.find(held).expect("the hover rule")..];
        let look = &look[look.find('{').unwrap() + 1..look.find('}').unwrap()];
        let (inline, look) = (rows(style), if hovered { rows(look) } else { Vec::new() });
        let p = (inline.iter())
            .find(|(n, ..)| n == "--exact-press")
            .map_or(1.0, |(_, v, _)| value(v, &|_| None));
        let winner = |name: &str| -> Option<String> {
            if name == "--exact-press-factor" {
                return Some((1.0 + (p - 1.0) * q).to_string());
            }
            if name == "--exact-press-progress" {
                return Some(q.to_string());
            }
            let of = |rows: &[(String, String, bool)], important: bool| {
                (rows.iter().rev())
                    .find(|(n, _, i)| n == name && *i == important)
                    .map(|(_, v, _)| v.clone())
            };
            of(&inline, true)
                .or_else(|| of(&look, true))
                .or_else(|| of(&inline, false))
        };
        fn resolve(name: &str, winner: &dyn Fn(&str) -> Option<String>) -> Option<String> {
            let v = winner(name)?;
            Some(value(&v, &|n| resolve(n, winner)).to_string())
        }
        value(&winner("scale").expect("a scale"), &|n| resolve(n, &winner))
    }

    /// LLP 1061 D7: `:active`'s `scale` is the scale held, over a `:hover`
    /// `scale` as over the node's own, whatever the factor: `scale=2`,
    /// `:hover scale=3` and `:active scale=0.5` (a factor of 0.25), or
    /// `:active scale=2` (a factor of 1), shows 2 at rest, 3 hovered, the held
    /// scale pressed while hovered, 3 released while hovered, and 2 at rest;
    /// and the held scale pressed while the pointer leaves or enters.
    #[test]
    fn a_hovered_press_holds_its_scale_and_releases_to_the_hovers() {
        let mut hover = StyleProps::default().with_rows(|rows| rows.scale = 3.0);
        hover.mask.set(StyleId::Scale);
        let looks = [(LOOK_HOVER, hover)];
        let at = "[data-view=\"4\"]";
        let close = |got: &[f32], want: &[f32]| {
            got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-5)
        };
        for (factor, held) in [(0.25, 0.5), (1.0, 2.0)] {
            let mut base = StyleProps::default().with_rows(|rows| {
                rows.scale = 2.0;
                rows.press_scale = factor;
            });
            base.mask.set(StyleId::Scale);
            base.mask.set(StyleId::PressScale);
            let style = crate::css::css_text(&base, &[]).0;
            let press = Press::of(&base, false);
            assert_eq!(press, Some(Press { rest: 2.0 }));
            let sequence = |press: Option<Press>| {
                let rules = rules(
                    at,
                    &declarations(&looks, press, |l| crate::css::css_text(l, &[]).0),
                );
                [
                    (false, 0.0),
                    (true, 0.0),
                    (true, 1.0),
                    (true, 0.0),
                    (false, 0.0),
                ]
                .map(|(hovered, q)| shown(&style, &rules, hovered, q))
            };
            let want = [2.0, 3.0, held, 3.0, 2.0];
            let got = sequence(press);
            assert!(close(&got, &want), "{factor}: {got:?}");
            let rules = rules(
                at,
                &declarations(&looks, press, |l| crate::css::css_text(l, &[]).0),
            );
            for hovered in [false, true] {
                let v = shown(&style, &rules, hovered, 1.0);
                assert!(
                    (v - held).abs() < 1e-5,
                    "{factor}, pressed, hovered {hovered}: {v}"
                );
            }
            // Halfway through the glue's ease the hovered node is halfway
            // from the look's scale to the held one, as the unhovered node is
            // from its own.
            let half = shown(&style, &rules, true, 0.5);
            assert!((half - (3.0 + held) / 2.0).abs() < 1e-5, "{factor}: {half}");
            let half = shown(&style, &rules, false, 0.5);
            assert!((half - (2.0 + held) / 2.0).abs() < 1e-5, "{factor}: {half}");
            // Seed: the look's own `--exact-scale` under the press's factor,
            // as before, holds the look times the factor pressed while
            // hovered (0.75, or 3); the check refuses it.
            let seeded = sequence(None);
            assert!(!close(&seeded, &want), "{factor}: {seeded:?}");
            assert!((seeded[2] - 3.0 * factor).abs() < 1e-5, "{seeded:?}");
        }
        // A computed `:active scale` over a rest of 1: the page's
        // `--exact-press` is the binding's, written after the look's rule,
        // and the look holds whatever it is.
        let mut base = StyleProps::default().with_rows(|rows| rows.press_scale = 0.75);
        base.mask.set(StyleId::PressScale);
        let rules = rules(
            at,
            &declarations(&looks, Press::of(&base, false), |l| {
                crate::css::css_text(l, &[]).0
            }),
        );
        let built = crate::css::css_text(&base, &[]).0;
        assert!(built.contains("--exact-press:0.75;"), "{built}");
        let style = built.replace("--exact-press:0.75;", "--exact-press:0.5;");
        let got = [
            (false, 0.0),
            (true, 0.0),
            (true, 1.0),
            (true, 0.0),
            (false, 0.0),
            (false, 1.0),
        ]
        .map(|(hovered, q)| shown(&style, &rules, hovered, q));
        assert!(close(&got, &[1.0, 3.0, 0.5, 3.0, 1.0, 0.5]), "{got:?}");
        // A node with no press keeps the look's rule as it was.
        assert_eq!(
            declarations(&looks, None, |l| crate::css::css_text(l, &[]).0),
            [(LOOK_HOVER, "scale:3;".to_string())]
        );
    }

    #[test]
    fn looks_compose_hover_then_focus_over_the_base() {
        let mut hover = StyleProps::default().with_rows(|rows| {
            rows.opacity = 0.5;
        });
        hover.mask.set(exact_kernel::StyleId::Opacity);
        let looks = [
            (LOOK_HOVER, hover.clone()),
            (exact_kernel::LOOK_FOCUS_VISIBLE, hover),
        ];
        let css = rules(
            "[data-view=\"4\"]",
            &declarations(&looks, None, |l| crate::css::css_text(l, &[]).0),
        );
        let at = |s: &str| css.find(s).unwrap_or_else(|| panic!("{s} in {css}"));
        assert!(at(":hover") < at("[data-exact-held~=hover]"), "{css}");
        assert!(
            at("[data-exact-held~=hover]") < at(":focus-visible"),
            "{css}"
        );
        assert!(
            css.contains("[data-exact-held~=focus-visible]"),
            "a held state's rule: {css}"
        );
        assert!(css.contains("opacity:0.5!important"), "{css}");
        assert_eq!(
            css.matches("--exact-hover-wash:none!important;--exact-hover-dim:1!important").count(),
            2,
            "the hover replaces the unsaid wash and a bar button's dim, held too, and the focus does not: {css}"
        );
        assert!(
            !css.contains("transition"),
            "the rules add no transition: {css}"
        );
        assert!(rules("x", &[]).is_empty(), "no looks, no rule");
    }
}
