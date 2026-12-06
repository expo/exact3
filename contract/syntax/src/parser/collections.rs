use super::{
    duplicate, CollectionDecl, CollectionFieldPath, CollectionForm, CollectionOp, CollectionWrite,
    Expr, Parser, ServedFrom, Span, Stmt, SyntaxError, TokenKind, R,
};
use crate::{CollectionPartition, Token};

// The additional forms are admitted by their rows' words (`CollectionForm`); `,` separates two key
// fields inside a composite key's parentheses.
const PAIR: &str = ",";
const TUPLE: &str = CollectionForm::CompositeKey.word();
// The suffix of `order (field…)` and whether it selects descending order.
pub(super) const ORDER_DIRECTIONS: &[(Option<&str>, bool)] =
    &[(None, false), (Some("asc"), false), (Some("desc"), true)];

impl Parser<'_> {
    pub(super) fn implicit_collection_key(
        &mut self,
        list: &Expr,
        item: &str,
        span: Span,
    ) -> Option<Expr> {
        let Expr::Ident(name, at) = list else {
            return None;
        };
        let (key, second) = self.collection_keys(name, false)?;
        self.names
            .collections
            .get_or_insert_with(Box::default)
            .reads
            .push(*at);
        let tok = at.token();
        let member = |f: String| Expr::Member(Box::new(Expr::Ident(item.into(), span)), f, tok);
        Some(match second {
            None => member(key),
            Some(second) => {
                let fields = vec![member(key), member(second)];
                Expr::Call(crate::COMPOSITE_KEY.into(), fields, tok)
            }
        })
    }

    pub(super) fn at_write(&self) -> bool {
        self.at_ident("write")
            && matches!(self.peek2(), TokenKind::Ident(name) if !super::is_reserved(name))
            && matches!(
                self.tokens.get(self.pos + 2).map(|token| &token.kind),
                Some(TokenKind::Punct("." | "="))
            )
    }

    fn collection_keys(&self, name: &str, origin: bool) -> Option<(String, Option<String>)> {
        if let Some(decl) = self
            .names
            .collections
            .as_ref()
            .and_then(|syntax| syntax.declarations.iter().find(|decl| decl.name == name))
        {
            return (!origin || decl.served.is_none()).then(|| {
                (
                    decl.key.clone(),
                    decl.second_key.as_ref().map(|(key, _)| key.clone()),
                )
            });
        }
        // The declaration can follow the view that reads it.
        let (tuple, pair) = (TUPLE, PAIR);
        let tokens = &self.tokens[self.pos..];
        let ident = |token: &Token| matches!(&token.kind, TokenKind::Ident(_));
        for i in 0..tokens.len().saturating_sub(4) {
            let word = &tokens[i];
            let target = &tokens[i + 1];
            let colon = &tokens[i + 2];
            let shape = &tokens[i + 3];
            let word_is = |token: &Token, expected| matches!(&token.kind, TokenKind::Ident(w) if w == expected);
            if word.span.col != 1
                || !word_is(word, "collection")
                || !word_is(target, name)
                || colon.kind != TokenKind::Punct(":")
                || !ident(shape)
            {
                continue;
            }
            let mut after_shape = i + 4;
            if tokens
                .get(after_shape)
                .is_some_and(|t| t.kind == TokenKind::Punct("."))
                && tokens.get(after_shape + 1).is_some_and(ident)
            {
                after_shape += 2;
            }
            let implicit = tokens
                .get(after_shape)
                .is_some_and(|t| t.kind == TokenKind::Newline)
                && tokens
                    .get(after_shape + 1)
                    .is_some_and(|t| t.kind == TokenKind::Indent);
            let fields_start = after_shape + 2 * usize::from(implicit);
            let Some(fields) = tokens.get(fields_start..) else {
                return None;
            };
            let [key, field, authority, ..] = fields else {
                return None;
            };
            if !word_is(key, "key") {
                continue;
            }
            if let TokenKind::Ident(field) = &field.kind {
                return (!origin || implicit || word_is(authority, "origin"))
                    .then(|| (field.clone(), None));
            }
            if !origin && field.kind == TokenKind::Punct(tuple) {
                let [a, comma, b, close] = tokens.get(fields_start + 2..fields_start + 6)? else {
                    return None;
                };
                if let (TokenKind::Ident(a), TokenKind::Ident(b)) = (&a.kind, &b.kind) {
                    if comma.kind == TokenKind::Punct(pair) && close.kind == TokenKind::Punct(")") {
                        return Some((a.clone(), Some(b.clone())));
                    }
                }
            }
        }
        None
    }

    // Refine an ordinary expression refusal when its receiver names a local collection.
    pub(super) fn view_write_error(
        &self,
        error: SyntaxError,
        element: Option<(&str, Span)>,
        start: usize,
        first: bool,
    ) -> SyntaxError {
        let Some(("write", span)) = element else {
            return error;
        };
        if !first || error.id != "syntax-method-call" {
            return error;
        }
        let [target, dot, operation] = &self.tokens[start..self.pos] else {
            return error;
        };
        if dot.kind == TokenKind::Punct(".")
            && matches!(&operation.kind, TokenKind::Ident(name) if point_operation(name).is_some())
            && matches!(&target.kind, TokenKind::Ident(name) if self.collection_keys(name, true).is_some())
        {
            return SyntaxError {
                id: "syntax-write-outside-action",
                message: "put the collection write inside an action".into(),
                span,
            };
        }
        error
    }

    pub(super) fn collection_write(&mut self, action: Span) -> R<Stmt> {
        let span = self.expect_word("write")?;
        let first = self.ident()?;
        let (result, (target, target_span)) = if self.eat_punct("=") {
            (Some(first), self.ident()?)
        } else {
            (None, first)
        };
        self.expect_punct(".")?;
        let Some(op) = (match self.peek_kind() {
            TokenKind::Ident(word) => point_operation(word),
            _ => None,
        }) else {
            return self.err(
                "syntax-collection-operation",
                "use `add`, `put`, `set` or `remove`",
            );
        };
        let (operation, op_span) = self.ident()?;
        self.expect_punct("(")?;
        let args = self.call_args()?;
        if self.at_ident("then") || self.at_ident("else") {
            return self.write_continuation_error();
        }
        self.newline()?;
        if matches!(self.peek_kind(), TokenKind::Indent)
            && matches!(self.peek2(), TokenKind::Ident(word) if word == "then" || word == "else")
        {
            self.next();
            return self.write_continuation_error();
        }
        self.record_extent(span);
        let name = format!("{target}.{operation}");
        self.names
            .collections
            .get_or_insert_with(Box::default)
            .writes
            .insert(
                span,
                CollectionWrite {
                    action,
                    target,
                    target_span,
                    op,
                    op_span,
                    result,
                },
            );
        // Reuse the call-shaped argument tree so expansion can substitute arguments.
        Ok(Stmt::Command { name, args, span })
    }

    fn write_continuation_error<T>(&self) -> R<T> {
        self.err(
            "syntax-write-continuation",
            "read a named write's status with `pending(result)` or `failed(result)` after `write result = …`",
        )
    }

    pub(super) fn collection(&mut self, directions: &[(Option<&str>, bool)]) -> R<()> {
        let span = self.expect_word("collection")?;
        let name = self.named_ident(span)?;
        self.expect_punct(":")?;
        let (shape, shape_span) = self.parse_qualified_type_name()?;
        let implicit_origin = self.peek_kind() == &TokenKind::Newline;
        if implicit_origin {
            self.newline()?;
            if !matches!(self.peek_kind(), TokenKind::Indent) {
                return self.err(
                    "syntax-collection-authority",
                    "write an indented `key <field>` line",
                );
            }
            self.next();
        }
        let key_kw_span = self.expect_word("key")?;
        let (key, key_span, second_key) = self.collection_key_spec()?;
        // The word after the key names who decides the rows.
        let (origin_span, served) = match self.peek_kind() {
            TokenKind::Newline if implicit_origin => (key_kw_span, None),
            TokenKind::Ident(word) if !implicit_origin && word == "origin" => {
                (self.expect_word("origin")?, None)
            }
            TokenKind::Ident(word) if !implicit_origin && word == "from" => self.served_from()?,
            _ => {
                return self.err(
                    "syntax-collection-authority",
                    "this collection requires `origin` authority, or `from <source>()` for a declared source's rows",
                )
            }
        };
        if let Some((_, at)) = &second_key {
            if served.is_none() {
                return bad(
                    "type-collection-key",
                    "an origin collection takes one string key; a two-field key is for a served collection",
                    *at,
                );
            }
        }
        self.newline()?;
        let is_served = served.is_some();
        let (pair, ranked, mapped) = (
            PAIR,
            CollectionForm::ServedOrder.word(),
            CollectionForm::MappedField.word(),
        );
        let partition_form = CollectionForm::AccountPartition;
        let mut partition = None;
        let (mut order, mut field_paths) = (None, Vec::<CollectionFieldPath>::new());
        // Each mapped field's first declaration, by name: one lookup a mapping.
        let mut mapped_at = std::collections::HashMap::<String, Span>::new();
        let clause = |p: &mut Self| {
            if p.at_ident(partition_form.word())
                && !matches!(p.peek2(), TokenKind::Ident(w) if w == mapped || w == "at")
            {
                let at = p.expect_word(partition_form.word())?;
                if let Some(CollectionPartition { span: first }) = partition {
                    return duplicate("collection partition", &name, at, first);
                }
                for (&expected, kind) in partition_form.tail().iter().zip(["scope", "policy"]) {
                    let (found, span) = p.field_name()?;
                    if found != expected {
                        return bad("syntax-collection-partition", format!("partition {kind} `{found}` is unavailable: use `partition account keep-sealed` in this slice"), span);
                    }
                }
                if is_served {
                    return bad("syntax-collection-partition", "only an `origin` collection declares `partition account keep-sealed` in this slice", at);
                }
                p.newline()?;
                partition = Some(CollectionPartition { span: at });
                return Ok(());
            }
            let paging_fix = "declare `next` on the `source` that serves this collection";
            if p.at_ident("next") && !matches!(p.peek2(), TokenKind::Ident(w) if w == mapped) {
                return p.err("lower-collection-next", paging_fix);
            }
            if matches!(p.peek2(), TokenKind::Ident(w) if w == mapped || w == "at") {
                let (field, field_span) = p.field_name()?;
                if p.at_ident("at") {
                    return p.err(
                        "lower-collection-field-path",
                        format!(
                            "write `{field} from \"/path\"` to read a field from a JSON Pointer"
                        ),
                    );
                }
                p.expect_word(mapped)?;
                if !is_served {
                    return bad(
                        "lower-collection-field-path",
                        "only a served collection reads fields from a JSON Pointer",
                        field_span,
                    );
                }
                let pointer_span = p.peek().span;
                let pointer = p.str_lit("a JSON Pointer in quotes")?;
                if field == "next" && !matches!(p.peek_kind(), TokenKind::Newline | TokenKind::Eof)
                {
                    return bad("lower-collection-next", paging_fix, field_span);
                }
                p.newline()?;
                if let Some(&first) = mapped_at.get(&field) {
                    return duplicate("collection field path", &field, field_span, first);
                }
                mapped_at.insert(field.clone(), field_span);
                field_paths.push(CollectionFieldPath {
                    field,
                    field_span,
                    pointer,
                    pointer_span,
                });
                return Ok(());
            }
            let row = p.expect_word("order")?;
            let (field, descending, ranked) = if p.at_ident(ranked) {
                let at = p.expect_word(ranked)?;
                if !is_served {
                    return bad(
                        "syntax-collection-order-key",
                        format!("order the collection by its key: `order ({key})`"),
                        at,
                    );
                }
                p.newline()?;
                (String::new(), false, true)
            } else {
                p.expect_punct("(")?;
                let (first, first_at) = p.field_name()?;
                let second = (is_served && p.eat_punct(pair))
                    .then(|| p.field_name())
                    .transpose()?;
                let direction = directions.iter().copied().find(|(word, _)| {
                    word.map_or_else(|| p.at_punct(")"), |word| p.at_ident(word))
                });
                let descending = direction.is_some_and(|(_, descending)| descending);
                let explicit = direction.is_some_and(|(word, _)| word.is_some());
                let expected = second_key.as_ref().map(|(key, _)| key);
                if is_served
                    && (first != key
                        || second.as_ref().map(|(key, _)| key) != expected
                        || p.at_punct(pair)
                        || descending
                        || (expected.is_some() && explicit))
                {
                    let spec =
                        expected.map_or_else(|| key.clone(), |second| format!("{key}, {second}"));
                    return bad(
                        "syntax-collection-order-key",
                        format!("order the collection by its key: `order ({spec})`"),
                        first_at,
                    );
                }
                if explicit {
                    p.next();
                }
                if !is_served && (direction.is_none() || !p.at_punct(")")) {
                    let forms: Vec<_> = directions
                        .iter()
                        .map(|(word, _)| {
                            word.map_or_else(
                                || "`order (field)`".to_owned(),
                                |word| format!("`order (field {word})`"),
                            )
                        })
                        .collect();
                    return p.err(
                        "syntax-collection-order-field-count",
                        format!("order by one field: write {}", forms.join(" or ")),
                    );
                }
                p.expect_punct(")")?;
                p.newline()?;
                (first, descending, false)
            };
            if let Some((_, _, _, first)) = order {
                return duplicate("collection order", &name, row, first);
            }
            order = Some((field, descending, ranked, row));
            Ok(())
        };
        if implicit_origin {
            self.block_rest(clause)?;
        } else if is_served {
            self.required_block(span, "collection", clause)?;
        } else {
            self.block(clause)?;
        }
        if is_served && order.is_none() {
            return bad(
                "syntax-collection-order-key",
                "add `order (…)` or `order served` to the collection",
                span,
            );
        }
        let (order, descending, order_served, order_span) =
            order.unwrap_or_else(|| (key.clone(), false, false, key_span));
        self.record_extent(span);
        let declarations = &mut self
            .names
            .collections
            .get_or_insert_with(Box::default)
            .declarations;
        if let Some(first) = declarations.iter().find(|prior| prior.name == name) {
            return duplicate("collection", &name, span, first.span);
        }
        declarations.push(CollectionDecl {
            name,
            shape,
            shape_span,
            order,
            descending,
            key,
            key_kw_span,
            second_key,
            order_served,
            order_span,
            span,
            origin_span,
            served,
            partition,
            key_span,
            field_paths,
        });
        Ok(())
    }

    fn collection_key_spec(&mut self) -> R<(String, Span, Option<(String, Span)>)> {
        let (tuple, pair) = (TUPLE, PAIR);
        if !self.eat_punct(tuple) {
            let (key, span) = self.field_name()?;
            return Ok((key, span, None));
        }
        let (first, first_span) = self.field_name()?;
        if !self.eat_punct(pair) {
            return bad(
                "syntax-collection-key",
                format!("write a single key without parentheses: `key {first}`"),
                first_span,
            );
        }
        let (second, second_span) = self.field_name()?;
        if self.at_punct(pair) {
            return self.err(
                "syntax-collection-key",
                "a collection key has one field (`key a`) or two (`key (a, b)`)",
            );
        }
        self.expect_punct(")")?;
        if first == second {
            return bad(
                "syntax-collection-key",
                format!("use two distinct key fields, not `({first}, {second})`"),
                second_span,
            );
        }
        Ok((first, first_span, Some((second, second_span))))
    }

    /// `from <source>(…)`, the authority of a served collection.
    fn served_from(&mut self) -> R<(Span, Option<ServedFrom>)> {
        let from = self.expect_word("from")?;
        let (source, span) = self.ident()?;
        self.expect_punct("(")?;
        let arguments = self.call_args()?;
        let served = ServedFrom {
            source,
            span,
            arguments,
        };
        Ok((from, Some(served)))
    }
}

fn bad<T>(id: &'static str, message: impl Into<String>, span: Span) -> R<T> {
    Err(SyntaxError {
        id,
        message: message.into(),
        span,
    })
}

fn point_operation(name: &str) -> Option<CollectionOp> {
    Some(match name {
        "add" => CollectionOp::Add,
        "put" => CollectionOp::Put,
        "set" => CollectionOp::Set,
        "remove" => CollectionOp::Remove,
        _ => return None,
    })
}

#[cfg(test)]
#[path = "collections_tests.rs"]
mod tests;
