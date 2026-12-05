//! Re-exported from `exact-style-api::css::grid`, with Taffy lowering kept local to kernel.
use super::Env;
use crate::style::Dimension;
pub use exact_style_api::css::grid::*;
use taffy::prelude::{auto, fit_content, fr, length, max_content, min_content, minmax, percent};
use taffy::style::{
    GridPlacement as TaffyPlacement, GridTemplateComponent as TaffyComponent,
    GridTemplateRepetition as TaffyRepeat, MaxTrackSizingFunction, MinTrackSizingFunction,
    RepetitionCount as TaffyRepeatCount, TrackSizingFunction,
};

pub(crate) fn taffy_components(tracks: &GridTracks, env: &Env) -> Vec<TaffyComponent<String>> {
    #[cfg(target_arch = "wasm32")]
    return {
        let _ = (tracks, env);
        Vec::new()
    };
    #[cfg(not(target_arch = "wasm32"))]
    tracks
        .components()
        .iter()
        .map(|c| component_to_taffy(c, env))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn component_to_taffy(value: &GridTrackComponent, env: &Env) -> TaffyComponent<String> {
    match value {
        GridTrackComponent::Single(track) => {
            TaffyComponent::Single(track_to_taffy(track.clone(), env))
        }
        GridTrackComponent::Repeat(repeat) => TaffyComponent::Repeat(TaffyRepeat {
            count: match repeat.count {
                GridRepeatCount::Count(n) => TaffyRepeatCount::Count(n),
                GridRepeatCount::AutoFill => TaffyRepeatCount::AutoFill,
                GridRepeatCount::AutoFit => TaffyRepeatCount::AutoFit,
            },
            tracks: repeat
                .tracks
                .iter()
                .map(|t| track_to_taffy(t.clone(), env))
                .collect(),
            line_names: repeat.line_names.clone(),
        }),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn track_to_taffy(value: GridTrack, env: &Env) -> TrackSizingFunction {
    match value {
        GridTrack::Fr(v) => fr(v),
        GridTrack::Points(v) => length(v),
        GridTrack::Percent(v) => percent(v / 100.0),
        GridTrack::Calc(c) => crate::style::floor::floor_lpa(&Dimension::Compare(c), env).into(),
        GridTrack::Auto => auto(),
        GridTrack::MinContent => min_content(),
        GridTrack::MaxContent => max_content(),
        GridTrack::FitContent(GridFitContent::Points(v)) => fit_content(length(v)),
        GridTrack::FitContent(GridFitContent::Percent(v)) => fit_content(percent(v / 100.0)),
        GridTrack::MinMax(min, max) => minmax(min_track(min, env), max_track(max, env)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn min_track(value: GridTrackMin, env: &Env) -> MinTrackSizingFunction {
    match value {
        GridTrackMin::Points(v) => length(v),
        GridTrackMin::Percent(v) => percent(v / 100.0),
        GridTrackMin::Calc(c) => crate::style::floor::floor_lpa(&Dimension::Compare(c), env).into(),
        GridTrackMin::Auto => auto(),
        GridTrackMin::MinContent => min_content(),
        GridTrackMin::MaxContent => max_content(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn max_track(value: GridTrackMax, env: &Env) -> MaxTrackSizingFunction {
    match value {
        GridTrackMax::Fr(v) => fr(v),
        GridTrackMax::Points(v) => length(v),
        GridTrackMax::Percent(v) => percent(v / 100.0),
        GridTrackMax::Calc(c) => crate::style::floor::floor_lpa(&Dimension::Compare(c), env).into(),
        GridTrackMax::Auto => auto(),
        GridTrackMax::MinContent => min_content(),
        GridTrackMax::MaxContent => max_content(),
    }
}

pub(crate) fn taffy_placement(p: &GridPlacement) -> taffy::geometry::Line<TaffyPlacement<String>> {
    #[cfg(target_arch = "wasm32")]
    return {
        let _ = p;
        taffy::geometry::Line {
            start: TaffyPlacement::Auto,
            end: TaffyPlacement::Auto,
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (start, end) = p.start_end();
        taffy::geometry::Line {
            start: grid_line(start),
            end: grid_line(end),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn grid_line(value: &GridLine) -> TaffyPlacement<String> {
    match value {
        GridLine::Auto => TaffyPlacement::Auto,
        GridLine::Line(line) => TaffyPlacement::Line((*line).into()),
        GridLine::NamedLine(name, i) => TaffyPlacement::NamedLine(name.clone(), *i),
        GridLine::Span(span) => TaffyPlacement::Span(*span),
        GridLine::NamedSpan(name, n) => TaffyPlacement::NamedSpan(name.clone(), *n),
    }
}
