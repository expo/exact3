//! CSS Grid track list parser over `cssparser`, independent of `taffy`.

use super::*;
use cssparser::{BasicParseErrorKind, ParseError, Parser, ParserInput, Token};

type CssResult<'i, T> = Result<T, ParseError<'i, &'static str>>;

pub(super) struct ParsedTracks {
    pub(super) tracks: Vec<GridTrackComponent>,
    pub(super) line_names: Vec<Vec<String>>,
}

pub(super) fn tracks(text: &str, canonical: bool) -> Option<ParsedTracks> {
    if canonical {
        template::<true>(text)
    } else {
        template::<false>(text)
    }
}

fn template<const CANONICAL: bool>(text: &str) -> Option<ParsedTracks> {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    parser
        .parse_entirely(|p| parse_track_list(p, parse_component::<CANONICAL>))
        .ok()
        .map(|(tracks, line_names)| ParsedTracks { tracks, line_names })
}

fn try_parse_line_names<'i>(parser: &mut Parser<'i, '_>) -> CssResult<'i, Vec<String>> {
    parser.try_parse(|parser| {
        parser.expect_square_bracket_block()?;
        parser.parse_nested_block(|parser| {
            let mut line_names = Vec::new();
            while !parser.is_exhausted() {
                line_names.push(parser.expect_ident_cloned()?.as_ref().to_owned());
            }
            Ok(line_names)
        })
    })
}

fn parse_track_list<'i, T>(
    parser: &mut Parser<'i, '_>,
    mut item: impl FnMut(&mut Parser<'i, '_>) -> CssResult<'i, T>,
) -> CssResult<'i, (Vec<T>, Vec<Vec<String>>)> {
    let mut tracks = Vec::new();
    let mut line_names = vec![try_parse_line_names(parser).unwrap_or_default()];
    while !parser.is_exhausted() {
        tracks.push(item(parser)?);
        line_names.push(try_parse_line_names(parser).unwrap_or_default());
    }
    if tracks.is_empty() {
        return Err(parser.new_error(BasicParseErrorKind::EndOfInput));
    }
    Ok((tracks, line_names))
}

fn parse_repeat_count<'i>(parser: &mut Parser<'i, '_>) -> CssResult<'i, GridRepeatCount> {
    match parser.next()?.clone() {
        Token::Number {
            int_value: Some(value),
            ..
        } if value.is_positive() => Ok(GridRepeatCount::Count(
            value.clamp(u16::MIN as i32, u16::MAX as i32) as u16,
        )),
        Token::Ident(ident) if ident.eq_ignore_ascii_case("auto-fit") => {
            Ok(GridRepeatCount::AutoFit)
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("auto-fill") => {
            Ok(GridRepeatCount::AutoFill)
        }
        token => Err(parser.new_unexpected_token_error(token)),
    }
}

fn parse_component<'i, const CANONICAL: bool>(
    parser: &mut Parser<'i, '_>,
) -> CssResult<'i, GridTrackComponent> {
    if parser
        .try_parse(|p| p.expect_function_matching("repeat"))
        .is_ok()
    {
        return parser.parse_nested_block(|p| {
            let count = parse_repeat_count(p)?;
            p.expect_comma()?;
            let (tracks, line_names) = parse_track_list(p, parse_track::<CANONICAL>)?;
            Ok(GridTrackComponent::Repeat(GridRepeat {
                count,
                tracks,
                line_names,
            }))
        });
    }
    parse_track::<CANONICAL>(parser).map(GridTrackComponent::Single)
}

