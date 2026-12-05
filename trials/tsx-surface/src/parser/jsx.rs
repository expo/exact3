//! Static JSX view-tree parser for bounded TSX lowering directly to `contract_syntax::Node`.

use super::{PResult, Parser};
use crate::error::TsxError;
use crate::lexer::TokenKind;
use contract_syntax::{Attr, Expr, Node, Span};

/// Normalize bounded-TSX JSX attribute names to Exact's canonical HTML/CSS vocabulary.
pub(crate) fn canonical_attr_name(name: &str) -> String {
    match name {
        "className" => "class".to_owned(),
        "onPress" => "press".to_owned(),
        "onInput" => "input".to_owned(),
        "onChange" => "change".to_owned(),
        "backgroundColor" => "background-color".to_owned(),
        "fontSize" => "font-size".to_owned(),
        "fontWeight" => "font-weight".to_owned(),
        "borderRadius" => "border-radius".to_owned(),
        "borderColor" => "border-color".to_owned(),
        "borderWidth" => "border-width".to_owned(),
        "maxWidth" => "max-width".to_owned(),
        "minWidth" => "min-width".to_owned(),
        "maxHeight" => "max-height".to_owned(),
        "minHeight" => "min-height".to_owned(),
        "textAlign" => "text-align".to_owned(),
        "alignItems" => "align-items".to_owned(),
        "justifyContent" => "justify-content".to_owned(),
        "flexDirection" => "flex-direction".to_owned(),
        "flexGrow" => "flex-grow".to_owned(),
        "flexShrink" => "flex-shrink".to_owned(),
        "lineHeight" => "line-height".to_owned(),
        "letterSpacing" => "letter-spacing".to_owned(),
        "boxShadow" => "box-shadow".to_owned(),
        "zIndex" => "z-index".to_owned(),
        "overflowX" => "overflow-x".to_owned(),
        "overflowY" => "overflow-y".to_owned(),
        "paddingTop" => "padding-top".to_owned(),
        "paddingBottom" => "padding-bottom".to_owned(),
        "paddingLeft" => "padding-left".to_owned(),
        "paddingRight" => "padding-right".to_owned(),
        "marginTop" => "margin-top".to_owned(),
        "marginBottom" => "margin-bottom".to_owned(),
        "marginLeft" => "margin-left".to_owned(),
        "marginRight" => "margin-right".to_owned(),
        "ariaLabel" => "aria-label".to_owned(),
        other => other.to_owned(),
    }
}

/// Element tags whose text/expression child lifts to Contract's positional text operand.
fn takes_positional_text(tag: &str) -> bool {
    matches!(
        tag,
        "text"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "span"
            | "button"
            | "option"
            | "link"
    )
}

impl<'a> Parser<'a> {
    pub(super) fn parse_jsx_root(&mut self) -> PResult<Vec<Node>> {
        self.parse_jsx_node()
    }

