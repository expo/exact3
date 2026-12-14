//! Repairs recorded while recovering a retired spelling.

use super::*;
use crate::migrate::Edit;

/// Only type positions admit `option<T>`. In an expression, `option` can name a variable.
pub(crate) fn shorten_optional_types(src: String) -> String {
    if !src.contains("option") {
        return src;
    }
    let (tokens, _) = Lexer::tokenize_recovering(&src, Span::point(1, 1));
    let mut parser = Parser::for_file(tokens, &src);
    parser.canonical_option_edits = Some(Vec::new());
    let _ = parser.file_all_raw();
    match parser.canonical_option_edits {
        Some(edits) if !edits.is_empty() => crate::migrate::apply_edits(&src, edits),
        _ => src,
    }
}

impl<'src> Parser<'src> {
    pub(super) fn new(tokens: Vec<Token>) -> Self {
        Self {
            source: "",
            lines: Vec::new(),
            #[cfg(test)]
            spelling_work: SpellingWork::default(),
            #[cfg(test)]
            expression_work: 0,
            tokens,
            pos: 0,
            names: NameSpans::default(),
            margin_ranges: Vec::new(),
            expression_ranges: Vec::new(),
            depth: 0,
            type_depth: 0,
            stmt_depth: 0,
            view_depth: 0,
            last: 0,
            free: Vec::new(),
            methods: Vec::new(),
            in_block: false,
            retired: Vec::new(),
            edits: Vec::new(),
            canonical_option_edits: None,
            recover: false,
            recovered: Vec::new(),
            hidden: Vec::new(),
            first_refused: false,
            opt_seq: 0,
            cst: None,
            stop_before_strict_eq: false,
        }
    }

    pub(super) fn for_file(tokens: Vec<Token>, source: &'src str) -> Self {
        Self {
            source,
            ..Self::new(tokens)
        }
    }

    /// Read the original digits only in a type suffix or a wire JSON assertion.
    pub(super) fn number_spelling(&mut self, span: Span) -> &'src str {
        if self.lines.is_empty() {
            self.lines = self.source.lines().collect();
            #[cfg(test)]
            {
                self.spelling_work.indexes += 1;
            }
        }
        &self.lines[span.line as usize - 1][span.col as usize - 1..span.end_col as usize - 1]
    }

    pub(super) fn retired_view(&mut self, span: Span, replacement: &str) {
        self.retired.push(SyntaxError {
            id: "syntax-view-keyword",
            message: if replacement == "if" {
                "a view chooses with `if`: write `if <condition>:`, and `elif` for `else when`"
                    .into()
            } else {
                "a view repeats with `for`: write `for x in xs key=x.id`".into()
            },
            span,
        });
        self.edits.push(Edit::new(span, span, replacement));
    }

    pub(super) fn method_edits(&self, start: usize, name: &str, count: usize) -> Vec<Edit> {
        if name == "length" && count != 1 {
            return Vec::new();
        }
        let close = self.tokens[self.pos - 1].span;
        let mut depth = 0;
        let mut comma = None;
        for token in &self.tokens[start + 2..self.pos - 1] {
            match token.kind {
                TokenKind::Punct("(" | "[" | "{") => depth += 1,
                TokenKind::Punct(")" | "]" | "}") => depth -= 1,
                TokenKind::Punct(",") if depth == 0 => {
                    comma = Some(token.span);
                    break;
                }
                _ => {}
            }
        }
        let name_span = self.tokens[start].span;
        let mut edits = vec![Edit::new(name_span, name_span, "")];
        if let Some(comma) = comma.filter(|_| count > 1) {
            edits.push(Edit::new(comma, comma, format!(").{name}(")));
        } else {
            if let Some(comma) = comma {
                edits.push(Edit::new(comma, comma, ""));
            }
            edits.push(Edit::new(
                close,
                close,
                if name == "length" {
                    ").length".into()
                } else {
                    format!(").{name}()")
                },
            ));
        }
        edits
    }
}

pub(crate) fn parsed_with_edits(
    src: &str,
    source_id: u32,
) -> (Result<File, Partial>, Vec<crate::migrate::Edit>) {
    parsed_with_edits_mode(src, source_id, true)
}