fn parse_min<'i, const CANONICAL: bool>(
    parser: &mut Parser<'i, '_>,
) -> CssResult<'i, GridTrackMin> {
    if let Ok(c) = parser.try_parse(calculation::<CANONICAL>) {
        return Ok(GridTrackMin::Calc(c));
    }
    match parser.next()?.clone() {
        Token::Number { value, .. } if value == 0.0 => Ok(GridTrackMin::Points(0.0)),
        Token::Percentage { unit_value, .. } => Ok(GridTrackMin::Percent(unit_value * 100.0)),
        Token::Dimension { unit, value, .. } if unit.eq_ignore_ascii_case("px") => {
            Ok(GridTrackMin::Points(value))
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("auto") => Ok(GridTrackMin::Auto),
        Token::Ident(ident) if ident.eq_ignore_ascii_case("min-content") => {
            Ok(GridTrackMin::MinContent)
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("max-content") => {
            Ok(GridTrackMin::MaxContent)
        }
        token => Err(parser.new_unexpected_token_error(token)),
    }
}

fn parse_max<'i, const CANONICAL: bool>(
    parser: &mut Parser<'i, '_>,
) -> CssResult<'i, GridTrackMax> {
    if let Ok(c) = parser.try_parse(calculation::<CANONICAL>) {
        return Ok(GridTrackMax::Calc(c));
    }
    match parser.next()?.clone() {
        Token::Number { value, .. } if value == 0.0 => Ok(GridTrackMax::Points(0.0)),
        Token::Percentage { unit_value, .. } => Ok(GridTrackMax::Percent(unit_value * 100.0)),
        Token::Dimension { unit, value, .. } if unit.eq_ignore_ascii_case("px") => {
            Ok(GridTrackMax::Points(value))
        }
        Token::Dimension { unit, value, .. }
            if unit.eq_ignore_ascii_case("fr") && value.is_sign_positive() =>
        {
            Ok(GridTrackMax::Fr(value))
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("auto") => Ok(GridTrackMax::Auto),
        Token::Ident(ident) if ident.eq_ignore_ascii_case("min-content") => {
            Ok(GridTrackMax::MinContent)
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("max-content") => {
            Ok(GridTrackMax::MaxContent)
        }
        token => Err(parser.new_unexpected_token_error(token)),
    }
}

fn parse_track<'i, const CANONICAL: bool>(parser: &mut Parser<'i, '_>) -> CssResult<'i, GridTrack> {
    if parser
        .try_parse(|p| p.expect_function_matching("minmax"))
        .is_ok()
    {
        return parser.parse_nested_block(|p| {
            let min = parse_min::<CANONICAL>(p)?;
            p.expect_comma()?;
            let max = parse_max::<CANONICAL>(p)?;
            Ok(GridTrack::MinMax(min, max))
        });
    }
    if let Ok(c) = parser.try_parse(calculation::<CANONICAL>) {
        return Ok(GridTrack::Calc(c));
    }
    match parser.next()?.clone() {
        Token::Number { value, .. } if value == 0.0 => Ok(GridTrack::Points(0.0)),
        Token::Percentage { unit_value, .. } => Ok(GridTrack::Percent(unit_value * 100.0)),
        Token::Dimension { unit, value, .. } if unit.eq_ignore_ascii_case("px") => {
            Ok(GridTrack::Points(value))
        }
        Token::Dimension { unit, value, .. }
            if unit.eq_ignore_ascii_case("fr") && value.is_sign_positive() =>
        {
            Ok(GridTrack::Fr(value))
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("auto") => Ok(GridTrack::Auto),
        Token::Ident(ident) if ident.eq_ignore_ascii_case("min-content") => {
            Ok(GridTrack::MinContent)
        }
        Token::Ident(ident) if ident.eq_ignore_ascii_case("max-content") => {
            Ok(GridTrack::MaxContent)
        }
        Token::Function(name) if name.eq_ignore_ascii_case("fit-content") => parser
            .parse_nested_block(|p| match p.next()?.clone() {
                Token::Number { value, .. } if value == 0.0 => {
                    Ok(GridTrack::FitContent(GridFitContent::Points(0.0)))
                }
                Token::Percentage { unit_value, .. } => Ok(GridTrack::FitContent(
                    GridFitContent::Percent(unit_value * 100.0),
                )),
                Token::Dimension { unit, value, .. } if unit.eq_ignore_ascii_case("px") => {
                    Ok(GridTrack::FitContent(GridFitContent::Points(value)))
                }
                token => Err(p.new_unexpected_token_error(token)),
            }),
        token => Err(parser.new_unexpected_token_error(token)),
    }
}

const MATH: [&str; 4] = ["calc", "min", "max", "clamp"];

fn calculation<'i, const CANONICAL: bool>(p: &mut Parser<'i, '_>) -> CssResult<'i, Comparison> {
    let start = p.position();
    let text = match p.next()?.clone() {
        // A `rem` length resolves with the root font size, as a calculation does
        Token::Dimension { unit, .. } if unit.eq_ignore_ascii_case("rem") => {
            format!("calc({})", p.slice_from(start).trim())
        }
        Token::Function(name) if MATH.iter().any(|m| name.eq_ignore_ascii_case(m)) => {
            p.parse_nested_block(|p| {
                while p.next_including_whitespace_and_comments().is_ok() {}
                Ok(())
            })?;
            p.slice_from(start).to_string()
        }
        _ => return Err(p.new_custom_error("expected a length calculation")),
    };
    super::super::calc::grid(&text, CANONICAL)
        .ok_or_else(|| p.new_custom_error("expected a px, rem or % calculation"))
}