    pub(crate) fn parse_jsx_node(&mut self) -> PResult<Vec<Node>> {
        let lt_span = self.expect(TokenKind::Lt, "<")?;
        // Fragment `<>...</>`
        if self.eat(TokenKind::Gt).is_some() {
            let children = self.parse_jsx_children_until_close("")?;
            return Ok(children);
        }
        let (tag, tag_span) = self.parse_hyphenated_ident("JSX element or component tag")?;
        let is_component = tag.chars().next().is_some_and(char::is_uppercase);

        let mut positional = Vec::new();
        let mut attrs = Vec::new();
        while !matches!(
            self.peek().kind,
            TokenKind::Gt | TokenKind::SlashGt | TokenKind::Eof
        ) {
            if matches!(self.peek().kind, TokenKind::LBrace)
                && matches!(self.peek_at(1).kind, TokenKind::DotDotDot)
            {
                return Err(TsxError::new(
                    "tsx-no-dynamic-spread",
                    "JSX prop spread `{...props}` is outside the static bounded-TSX subset",
                    "pass each static attribute or prop explicitly",
                    self.peek_at(1).span,
                ));
            }
            let (raw_name, aspan) = self.parse_hyphenated_ident("JSX attribute name")?;
            if self.eat(TokenKind::Eq).is_some() {
                let value = if self.eat(TokenKind::LBrace).is_some() {
                    let expr = self.parse_expr()?;
                    self.expect(TokenKind::RBrace, "}")?;
                    expr
                } else {
                    let (s, sspan) = self.expect_str("JSX string attribute")?;
                    Expr::Str(s, sspan)
                };
                attrs.push(Attr {
                    name: canonical_attr_name(&raw_name),
                    value,
                    span: aspan,
                    written: true,
                });
            } else {
                // Boolean or positional keyword attribute (`disabled`, `switch`, `multiple`, `document`)
                if (tag == "scroll" && raw_name == "document")
                    || (tag == "input" && (raw_name == "switch" || raw_name == "multiple"))
                {
                    positional.push(Expr::Ident(raw_name, aspan));
                } else {
                    attrs.push(Attr {
                        name: canonical_attr_name(&raw_name),
                        value: Expr::Bool(true, aspan),
                        span: aspan,
                        written: true,
                    });
                }
            }
        }

        let self_closing = self.eat(TokenKind::SlashGt).is_some();
        let mut children = Vec::new();
        if !self_closing {
            let gt_tok = self.peek().clone();
            self.expect(TokenKind::Gt, ">")?;
            if !is_component && takes_positional_text(&tag) {
                let (pos_expr, child_nodes) =
                    self.parse_text_or_children(&tag, gt_tok.end, gt_tok.span)?;
                if let Some(expr) = pos_expr {
                    positional.push(expr);
                }
                children = child_nodes;
            } else {
                children = self.parse_jsx_children_until_close(&tag)?;
            }
        }

        if tag == "children" {
            return Ok(vec![Node::Children { span: tag_span }]);
        }
        if is_component {
            return Ok(vec![Node::Use {
                name: tag,
                args: attrs,
                children,
                span: lt_span,
            }]);
        }
        // Match Contract's parser: `button` text content is a real `text` child node.
        if tag == "button" && positional.len() == 1 {
            children.insert(
                0,
                Node::Element {
                    tag: "text".to_owned(),
                    positional: vec![positional.remove(0)],
                    attrs: Vec::new(),
                    children: Vec::new(),
                    span: lt_span,
                    instance: 0,
                },
            );
        }
        // Match Contract's parser: `h1`..`h6` lower to `text` with `role="heading"` & `aria-level`.
        let final_tag = match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = (tag.as_bytes()[1] - b'0') as f64;
                attrs.push(Attr {
                    name: "role".to_owned(),
                    value: Expr::Str("heading".to_owned(), lt_span),
                    span: lt_span,
                    written: true,
                });
                attrs.push(Attr {
                    name: "aria-level".to_owned(),
                    value: Expr::Number(level, lt_span),
                    span: lt_span,
                    written: true,
                });
                "text".to_owned()
            }
            _ => tag,
        };
        Ok(vec![Node::Element {
            tag: final_tag,
            positional,
            attrs,
            children,
            span: lt_span,
            instance: 0,
        }])
    }

    fn parse_text_or_children(
        &mut self,
        tag: &str,
        gt_end: usize,
        gt_span: Span,
    ) -> PResult<(Option<Expr>, Vec<Node>)> {
        // Inspect raw slice between `>` and next `<` or `{` to preserve exact JSX text content.
        let rest = &self.src[gt_end..];
        let mut idx = 0usize;
        for (i, ch) in rest.char_indices() {
            if ch == '<' || ch == '{' {
                idx = i;
                break;
            }
            idx = i + ch.len_utf8();
        }
        let raw_text = &rest[..idx];
        let trimmed = raw_text.trim();
        let stop_byte = gt_end + idx;
        if !trimmed.is_empty() && rest[idx..].starts_with("</") {
            // Pure literal JSX text child (e.g., `<text>Hello world</text>`).
            while !self.at_eof() && self.peek().start < stop_byte {
                self.advance();
            }
            self.expect_closing_tag(tag)?;
            return Ok((Some(Expr::Str(trimmed.to_owned(), gt_span)), Vec::new()));
        }

        // Single expression child directly inside a text-bearing tag (e.g. `<text>{summary}</text>`).
        if trimmed.is_empty() && matches!(self.peek().kind, TokenKind::LBrace) {
            let saved = self.pos;
            self.advance(); // `{`
                            // Check if this is `{expr}</tag>` rather than `{cond && <...>}` or `{children}`.
            if !self.at_ident("children") && !self.looks_like_jsx_control_flow() {
                if let Ok(expr) = self.parse_expr() {
                    if self.eat(TokenKind::RBrace).is_some()
                        && matches!(self.peek().kind, TokenKind::LtSlash)
                    {
                        self.expect_closing_tag(tag)?;
                        return Ok((Some(expr), Vec::new()));
                    }
                }
            }
            self.pos = saved;
        }

        let children = self.parse_jsx_children_until_close(tag)?;
        Ok((None, children))
    }

    fn looks_like_jsx_control_flow(&self) -> bool {
        // Scan inside `{ ... }` at nesting depth 0 for `.map(`, `&& <`, `? <`, or `match(`.
        if self.at_ident("match") {
            return true;
        }
        let mut depth = 0usize;
        let mut i = 0usize;
        while !matches!(self.peek_at(i).kind, TokenKind::Eof) {
            match &self.peek_at(i).kind {
                TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RBrace => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                TokenKind::RParen | TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                }
                TokenKind::Dot if depth == 0 => {
                    if matches!(&self.peek_at(i + 1).kind, TokenKind::Ident(m) if m == "map") {
                        return true;
                    }
                }
                TokenKind::AmpAmp if depth == 0 => {
                    let next = &self.peek_at(i + 1).kind;
                    if matches!(next, TokenKind::Lt)
                        || (matches!(next, TokenKind::LParen)
                            && matches!(self.peek_at(i + 2).kind, TokenKind::Lt))
                    {
                        return true;
                    }
                }
                TokenKind::Question if depth == 0 => {
                    let next = &self.peek_at(i + 1).kind;
                    if matches!(next, TokenKind::Lt)
                        || (matches!(next, TokenKind::LParen)
                            && matches!(self.peek_at(i + 2).kind, TokenKind::Lt))
                    {
                        return true;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_jsx_children_until_close(&mut self, tag: &str) -> PResult<Vec<Node>> {
        let mut children = Vec::new();
        while !matches!(self.peek().kind, TokenKind::LtSlash | TokenKind::Eof) {
            if matches!(self.peek().kind, TokenKind::Lt) {
                children.extend(self.parse_jsx_node()?);
            } else if matches!(self.peek().kind, TokenKind::LBrace) {
                children.extend(self.parse_jsx_braced()?);
            } else {
                let tok = self.peek().clone();
                return Err(TsxError::new(
                    "tsx-unexpected-jsx-child",
                    format!("unexpected token `{:?}` inside `<{tag}>`", tok.kind),
                    "wrap dynamic expressions in `{...}` or text in `<text>...</text>`",
                    tok.span,
                ));
            }
        }
        self.expect_closing_tag(tag)?;
        Ok(children)
    }

    fn expect_closing_tag(&mut self, expected: &str) -> PResult<()> {
        let span = self.expect(TokenKind::LtSlash, "</")?;
        if expected.is_empty() {
            self.expect(TokenKind::Gt, ">")?;
            return Ok(());
        }
        let (close_tag, close_span) = self.parse_hyphenated_ident("closing JSX tag")?;
        if close_tag != expected {
            return Err(TsxError::new(
                "tsx-mismatched-tag",
                format!("mismatched closing tag `</{close_tag}>` for `<{expected}>`"),
                format!("close with `</{expected}>`"),
                close_span,
            ));
        }
        self.expect(TokenKind::Gt, ">")?;
        let _ = span;
        Ok(())
    }

    fn parse_jsx_braced(&mut self) -> PResult<Vec<Node>> {
        let open_span = self.expect(TokenKind::LBrace, "{")?;
        // `{children}` slot insertion
        if self.at_ident("children") && matches!(self.peek_at(1).kind, TokenKind::RBrace) {
            let cspan = self.advance().span;
            self.expect(TokenKind::RBrace, "}")?;
            return Ok(vec![Node::Children { span: cspan }]);
        }
        // Option match: `{match(subject, { some: (x) => (<...>), none: () => (<...>) })}`
        if self.at_ident("match") {
            return self.parse_jsx_match(open_span);
        }
        // Check for keyed list iteration `{listExpr.map((item[, idx]) => (<... key={...} />))}`
        if let Some(each_node) = self.try_parse_jsx_map(open_span)? {
            self.expect(TokenKind::RBrace, "}")?;
            return Ok(vec![each_node]);
        }
        // Conditional rendering: `{cond && (<...>)}` or `{cond ? (<...>) : (<...>)}`
        let cond = self.parse_jsx_cond_expr()?;
        if self.eat(TokenKind::AmpAmp).is_some() {
            let then = self.parse_jsx_branch()?;
            self.expect(TokenKind::RBrace, "}")?;
            return Ok(vec![Node::When {
                tag: 0,
                cond,
                then,
                otherwise: Vec::new(),
                span: open_span,
            }]);
        }
        if self.eat(TokenKind::Question).is_some() {
            let then = self.parse_jsx_branch()?;
            self.expect(TokenKind::Colon, ":")?;
            let otherwise = self.parse_jsx_branch()?;
            self.expect(TokenKind::RBrace, "}")?;
            return Ok(vec![Node::When {
                tag: 0,
                cond,
                then,
                otherwise,
                span: open_span,
            }]);
        }
        Err(TsxError::new(
            "tsx-unsupported-jsx-expr",
            "unsupported expression inside JSX `{...}`",
            "use `{cond && (<...>)}`, `{cond ? (<...>) : (<...>)}`, `{list.map((x) => (<... key={x.id} />))}`, `{children}`, or `<text>{expr}</text>`",
            open_span,
        ))
    }

    /// Parse condition expression stopping before `&& <...>` / `&& (<...>)` or `? <...>` / `? (<...>)`.
    fn parse_jsx_cond_expr(&mut self) -> PResult<Expr> {
        // Parse an expression whose top-level `&&` is split if the right side starts with `<` or `(<`.
        let mut lhs = self.parse_jsx_and_stopping_before_jsx()?;
        while matches!(self.peek().kind, TokenKind::PipePipe) || self.at_ident("or") {
            let span = self.advance().span;
            let rhs = self.parse_jsx_and_stopping_before_jsx()?;
            lhs = Expr::Binary(
                contract_syntax::BinOp::Or,
                Box::new(lhs),
                Box::new(rhs),
                span,
            );
        }
        Ok(lhs)
    }

    fn parse_jsx_and_stopping_before_jsx(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_eq_for_jsx()?;
        while matches!(self.peek().kind, TokenKind::AmpAmp) {
            if matches!(self.peek_at(1).kind, TokenKind::Lt)
                || (matches!(self.peek_at(1).kind, TokenKind::LParen)
                    && matches!(self.peek_at(2).kind, TokenKind::Lt))
            {
                break;
            }
            let span = self.advance().span;
            let rhs = self.parse_eq_for_jsx()?;
            lhs = Expr::Binary(
                contract_syntax::BinOp::And,
                Box::new(lhs),
                Box::new(rhs),
                span,
            );
        }
        Ok(lhs)
    }

    fn parse_eq_for_jsx(&mut self) -> PResult<Expr> {
        // Reuse parse_expr when parenthesized or normal comparison; split safely by delegating to
        // parse_expr only when there is no top-level JSX branch ahead.
        let saved = self.pos;
        // Find where top-level `&& <`, `&& (<`, `? <`, `? (<`, or `}` occurs.
        let mut depth = 0usize;
        let mut end = self.pos;
        while !matches!(self.tokens[end].kind, TokenKind::Eof) {
            match self.tokens[end].kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
                TokenKind::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                TokenKind::AmpAmp if depth == 0 => {
                    if matches!(
                        self.tokens.get(end + 1).map(|t| &t.kind),
                        Some(TokenKind::Lt)
                    ) || (matches!(
                        self.tokens.get(end + 1).map(|t| &t.kind),
                        Some(TokenKind::LParen)
                    ) && matches!(
                        self.tokens.get(end + 2).map(|t| &t.kind),
                        Some(TokenKind::Lt)
                    )) {
                        break;
                    }
                }
                TokenKind::Question if depth == 0 => {
                    if matches!(
                        self.tokens.get(end + 1).map(|t| &t.kind),
                        Some(TokenKind::Lt)
                    ) || (matches!(
                        self.tokens.get(end + 1).map(|t| &t.kind),
                        Some(TokenKind::LParen)
                    ) && matches!(
                        self.tokens.get(end + 2).map(|t| &t.kind),
                        Some(TokenKind::Lt)
                    )) {
                        break;
                    }
                }
                _ => {}
            }
            end += 1;
        }
        let mut slice = self.tokens[saved..end].to_vec();
        let eof_span = self.tokens[end].span;
        let eof_pos = self.tokens[end].start;
        slice.push(crate::lexer::Token {
            kind: TokenKind::Eof,
            span: eof_span,
            start: eof_pos,
            end: eof_pos,
        });
        let mut sub = Parser {
            src: self.src,
            tokens: slice,
            pos: 0,
            route_meta: Vec::new(),
            in_action: false,
        };
        let expr = sub.parse_expr()?;
        self.pos = end;
        Ok(expr)
    }

    fn parse_jsx_branch(&mut self) -> PResult<Vec<Node>> {
        if self.eat_ident("null").is_some() || self.eat_ident("none").is_some() {
            return Ok(Vec::new());
        }
        let paren = self.eat(TokenKind::LParen).is_some();
        let nodes = self.parse_jsx_node()?;
        if paren {
            self.expect(TokenKind::RParen, ")")?;
        }
        Ok(nodes)
    }

    fn try_parse_jsx_map(&mut self, span: Span) -> PResult<Option<Node>> {
        // Locate top-level `.map(` before closing `}`.
        let mut depth = 0usize;
        let mut dot_pos = None;
        let mut i = self.pos;
        while !matches!(self.tokens[i].kind, TokenKind::Eof) {
            match &self.tokens[i].kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
                TokenKind::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                TokenKind::Dot if depth == 0 => {
                    if matches!(&self.tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Ident(m)) if m == "map")
                        && matches!(
                            self.tokens.get(i + 2).map(|t| &t.kind),
                            Some(TokenKind::LParen)
                        )
                    {
                        dot_pos = Some(i);
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let Some(dot_idx) = dot_pos else {
            return Ok(None);
        };
        let mut list_tokens = self.tokens[self.pos..dot_idx].to_vec();
        let eof_tok = &self.tokens[dot_idx];
        list_tokens.push(crate::lexer::Token {
            kind: TokenKind::Eof,
            span: eof_tok.span,
            start: eof_tok.start,
            end: eof_tok.start,
        });
        let mut sub = Parser {
            src: self.src,
            tokens: list_tokens,
            pos: 0,
            route_meta: Vec::new(),
            in_action: false,
        };
        let list = sub.parse_expr()?;
        self.pos = dot_idx + 3; // skip `.`, `map`, `(`
        let (var, index) = if self.eat(TokenKind::LParen).is_some() {
            let (v, _) = self.expect_ident("loop item variable")?;
            let idx = if self.eat(TokenKind::Comma).is_some() {
                Some(self.expect_ident("loop index variable")?.0)
            } else {
                None
            };
            self.expect(TokenKind::RParen, ")")?;
            (v, idx)
        } else {
            let (v, _) = self.expect_ident("loop item variable")?;
            (v, None)
        };
        self.expect(TokenKind::FatArrow, "=>")?;
        let mut body = self.parse_jsx_branch()?;
        self.expect(TokenKind::RParen, ")")?;

        // Extract `key={expr}` from the single root element/component of the `.map` body.
        let key = extract_jsx_key(&mut body).ok_or_else(|| {
            TsxError::new(
                "tsx-each-missing-key",
                "`.map(...)` JSX item must carry a static `key={...}` attribute",
                "add `key={item.id}` on the root element returned by `.map(...)`",
                span,
            )
        })?;
        Ok(Some(Node::Each {
            tag: 0,
            var,
            index,
            list,
            key,
            body,
            span,
        }))
    }

    fn parse_jsx_match(&mut self, span: Span) -> PResult<Vec<Node>> {
        self.advance(); // `match`
        self.expect(TokenKind::LParen, "(")?;
        let subject = self.parse_expr()?;
        self.expect(TokenKind::Comma, ",")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut some_var = "_".to_owned();
        let mut some_body = Vec::new();
        let mut none_body = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (arm, arm_span) = self.expect_ident("match arm (`some` or `none`)")?;
            self.expect(TokenKind::Colon, ":")?;
            if arm == "some" {
                if self.eat(TokenKind::LParen).is_some() {
                    some_var = self.expect_ident("some variable")?.0;
                    self.expect(TokenKind::RParen, ")")?;
                } else {
                    some_var = self.expect_ident("some variable")?.0;
                }
                self.expect(TokenKind::FatArrow, "=>")?;
                some_body = self.parse_jsx_branch()?;
            } else if arm == "none" {
                self.expect(TokenKind::LParen, "(")?;
                self.expect(TokenKind::RParen, ")")?;
                self.expect(TokenKind::FatArrow, "=>")?;
                none_body = self.parse_jsx_branch()?;
            } else {
                return Err(TsxError::new(
                    "tsx-invalid-jsx-match",
                    format!("JSX `match` expects `some:` and `none:` arms, found `{arm}`"),
                    "write `match(opt, { some: (x) => (<...>), none: () => (<...>) })`",
                    arm_span,
                ));
            }
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace, "}")?;
        self.expect(TokenKind::RParen, ")")?;
        self.expect(TokenKind::RBrace, "}")?;
        Ok(vec![Node::Match {
            tag: 0,
            subject,
            some: (some_var, some_body),
            none: none_body,
            span,
        }])
    }
}

fn extract_jsx_key(body: &mut [Node]) -> Option<Expr> {
    if body.len() != 1 {
        return None;
    }
    match &mut body[0] {
        Node::Element { attrs, .. } => {
            let idx = attrs.iter().position(|a| a.name == "key")?;
            Some(attrs.remove(idx).value)
        }
        Node::Use { args, .. } => {
            let idx = args.iter().position(|a| a.name == "key")?;
            Some(args.remove(idx).value)
        }
        _ => None,
    }
}
