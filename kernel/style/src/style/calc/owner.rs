//! Owner variables travel as authored substitution text. The ordinary length
//! grammar checks the expression after each variable has a typed binding.
use super::{env, parse, Dimension, Edge, Refused, MAX_DEPTH, MAX_VALUES};
use cssparser::{ParseError, Parser, ParserInput, Token};

pub(crate) fn substitutes(text: &str) -> Result<bool, Refused> {
    if parse::substitutes(text)? {
        return Ok(true);
    }
    Ok(expression(text, true).is_some())
}

struct Reads {
    used: [bool; 4],
    vars: Vec<(usize, usize, Option<Edge>)>,
    fallback: bool,
}

impl Reads {
    fn walk<'i>(&mut self, p: &mut Parser<'i, '_>, depth: usize) -> Result<(), ParseError<'i, ()>> {
        if depth > MAX_DEPTH {
            return Err(p.new_custom_error(()));
        }
        loop {
            let start = p.position().byte_index();
            let Ok(token) = p.next_including_whitespace_and_comments() else {
                return Ok(());
            };
            match token.clone() {
                Token::Function(name) if name.eq_ignore_ascii_case("var") => {
                    if self.vars.len() >= MAX_VALUES {
                        return Err(p.new_custom_error(()));
                    }
                    let edge = p.parse_nested_block(|p| {
                        let name = p.expect_ident_cloned()?;
                        let edge = if name == env::KEYBOARD_BOTTOM {
                            None
                        } else {
                            let edge = name
                                .strip_prefix(env::LOCAL_PREFIX)
                                .and_then(Edge::from_name)
                                .ok_or_else(|| p.new_custom_error(()))?;
                            self.used[edge as usize] = true;
                            Some(edge)
                        };
                        if !p.is_exhausted() {
                            p.expect_comma()?;
                            self.fallback = true;
                            match p.next()? {
                                Token::Number { value: 0., .. } => {}
                                Token::Dimension { value, unit, .. }
                                    if value.is_finite() && unit.eq_ignore_ascii_case("px") => {}
                                _ => return Err(p.new_custom_error(())),
                            }
                        }
                        Ok(edge)
                    })?;
                    self.vars.push((start, p.position().byte_index(), edge));
                }
                Token::Function(_) | Token::ParenthesisBlock => {
                    p.parse_nested_block(|p| self.walk(p, depth + 1))?
                }
                _ => {}
            }
        }
    }
}

pub(super) fn expression(text: &str, bind_keyboard: bool) -> Option<(Dimension, Option<Edge>)> {
    if !text.contains(env::KEYBOARD_BOTTOM)
        && !(text.contains(env::LOCAL_PREFIX) && text.contains(','))
    {
        return None;
    }
    let mut reads = Reads {
        used: [false; 4],
        vars: Vec::new(),
        fallback: false,
    };
    let mut input = ParserInput::new(text);
    reads.walk(&mut Parser::new(&mut input), 0).ok()?;
    let keyboard = reads.vars.iter().any(|v| v.2.is_none());
    if !keyboard && !reads.fallback {
        return None;
    }
    // The parser has four local operands. Never alias a keyboard read with
    // an edge named by the author, even inside a nested calculation.
    let binding = if keyboard && bind_keyboard {
        Some(
            Edge::ALL
                .into_iter()
                .find(|edge| !reads.used[*edge as usize])?,
        )
    } else {
        None
    };
    let mut resolved = String::new();
    let mut end = 0;
    for (start, next, edge) in reads.vars {
        resolved.push_str(&text[end..start]);
        if let Some(edge) = edge.or(binding) {
            resolved.push_str(&format!("var({}{})", env::LOCAL_PREFIX, edge.name()));
        } else {
            resolved.push_str("0px");
        }
        end = next;
    }
    resolved.push_str(&text[end..]);
    Some((parse::parse(&resolved).ok()??, binding))
}
