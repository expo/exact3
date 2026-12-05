//! Pure `cssparser`-based CSS Grid track template parser (zero Taffy dependency; LLP 1210.000 D1).

use super::*;
use cssparser::{ParseError, Parser, ParserInput, Token};

pub struct ParsedTracks {
    pub(super) tracks: Vec<GridTrackComponent>,
    pub(super) line_names: Vec<Vec<String>>,
}

type CssErr<'i> = ParseError<'i, &'static str>;

pub fn tracks(text: &str, canonical: bool) -> Option<ParsedTracks> {
    if canonical {
        template::<true>(text)
    } else {
        template::<false>(text)
    }
}

fn template<const CANONICAL: bool>(text: &str) -> Option<ParsedTracks> {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    if parser
        .try_parse(|p| p.expect_ident_matching("none"))
        .is_ok()
    {
        parser.expect_exhausted().ok()?;
        return Some(ParsedTracks {
            tracks: Vec::new(),
            line_names: Vec::new(),
        });
    }
    let parsed = parse_track_list::<CANONICAL, true>(&mut parser).ok()?;
    parser.expect_exhausted().ok()?;
    Some(parsed)
}

fn parse_line_names<'i>(p: &mut Parser<'i, '_>) -> Vec<String> {
    p.try_parse(|p| -> Result<Vec<String>, CssErr<'i>> {
        p.expect_square_bracket_block()?;
        p.parse_nested_block(|inner| {
            let mut names = Vec::new();
            while !inner.is_exhausted() {
                let ident = inner.expect_ident()?;
                names.push(ident.as_ref().to_string());
            }
            Ok(names)
        })
    })
    .unwrap_or_default()
}

fn parse_track_list<'i, const CANONICAL: bool, const ALLOW_REPEAT: bool>(
    p: &mut Parser<'i, '_>,
) -> Result<ParsedTracks, CssErr<'i>> {
    let mut tracks = Vec::new();
    let mut line_names = vec![parse_line_names(p)];
    while !p.is_exhausted() {
        let comp = if ALLOW_REPEAT {
            parse_component::<CANONICAL>(p)?
        } else {
            GridTrackComponent::Single(parse_track::<CANONICAL>(p)?)
        };
        tracks.push(comp);
        line_names.push(parse_line_names(p));
    }
    if tracks.is_empty() {
        return Err(p.new_custom_error("empty track list"));
    }
    Ok(ParsedTracks { tracks, line_names })
}

fn parse_component<'i, const CANONICAL: bool>(
    p: &mut Parser<'i, '_>,
) -> Result<GridTrackComponent, CssErr<'i>> {
    if p.try_parse(|p| p.expect_function_matching("repeat"))
        .is_ok()
    {
        return p.parse_nested_block(|inner| {
            let count = if inner
                .try_parse(|q| q.expect_ident_matching("auto-fill"))
                .is_ok()
            {
                GridRepeatCount::AutoFill
            } else if inner
                .try_parse(|q| q.expect_ident_matching("auto-fit"))
                .is_ok()
            {
                GridRepeatCount::AutoFit
            } else {
                let n = inner.expect_integer()?;
                if n <= 0 || n > u16::MAX as i32 {
                    return Err(inner.new_custom_error("invalid repeat count"));
                }
                GridRepeatCount::Count(n as u16)
            };
            inner.expect_comma()?;
            let list = parse_track_list::<CANONICAL, false>(inner)?;
            let inner_tracks = list
                .tracks
                .into_iter()
                .map(|c| match c {
                    GridTrackComponent::Single(t) => t,
                    GridTrackComponent::Repeat(_) => unreachable!(),
                })
                .collect();
            Ok(GridTrackComponent::Repeat(GridRepeat {
                count,
                tracks: inner_tracks,
                line_names: list.line_names,
            }))
        });
    }
    Ok(GridTrackComponent::Single(parse_track::<CANONICAL>(p)?))
}

