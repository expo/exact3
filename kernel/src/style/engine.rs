//! Values lowered into the layout engine.
use super::floor::DimensionFloor as _;
use super::{
    Dimension, Env, GridFitContent, GridLine, GridPlacement, GridRepeatCount, GridTrack,
    GridTrackComponent, GridTrackMax, GridTrackMin, GridTracks, StyleProps,
};
use crate::generated::{GridAutoFlow, Overflow};
use crate::taffy::prelude::{
    auto, fit_content, fr, length, line, max_content, min_content, minmax, percent, span,
};
use crate::taffy::style::{
    GridPlacement as TaffyPlacement, GridTemplateComponent as TaffyComponent,
    GridTemplateRepetition as TaffyRepeat, MaxTrackSizingFunction, MinTrackSizingFunction,
    RepetitionCount as TaffyRepeatCount, TrackSizingFunction,
};

pub(super) fn rare(style: &StyleProps, env: &Env) -> crate::taffy::style::Rare {
    crate::taffy::style::RareStyle {
        grid_template_columns: taffy_components(&style.rare.grid_template_columns, env),
        grid_template_column_names: style.rare.grid_template_columns.line_names(),
        grid_template_rows: taffy_components(&style.rare.grid_template_rows, env),
        grid_template_row_names: style.rare.grid_template_rows.line_names(),
        grid_column: taffy_placement(&style.rare.grid_column),
        grid_row: taffy_placement(&style.rare.grid_row),
        ..crate::taffy::style::RareStyle::DEFAULT
    }
    .into()
}

fn taffy_components(tracks: &GridTracks, env: &Env) -> Vec<TaffyComponent<String>> {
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
        GridTrack::Calc(c) => Dimension::Compare(c).floor_lpa(env).into(),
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
        GridTrackMin::Calc(c) => Dimension::Compare(c).floor_lpa(env).into(),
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
        GridTrackMax::Calc(c) => Dimension::Compare(c).floor_lpa(env).into(),
        GridTrackMax::Auto => auto(),
        GridTrackMax::MinContent => min_content(),
        GridTrackMax::MaxContent => max_content(),
    }
}

fn taffy_placement(
    placement: &GridPlacement,
) -> crate::taffy::geometry::Line<TaffyPlacement<String>> {
    #[cfg(target_arch = "wasm32")]
    return {
        let _ = placement;
        crate::taffy::geometry::Line {
            start: TaffyPlacement::Auto,
            end: TaffyPlacement::Auto,
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    crate::taffy::geometry::Line {
        start: grid_line(&placement.start),
        end: grid_line(&placement.end),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn grid_line(value: &GridLine) -> TaffyPlacement<String> {
    match value {
        GridLine::Auto => TaffyPlacement::Auto,
        GridLine::Line(i) => line(*i),
        GridLine::NamedLine(name, i) => TaffyPlacement::NamedLine(name.clone(), *i),
        GridLine::Span(n) => span(*n),
        GridLine::NamedSpan(name, n) => TaffyPlacement::NamedSpan(name.clone(), *n),
    }
}

pub(super) fn overflow(v: Overflow) -> crate::taffy::style::Overflow {
    match v {
        Overflow::Visible => crate::taffy::style::Overflow::Visible,
        Overflow::Hidden => crate::taffy::style::Overflow::Hidden,
        Overflow::Clip => crate::taffy::style::Overflow::Clip,
        Overflow::Scroll | Overflow::Auto => crate::taffy::style::Overflow::Scroll,
    }
}

pub(super) fn grid_auto_flow(v: GridAutoFlow) -> crate::taffy::style::GridAutoFlow {
    match v {
        GridAutoFlow::Row => crate::taffy::style::GridAutoFlow::Row,
        GridAutoFlow::Column => crate::taffy::style::GridAutoFlow::Column,
        GridAutoFlow::Dense | GridAutoFlow::RowDense => crate::taffy::style::GridAutoFlow::RowDense,
        GridAutoFlow::ColumnDense => crate::taffy::style::GridAutoFlow::ColumnDense,
    }
}
