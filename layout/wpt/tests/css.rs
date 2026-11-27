use cssparser::{
    parse_important, AtRuleParser, CowRcStr, DeclarationParser, Delimiter, ParseError, Parser,
    ParserInput, ParserState, QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser,
    StyleSheetParser, Token,
};
use regex::Regex;
use scraper::{ElementRef, Selector};
use std::{collections::BTreeMap, sync::LazyLock};

use crate::values;

pub fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

type Specificity = (usize, usize, usize);

pub struct Selectors(Vec<(Selector, Specificity)>);

impl Selectors {
    pub fn parse(source: &str) -> Result<Self, String> {
        const IDENT: &str = r"-?[_a-zA-Z][-_a-zA-Z0-9]*";
        static SELECTOR: LazyLock<Regex> = LazyLock::new(|| {
            let suffix = format!(r"(?:[.#]{IDENT}|\[\s*{IDENT}\s*\]|:nth-child\([1-9][0-9]*\))");
            let compound = format!(r"(?:(?:{IDENT}|\*){suffix}*|{suffix}+)");
            Regex::new(&format!(r"^{compound}(?:(?:\s*>\s*|\s+){compound})*$")).unwrap()
        });
        static TYPE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(&format!(r"(?:^|[\s>]){IDENT}")).unwrap());
        let mut selectors = Vec::new();
        for part in source.split(',').map(|s| s.trim_matches(space)) {
            if !part.is_ascii() || part.contains('\x0b') || !SELECTOR.is_match(part) {
                return Err(format!("selector {part}"));
            }
            // Spaces within an attribute selector cannot introduce a type selector.
            let without_attributes = part.split('[').fold(String::new(), |mut out, part| {
                out.push_str(part.split_once(']').map_or(part, |(_, suffix)| suffix));
                out
            });
            let count = |c| part.bytes().filter(|byte| *byte == c).count();
            let specificity = (
                count(b'#'),
                count(b'.') + count(b'[') + count(b':'),
                TYPE.find_iter(&without_attributes).count(),
            );
            selectors.push((
                Selector::parse(part).map_err(|_| format!("selector {part}"))?,
                specificity,
            ));
        }
        Ok(Self(selectors))
    }

    pub fn matches(&self, element: ElementRef<'_>) -> bool {
        self.specificity(element).is_some()
    }

    fn specificity(&self, element: ElementRef<'_>) -> Option<Specificity> {
        self.0
            .iter()
            .filter_map(|(selector, weight)| selector.matches(&element).then_some(*weight))
            .max()
    }
}

#[derive(Debug)]
struct RawDeclaration {
    expanded: Vec<(String, String)>,
    important: bool,
}

struct Declarations;
impl<'i> DeclarationParser<'i> for Declarations {
    type Declaration = RawDeclaration;
    type Error = String;

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _: &ParserState,
    ) -> Result<RawDeclaration, ParseError<'i, String>> {
        let value = input.parse_until_before(Delimiter::Bang, |input| Ok(raw(input)))?;
        let important = !input.is_exhausted();
        if important {
            parse_important(input)?;
        }
        Ok(RawDeclaration {
            expanded: values::expand(&name.to_ascii_lowercase(), value.trim_matches(space))
                .map_err(|reason| input.new_custom_error(reason))?,
            important,
        })
    }
}
impl<'i> AtRuleParser<'i> for Declarations {
    type Prelude = ();
    type AtRule = RawDeclaration;
    type Error = String;
}
impl<'i> QualifiedRuleParser<'i> for Declarations {
    type Prelude = ();
    type QualifiedRule = RawDeclaration;
    type Error = String;
}
impl<'i> RuleBodyItemParser<'i, RawDeclaration, String> for Declarations {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

fn raw<'i>(input: &mut Parser<'i, '_>) -> &'i str {
    let start = input.position();
    while input.next_including_whitespace_and_comments().is_ok() {}
    input.slice_from(start)
}

fn declarations(input: &mut Parser<'_, '_>) -> Result<Vec<RawDeclaration>, String> {
    RuleBodyParser::new(input, &mut Declarations)
        .map(|result| {
            result.map_err(|(error, source)| match error.kind {
                cssparser::ParseErrorKind::Custom(reason) => reason,
                _ => format!(
                    "declaration {}",
                    source.split_ascii_whitespace().next().unwrap_or("empty")
                ),
            })
        })
        .collect()
}

pub struct Rule(Selectors, Vec<RawDeclaration>);
struct Rules;
impl<'i> AtRuleParser<'i> for Rules {
    type Prelude = ();
    type AtRule = Rule;
    type Error = String;
}
impl<'i> QualifiedRuleParser<'i> for Rules {
    type Prelude = Selectors;
    type QualifiedRule = Rule;
    type Error = String;