fn parse_track<'i, const CANONICAL: bool>(p: &mut Parser<'i, '_>) -> Result<GridTrack, CssErr<'i>> {
    if p.try_parse(|p| p.expect_function_matching("minmax"))
        .is_ok()
    {
        return p.parse_nested_block(|inner| {
            let min = if let Ok(c) = inner.try_parse(calculation::<CANONICAL>) {
                GridTrackMin::Calc(c)
            } else {
                parse_min_track(inner)?
            };
            inner.expect_comma()?;
            let max = if let Ok(c) = inner.try_parse(calculation::<CANONICAL>) {
                GridTrackMax::Calc(c)
            } else {
                parse_max_track(inner)?
            };
            Ok(GridTrack::MinMax(min, max))
        });
    }
    if p.try_parse(|p| p.expect_function_matching("fit-content"))
        .is_ok()
    {
        return p.parse_nested_block(|inner| {
            let fc = parse_length_or_percent(inner)?;
            inner.expect_exhausted()?;
            Ok(GridTrack::FitContent(match fc {
                LenPct::Px(v) => GridFitContent::Points(v),
                LenPct::Pct(v) => GridFitContent::Percent(v),
            }))
        });
    }
    if let Ok(c) = p.try_parse(calculation::<CANONICAL>) {
        return Ok(GridTrack::Calc(c));
    }
    let tok = p.next()?.clone();
    match tok {
        Token::Ident(ref s) if s.eq_ignore_ascii_case("auto") => Ok(GridTrack::Auto),
        Token::Ident(ref s) if s.eq_ignore_ascii_case("min-content") => Ok(GridTrack::MinContent),
        Token::Ident(ref s) if s.eq_ignore_ascii_case("max-content") => Ok(GridTrack::MaxContent),
        Token::Dimension {
            value, ref unit, ..
        } if unit.eq_ignore_ascii_case("fr") => {
            if value >= 0.0 && value.is_finite() {
                Ok(GridTrack::Fr(value))
            } else {
                Err(p.new_custom_error("negative fr"))
            }
        }
        Token::Dimension {
            value, ref unit, ..
        } if unit.eq_ignore_ascii_case("px") => {
            if value >= 0.0 && value.is_finite() {
                Ok(GridTrack::Points(value))
            } else {
                Err(p.new_custom_error("negative px"))
            }
        }
        Token::Number { value, .. } if value == 0.0 => Ok(GridTrack::Points(0.0)),
        Token::Percentage { unit_value, .. } => {
            let pct = unit_value * 100.0;
            if pct >= 0.0 && pct.is_finite() {
                Ok(GridTrack::Percent(pct))
            } else {
                Err(p.new_custom_error("negative percentage"))
            }
        }
        _ => Err(p.new_custom_error("unsupported track")),
    }
}

enum LenPct {
    Px(f32),
    Pct(f32),
}

fn parse_length_or_percent<'i>(p: &mut Parser<'i, '_>) -> Result<LenPct, CssErr<'i>> {
    match p.next()?.clone() {
        Token::Dimension {
            value, ref unit, ..
        } if unit.eq_ignore_ascii_case("px") => {
            if value >= 0.0 && value.is_finite() {
                Ok(LenPct::Px(value))
            } else {
                Err(p.new_custom_error("negative px"))
            }
        }
        Token::Number { value, .. } if value == 0.0 => Ok(LenPct::Px(0.0)),
        Token::Percentage { unit_value, .. } => {
            let pct = unit_value * 100.0;
            if pct >= 0.0 && pct.is_finite() {
                Ok(LenPct::Pct(pct))
            } else {
                Err(p.new_custom_error("negative percentage"))
            }
        }
        _ => Err(p.new_custom_error("expected length or percentage")),
    }
}

