//! A node's `:hover` and `:focus-visible` looks on the page (LLP 1121 D8), as one rule a state in the page's looks sheet, composed in
//! that order over the node's inline base, so rows a look doesn't name show
//! the base. They show at once (no transition: a look's colours snap, under
//! Reduce Motion too), and under the shell's pressed paint, which `:active`
//! lowers to (LLP 1061 D7, the input glue's important rule per painting node).

use super::*;
use exact_style_api::css::StyleProps;
const LOOK_HOVER: u8 = 1;
const LOOK_FOCUS_VISIBLE: u8 = 2;

/// Each look's declarations; a look with none is left out. `css` writes
/// them ([`crate::css::css_text`], or the JS target's relative form).
pub fn declarations(
    looks: &[(u8, StyleProps)],
    css: impl Fn(&StyleProps) -> String,
) -> Vec<(u8, String)> {
    (looks.iter())
        .map(|(state, look)| (*state, css(look)))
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

/// The element of view `id`.

/// Whether a node with `style` sets its own colour, which the colour above
/// it does not reach: written, not a clear and not a boundary's implied row.

/// What a mode or `color-scheme` boundary (LLP 1121 D7) that does not set
/// its own colour takes from above it, as `modes.js` finds it on the JS
/// target.

/// A boundary's attribute naming [`Above::from`].

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_compose_hover_then_focus_over_the_base() {
        let mut hover = StyleProps::default().with_rows(|rows| {
            rows.opacity = 0.5;
        });
        hover.mask.set(exact_style_api::StyleId::Opacity);
        let looks = [(LOOK_HOVER, hover.clone()), (LOOK_FOCUS_VISIBLE, hover)];
        let css = rules(
            "[data-view=\"4\"]",
            &declarations(&looks, |l| crate::css::css_text(l, &[]).0),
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