    fn parse_prelude<'t>(
        &mut self,
        input: &mut Parser<'i, 't>,
    ) -> Result<Selectors, ParseError<'i, String>> {
        Selectors::parse(raw(input)).map_err(|reason| input.new_custom_error(reason))
    }

    fn parse_block<'t>(
        &mut self,
        selectors: Selectors,
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Rule, ParseError<'i, String>> {
        let declarations = declarations(input).map_err(|reason| input.new_custom_error(reason))?;
        Ok(Rule(selectors, declarations))
    }
}

pub fn sheet(source: &str) -> Result<(bool, Vec<Rule>), String> {
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    let mut ahem = false;
    while parser
        .try_parse(|p| match p.next()?.clone() {
            Token::AtKeyword(name) if name.eq_ignore_ascii_case("import") => Ok(()),
            token => Err(p.new_unexpected_token_error::<()>(token)),
        })
        .is_ok()
    {
        let url = parser
            .expect_url_or_string()
            .map_err(|_| "stylesheet rule @import")?;
        if url.as_ref() != "/fonts/ahem.css" || parser.expect_semicolon().is_err() {
            return Err("stylesheet rule @import".into());
        }
        ahem = true;
    }
    let rules = StyleSheetParser::new(&mut parser, &mut Rules)
        .map(|result| {
            result.map_err(|(error, source)| match error.kind {
                cssparser::ParseErrorKind::Custom(reason) => reason,
                _ => format!(
                    "stylesheet rule {}",
                    source.trim().split_whitespace().next().unwrap_or("empty")
                ),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((ahem, rules))
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
struct Priority {
    important: bool,
    inline: bool,
    specificity: Specificity,
    order: usize,
}

#[derive(Default)]
pub struct Cascade {
    winners: BTreeMap<String, (Priority, String)>,
    order: usize,
}

impl Cascade {
    pub fn for_element(element: ElementRef<'_>, rules: &[Rule]) -> Result<Self, String> {
        let mut cascade = Self::default();
        for Rule(selectors, declarations) in rules {
            if let Some(specificity) = selectors.specificity(element) {
                cascade.add(declarations, false, specificity);
            }
        }
        if let Some(style) = element.attr("style") {
            let mut input = ParserInput::new(style);
            let inline = declarations(&mut Parser::new(&mut input))?;
            cascade.add(&inline, true, (0, 0, 0));
        }
        Ok(cascade)
    }

    fn add(&mut self, declarations: &[RawDeclaration], inline: bool, specificity: Specificity) {
        for declaration in declarations {
            let priority = Priority {
                important: declaration.important,
                inline,
                specificity,
                order: self.order,
            };
            self.order += 1;
            for (name, value) in &declaration.expanded {
                Self::insert(&mut self.winners, name.clone(), value.clone(), priority);
            }
        }
    }

    fn insert(
        winners: &mut BTreeMap<String, (Priority, String)>,
        name: String,
        value: String,
        priority: Priority,
    ) {
        if winners.get(&name).is_none_or(|(old, _)| *old <= priority) {
            winners.insert(name, (priority, value));
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.winners.get(name).map(|(_, s)| s.as_str())
    }

    pub fn physical(self, rtl: bool) -> BTreeMap<String, String> {
        let mut physical = BTreeMap::new();
        for (name, (priority, value)) in self.winners {
            let name = values::physical(&name, rtl).unwrap_or(name);
            Self::insert(&mut physical, name, value, priority);
        }
        physical
            .into_iter()
            .map(|(name, (_, value))| (name, value))
            .collect()
    }
}