pub(crate) fn parsed_with_edits_mode(
    src: &str,
    source_id: u32,
    normalize: bool,
) -> (Result<File, Partial>, Vec<crate::migrate::Edit>) {
    let (tokens, lexed) = Lexer::tokenize_recovering(
        src,
        Span {
            source_id,
            ..Span::point(1, 1)
        },
    );
    let mut p = Parser::for_file(tokens, src);
    let mut parsed = if normalize {
        p.file_all()
    } else {
        p.file_all_raw()
    };
    let file = match &mut parsed {
        Ok(file) => Some(file),
        Err(partial) => partial.file.as_deref_mut(),
    };
    if let Some(file) = file.filter(|_| !p.margin_ranges.is_empty()) {
        let lines: Vec<_> = src.lines().collect();
        for (attr, start, end) in p.margin_ranges {
            let (Some(from), Some(to)) = (
                start.line.checked_sub(1).map(|n| n as usize),
                end.line.checked_sub(1).map(|n| n as usize),
            ) else {
                continue;
            };
            let Some(parts) = (from <= to).then(|| lines.get(from..=to)).flatten() else {
                continue;
            };
            let (Some(sc), Some(ec)) = (
                start.col.checked_sub(1).map(|n| n as usize),
                end.end_col.checked_sub(1).map(|n| n as usize),
            ) else {
                continue;
            };
            let text: Box<str> = if let [line] = parts {
                let Some(slice) = line.get(sc..ec) else {
                    continue;
                };
                slice.into()
            } else {
                let Some(first) = parts[0].get(sc..) else {
                    continue;
                };
                let Some(last) = parts[to - from].get(..ec) else {
                    continue;
                };
                let mut parts = parts.to_vec();
                parts[0] = first;
                parts[to - from] = last;
                parts.join("\n").into_boxed_str()
            };
            let span = Span {
                end_col: if from == to {
                    end.end_col
                } else {
                    lines[from].len() as u32 + 1
                },
                ..start
            };
            file.names.margin_values.insert(attr, (span, text));
        }
    }
    if lexed.is_empty() {
        return (parsed, p.edits);
    }
    // A line the lexer refused parses as whatever it managed: not news.
    let bad: Vec<u32> = lexed.iter().map(|e| e.span.line).collect();
    let mut all: Vec<SyntaxError> = lexed.into_iter().map(SyntaxError::from).collect();
    let (parsed, hidden) = match parsed {
        Ok(_) => (Vec::new(), Vec::new()),
        Err(partial) => (partial.errors, partial.hidden),
    };
    all.extend(parsed.into_iter().filter(|e| !bad.contains(&e.span.line)));
    all.sort_by_key(|e| (e.span.line, e.span.col));
    if !all.iter().any(|e| crate::migrate::is_retired(e.id)) {
        all.truncate(MAX_REFUSALS);
    }
    let partial = Partial {
        file: None,
        errors: all,
        hidden,
    };
    (Err(partial), p.edits)
}

/// The end of one already-parsed attribute value, including closing delimiters.
/// Migration uses the expression grammar so following positionals remain on the node.
pub(crate) fn attribute_value_end(tokens: &[Token], start: usize) -> R<Span> {
    let mut p = Parser::new(tokens.to_vec());
    p.pos = start + 2;
    p.attr_value()?;
    Ok(p.tokens[p.pos - 1].span)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SpellingWork {
    tokens: usize,
    indexes: usize,
    copies: usize,
}

#[cfg(test)]
mod spelling_tests {
    use super::*;
    use std::time::Instant;

    fn check(work: SpellingWork) -> Result<(), SpellingWork> {
        if work == SpellingWork::default() {
            Ok(())
        } else {
            Err(work)
        }
    }

    // The eager pass revisits literals even when there is no list type suffix.
    fn collect_after_every_bracket(parser: &mut Parser<'_>) {
        let mut spellings = std::collections::BTreeMap::new();
        for i in 0..parser.tokens.len() {
            parser.spelling_work.tokens += 1;
            let token = &parser.tokens[i];
            if i > 0
                && parser.tokens[i - 1].kind == TokenKind::Punct("[")
                && matches!(token.kind, TokenKind::Number(_))
            {
                let span = token.span;
                spellings.insert(span, parser.number_spelling(span).to_owned());
                parser.spelling_work.copies += 1;
            }
        }
        std::hint::black_box(spellings);
    }

    #[test]
    fn ordinary_list_literals_do_not_collect_numeric_spellings() {
        for rows in [8, 128] {
            let source = format!(
                "component App\n  state rows = [{}]\n  view\n    text rows.length.toString()\n",
                vec!["[1]"; rows].join(","),
            );
            for seeded in [false, true] {
                let started = Instant::now();
                let (tokens, errors) = Lexer::tokenize_recovering(&source, Span::point(1, 1));
                assert!(errors.is_empty());
                let count = tokens.len();
                let mut parser = Parser::for_file(tokens, &source);
                if seeded {
                    collect_after_every_bracket(&mut parser);
                }
                let file = parser.file().unwrap();
                let Expr::List(items, _) = &file.components[0].states[0].expr else {
                    panic!("expected a list initializer");
                };
                assert_eq!(items.len(), rows);
                let work = parser.spelling_work;
                eprintln!(
                    "{rows} rows, {count} lexer tokens, seed={seeded}, {work:?}, {:?}",
                    started.elapsed()
                );
                let expected = if seeded {
                    Err(SpellingWork {
                        tokens: count,
                        indexes: 1,
                        copies: rows,
                    })
                } else {
                    Ok(())
                };
                assert_eq!(check(work), expected);
            }
        }
    }
}