fn parse_min_track<'i>(p: &mut Parser<'i, '_>) -> Result<GridTrackMin, CssErr<'i>> {
    match p.next()?.clone() {
        Token::Ident(ref s) if s.eq_ignore_ascii_case("auto") => Ok(GridTrackMin::Auto),
        Token::Ident(ref s) if s.eq_ignore_ascii_case("min-content") => {
            Ok(GridTrackMin::MinContent)
        }
        Token::Ident(ref s) if s.eq_ignore_ascii_case("max-content") => {
            Ok(GridTrackMin::MaxContent)
        }
        Token::Dimension {
            value, ref unit, ..
        } if unit.eq_ignore_ascii_case("px") => {
            if value >= 0.0 && value.is_finite() {
                Ok(GridTrackMin::Points(value))
            } else {
                Err(p.new_custom_error("negative px"))
            }
        }
        Token::Number { value, .. } if value == 0.0 => Ok(GridTrackMin::Points(0.0)),
        Token::Percentage { unit_value, .. } => {
            let pct = unit_value * 100.0;
            if pct >= 0.0 && pct.is_finite() {
                Ok(GridTrackMin::Percent(pct))
            } else {
                Err(p.new_custom_error("negative percentage"))
            }
        }
        _ => Err(p.new_custom_error("unsupported minimum")),
    }
}

fn parse_max_track<'i>(p: &mut Parser<'i, '_>) -> Result<GridTrackMax, CssErr<'i>> {
    match p.next()?.clone() {
        Token::Ident(ref s) if s.eq_ignore_ascii_case("auto") => Ok(GridTrackMax::Auto),
        Token::Ident(ref s) if s.eq_ignore_ascii_case("min-content") => {
            Ok(GridTrackMax::MinContent)
        }
        Token::Ident(ref s) if s.eq_ignore_ascii_case("max-content") => {
            Ok(GridTrackMax::MaxContent)
        }
        Token::Dimension {
            value, ref unit, ..
        } if unit.eq_ignore_ascii_case("fr") => {
            if value >= 0.0 && value.is_finite() {
                Ok(GridTrackMax::Fr(value))
            } else {
                Err(p.new_custom_error("negative fr"))
            }
        }
        Token::Dimension {
            value, ref unit, ..
        } if unit.eq_ignore_ascii_case("px") => {
            if value >= 0.0 && value.is_finite() {
                Ok(GridTrackMax::Points(value))
            } else {
                Err(p.new_custom_error("negative px"))
            }
        }
        Token::Number { value, .. } if value == 0.0 => Ok(GridTrackMax::Points(0.0)),
        Token::Percentage { unit_value, .. } => {
            let pct = unit_value * 100.0;
            if pct >= 0.0 && pct.is_finite() {
                Ok(GridTrackMax::Percent(pct))
            } else {
                Err(p.new_custom_error("negative percentage"))
            }
        }
        _ => Err(p.new_custom_error("unsupported maximum")),
    }
}

const MATH: [&str; 4] = ["calc", "min", "max", "clamp"];

fn calculation<'i, const CANONICAL: bool>(
    p: &mut Parser<'i, '_>,
) -> Result<Comparison, CssErr<'i>> {
    let start = p.position();
    let text = match p.next()?.clone() {
        Token::Dimension { unit, .. } if unit.eq_ignore_ascii_case("rem") => {
            format!("calc({})", p.slice_from(start).trim())
        }
        Token::Function(name) if MATH.iter().any(|m| name.eq_ignore_ascii_case(m)) => {
            p.parse_nested_block(|inner| {
                while inner.next_including_whitespace_and_comments().is_ok() {}
                Ok::<(), CssErr<'i>>(())
            })?;
            p.slice_from(start).to_string()
        }
        _ => return Err(p.new_custom_error("expected a length calculation")),
    };
    super::super::calc::grid(&text, CANONICAL)
        .ok_or_else(|| p.new_custom_error("expected a px, rem or % calculation"))
}
