//! Lower the current engine's canonical grid syntax to the core solver's track recipes.
use exact_core::layout_seam::{LayoutDriver, LayoutDriverFactory, GRID_TRACK_LIMIT};
use exact_core_layout::templates::{install, Breadth, Track};
use exact_plan::Plan;

pub fn tracks(text: &str) -> Option<Vec<Track>> {
    let tracks = exact_kernel::style::GridTracks::parse(text)?;
    if tracks.css() == "none" {
        return Some(Vec::new());
    }
    let mut result = Vec::new();
    lower(tracks.css(), &mut result)?;
    Some(result)
}

fn lower(text: &str, result: &mut Vec<Track>) -> Option<()> {
    let mut start = 0;
    let mut depth = 0;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ' ' if depth == 0 => {
                let word = &text[start..i];
                start = i + 1;
                if !word.is_empty() {
                    let free = GRID_TRACK_LIMIT.checked_sub(result.len())?;
                    if free == 0 {
                        return None;
                    }
                    if let Some(args) = function(word, "repeat(") {
                        let (count, inner) = args.split_once(',')?;
                        let count = count.parse::<usize>().ok()?;
                        let mut group = Vec::new();
                        lower(inner.trim(), &mut group)?;
                        if count.checked_mul(group.len())? > free {
                            return None;
                        }
                        for _ in 0..count {
                            result.extend_from_slice(&group);
                        }
                    } else {
                        result.push(track(word)?);
                    }
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn function<'a>(word: &'a str, prefix: &str) -> Option<&'a str> {
    word.strip_prefix(prefix)?.strip_suffix(')')
}

fn track(word: &str) -> Option<Track> {
    if let Some(args) = function(word, "minmax(") {
        let (min, max) = args.split_once(',')?;
        return Some(Track::MinMax(breadth(min.trim())?, breadth(max.trim())?));
    }
    if let Some(args) = function(word, "fit-content(") {
        return Some(Track::Size(match breadth(args.trim())? {
            Breadth::Px(n) => Breadth::FitPx(n),
            Breadth::Percent(n) => Breadth::FitPercent(n),
            _ => return None,
        }));
    }
    breadth(word).map(Track::Size)
}

fn breadth(word: &str) -> Option<Breadth> {
    let number = |word: &str| {
        word.parse::<f32>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.)
    };
    Some(match word {
        "auto" => Breadth::Auto,
        "min-content" => Breadth::MinContent,
        "max-content" => Breadth::MaxContent,
        "0" => Breadth::Px(0.),
        w if w.ends_with("fr") => Breadth::Fr(number(w.strip_suffix("fr")?)?),
        w if w.ends_with("px") => Breadth::Px(number(w.strip_suffix("px")?)?),
        w if w.ends_with('%') => {
            let percent = number(w.strip_suffix('%')?)?;
            let units = (f64::from(percent) * 100.).round();
            if units > f64::from(i32::MAX) || (units / 100.) as f32 != percent {
                return None;
            }
            Breadth::Percent(units as i32)
        }
        _ => return None,
    })
}

pub const LINK: super::GridLink = super::GridLink {
    configure,
    columns: |word| tracks(word).map(|t| t.len()),
};

pub const TERMINAL_LINK: super::GridLink = super::GridLink {
    configure: configure_terminal,
    columns: |word| tracks(word).map(|t| t.len()),
};

fn configure_with(
    plan: &Plan,
    factory: LayoutDriverFactory,
    installer: fn(
        LayoutDriverFactory,
        std::collections::BTreeMap<u32, Vec<Track>>,
    ) -> Result<Box<dyn LayoutDriver>, String>,
) -> Result<Box<dyn LayoutDriver>, String> {
    let rows = super::grid_literals(plan)
        .map(|(id, word)| {
            let tracks = tracks(word).ok_or("unsupported grid-template-columns value")?;
            Ok((id, tracks))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
    if rows.is_empty() {
        return Ok(factory());
    }
    installer(factory, rows)
}

fn configure(plan: &Plan, factory: LayoutDriverFactory) -> Result<Box<dyn LayoutDriver>, String> {
    configure_with(plan, factory, install)
}

fn configure_terminal(
    plan: &Plan,
    factory: LayoutDriverFactory,
) -> Result<Box<dyn LayoutDriver>, String> {
    configure_with(
        plan,
        factory,
        exact_core_layout::terminal::install_grid_templates,
    )
}
