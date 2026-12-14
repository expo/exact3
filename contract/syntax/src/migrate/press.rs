//! Rewrite list projections and move parsed press attributes into their owner's active part, where the
//! first of them stood, and rename one already there. A retired
//! `-exact-press-scale` was a factor over the owner's own `scale`; `:active`'s
//! `scale` is the scale held, so over a known resting scale other than 1 the
//! factor becomes their product, and over one the file does not say (a
//! style's, which a node in any file may name over a `scale` of its own),
//! the migration is refused with the source kept. Every other value is kept
//! verbatim.

use crate::lexer::{Lexer, Token, TokenKind};
use crate::{Attr, Expr, File, Node, Span, SyntaxError};

pub(super) fn rewrite(src: &str, file: &File) -> Result<String, Vec<SyntaxError>> {
    let tokens = Lexer::tokenize(src, 1).map_err(|e| vec![e.into()])?;
    let mut starts = vec![0];
    starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
    let mut edit = Paints {
        src,
        tokens,
        starts,
        edits: Vec::new(),
        file,
    };
    for style in &file.styles {
        edit.owner(Owner {
            attrs: &style.attrs,
            positional: &[],
            span: style.span,
            unsupported: false,
            style: Some(&style.name),
        })?;
    }
    for component in file.components.iter().chain(file.members.iter()) {
        edit.nodes(&component.view, false)?;
    }
    edit.edits.sort_by_key(|(start, end, _)| (*start, *end));
    let mut after = src.to_string();
    for (start, end, text) in edit.edits.into_iter().rev() {
        after.replace_range(start..end, &text);
    }
    Ok(after)
}

fn property(name: &str) -> Option<&'static str> {
    match name {
        "-exact-press-background-color" => Some("background-color"),
        "-exact-press-color" => Some("color"),
        "-exact-press-scale" => Some("scale"),
        _ => None,
    }
}

/// A `scale` value the file states as a number (`none` is 1).
fn number(e: &Expr) -> Option<f64> {
    match e {
        Expr::Number(n, _) => Some(*n),
        Expr::None(_) => Some(1.0),
        Expr::Str(s, _) if s.trim() == "none" => Some(1.0),
        Expr::Str(s, _) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The style names a `class` value chooses, `None` for a computed one.
fn class_names(e: &Expr) -> Option<Vec<&str>> {
    match e {
        Expr::Ident(name, _) => Some(vec![name]),
        Expr::Ternary(_, yes, no, _) => match (&**yes, &**no) {
            (Expr::Ident(a, _), Expr::Ident(b, _)) => Some(vec![a, b]),
            _ => None,
        },
        _ => None,
    }
}

/// An owner of press rows: a node's rows, or a style's.
struct Owner<'f> {
    attrs: &'f [Attr],
    positional: &'f [Expr],
    span: Span,
    unsupported: bool,
    /// The style's name, for a style.
    style: Option<&'f str>,
}

struct Paints<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    starts: Vec<usize>,
    edits: Vec<(usize, usize, String)>,
    file: &'a File,
}

impl Paints<'_> {
    fn offset(&self, span: Span, end: bool) -> usize {
        self.starts[span.line as usize - 1] + (if end { span.end_col } else { span.col }) as usize
            - 1
    }

    fn nodes(&mut self, nodes: &[Node], in_text: bool) -> Result<(), Vec<SyntaxError>> {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    positional,
                    attrs,
                    children,
                    span,
                    ..
                } => {
                    if tag == "list" {
                        self.list_projection(attrs);
                    }
                    let native = tag != "button"
                        && attrs.iter().any(|a| {
                            a.name == "appearance"
                                && matches!(&a.value, Expr::Str(s, _) if s == "auto")
                        });
                    self.owner(Owner {
                        attrs,
                        positional,
                        span: *span,
                        unsupported: in_text || native,
                        style: None,
                    })?;
                    self.nodes(
                        children,
                        matches!(
                            tag.as_str(),
                            "text" | "p" | "strong" | "em" | "time" | "option"
                        ),
                    )?;
                }
                node => {
                    for list in node.child_lists() {
                        self.nodes(list, in_text)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// A list's old literal appearance selected its rows. A class can supply
    /// either choice from another file, so only migrate self-contained choices.
    fn list_projection(&mut self, attrs: &[Attr]) {
        let mut appearances = attrs.iter().filter(|a| a.name == "appearance");
        let Some(old) = appearances.next() else {
            return;
        };
        let mut styles = attrs.iter().filter(|a| a.name == "listStyle");
        let style = styles.next();
        if appearances.next().is_some()
            || styles.next().is_some()
            || attrs.iter().any(|a| a.name == "class")
        {
            return;
        }
        let Expr::Str(value, literal) = &old.value else {
            return;
        };
        let start = self.offset(old.span, false);
        match (value.as_str(), style.map(|a| &a.value)) {
            ("none" | "auto", None) => {
                self.edits
                    .push((start, self.offset(old.span, true), "listStyle".into()));
                if value == "auto" {
                    self.edits.push((
                        self.offset(*literal, false),
                        self.offset(*literal, true),
                        r#""inset-grouped""#.into(),
                    ));
                }
            }
            ("auto", Some(Expr::Str(s, _)))
                if matches!(s.as_str(), "plain" | "grouped" | "inset-grouped") =>
            {
                if let Some((_, last)) = self.file.names.expression(&old.value) {
                    self.remove_appearance(old.span, last);
                }
            }
            _ => {}
        }
    }

    fn remove_appearance(&mut self, name: Span, last: Span) {
        let mut first = self.tokens.partition_point(|t| {
            (t.span.line, t.span.col, t.raw_idx.is_some()) < (name.line, name.col, true)
        });
        let mut end = self
            .tokens
            .partition_point(|t| (t.span.line, t.span.col) <= (last.line, last.col));
        if self.tokens[end].kind == TokenKind::Punct(",") {
            end += 1;
        } else if self.tokens[first - 1].kind == TokenKind::Punct(",") {
            first -= 1;
        }
        // A comment can separate the comma from the value or stand inside
        // parentheses. Keep it above the line so the closing colon stays
        // attached to the list after the parentheses go away.
        let tokens = &self.tokens[first..end];
        let start = self.offset(tokens[0].span, false);
        let finish = self.offset(tokens[tokens.len() - 1].span, true);
        let line = self.starts[tokens[0].span.line as usize - 1];
        let indent = self.src[line..start].trim_start_matches([' ', '\t']);
        let indent = &self.src[line..start - indent.len()];
        let mut comments = String::new();
        for pair in tokens.windows(2) {
            let gap = &self.src[self.offset(pair[0].span, true)..self.offset(pair[1].span, false)];
            for text in gap
                .split_inclusive('\n')
                .map(str::trim_start)
                .filter(|s| !s.is_empty())
            {
                comments.push_str(indent);
                comments.push_str(text);
            }
        }
        if !comments.is_empty() {
            self.edits.push((line, line, comments));
        }
        let (from, to) = if self.src[finish..].starts_with(':') {
            (
                self.src[..start].trim_end_matches([' ', '\t']).len(),
                finish,
            )
        } else {
            self.removal(start, finish)
        };
        self.edits.push((from, to, String::new()));
    }

    /// Continued attributes may be deeper than children. Logical line starts
    /// reveal their shared block level without reading indentation inside expressions.
    fn body_indent(&self, start: usize) -> Option<u32> {
        if self.tokens.get(start)?.kind != TokenKind::Indent {
            return None;
        }
        let (mut depth, mut line, mut indent) = (1, true, None);
        for token in &self.tokens[start + 1..] {
            match token.kind {
                TokenKind::Indent => depth += 1,
                TokenKind::Dedent => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Newline => line = true,
                TokenKind::Eof => break,
                _ => {
                    if line && depth == 1 {
                        indent =
                            Some(indent.map_or(token.span.col - 1, |old: u32| {
                                old.min(token.span.col - 1)
                            }));
                    }
                    line = false;
                }
            }
        }
        indent
    }

    /// The scale the owner rests at, which a retired press factor
    /// multiplies: its own `scale`, else 1 where no class it names writes
    /// one. `Err` says why the file does not state it.
    fn rest(&self, owner: &Owner) -> Result<f64, String> {
        let own = owner.attrs.iter().rev().find(|a| a.name == "scale");
        if let Some(own) = own {
            return number(&own.value).ok_or_else(|| "its own `scale` is computed".into());
        }
        let Some(class) = owner.attrs.iter().find(|a| a.name == "class") else {
            return Ok(1.0);
        };
        let names = class_names(&class.value).ok_or("its `class` is computed")?;
        for name in names {
            let style = (self.file.styles.iter())
                .find(|s| s.name == name)
                .ok_or_else(|| format!("its class `{name}` is not declared in this file"))?;
            if style.attrs.iter().any(|a| a.name == "scale") {
                return Err(format!("its class `{name}` writes `scale`"));
            }
        }
        Ok(1.0)
    }

    /// The text after a press row's name in its `:active` part: the value
    /// as written, or for `scale` over a resting scale other than 1 the
    /// held scale, their product.
    fn held(
        &self,
        owner: &Owner,
        attr: &Attr,
        name: &str,
        first: usize,
        finish: usize,
    ) -> Result<String, Vec<SyntaxError>> {
        let value = &self.src[self.offset(attr.span, true)..finish];
        if name != "scale" {
            return Ok(value.to_string());
        }
        let refuse = |why: String| {
            Err(vec![SyntaxError {
                id: "syntax-migrate-press",
                message: format!("cannot migrate `{}`: it was a factor over the node's own `scale`, and `:active`'s `scale` is the scale held, but {why}; write `:active` with the held scale by hand (the resting scale times the factor)", attr.name),
                span: attr.span,
            }])
        };
        if let Some(style) = owner.style {
            return refuse(format!("a node in any file may name the style `{style}` over a `scale` of its own, which this file does not show"));
        }
        let rest = match self.rest(owner) {
            Ok(rest) => rest,
            Err(why) => return refuse(why),
        };
        if rest == 1.0 {
            return Ok(value.to_string());
        }
        let Expr::Number(factor, _) = attr.value else {
            return refuse(format!(
                "the factor is computed over a resting `scale` of {rest}"
            ));
        };
        if rest == 0.0 {
            return refuse("the node rests at a `scale` of 0".into());
        }
        // The `=` and the space around it, as written.
        let between = &self.src
            [self.offset(attr.span, true)..self.offset(self.tokens[first + 2].span, false)];
        // The product's shortest decimal that reads back as the same `f64`
        // (`Display` writes no exponent), adjusted by one ULP if product
        // rounding crossed an `f32` tie so lowering divides it back to
        // `factor as f32`.
        let held = rest * factor;
        if !(held.is_finite() && held > 0.0) {
            return refuse(format!(
                "the scale it held, {rest} times {factor}, is not a positive number"
            ));
        }
        let want = factor as f32;
        let held = [held, held.next_up(), held.next_down()]
            .into_iter()
            .find(|&h| h.is_finite() && h > 0.0 && (h / rest) as f32 == want)
            .unwrap_or(held);
        Ok(format!("{between}{held}"))
    }

    /// `[start, finish)` with the blanks beside it that go with it: those
    /// after it where the line goes on, else those before it after other
    /// text, else the whole line, its end included.
    fn removal(&self, start: usize, finish: usize) -> (usize, usize) {
        let line = self.src[..start].rfind('\n').map_or(0, |i| i + 1);
        let blank = |c: char| c == ' ' || c == '\t';
        let after = self.src[finish..].trim_start_matches(blank);
        let next = self.src.len() - after.len();
        if !after.is_empty() && !after.starts_with(['\n', '\r']) {
            return (start, next);
        }
        let before = self.src[line..start].trim_end_matches(blank).len() + line;
        if before > line {
            return (before, finish);
        }
        let end = after.find('\n').map_or(self.src.len(), |i| next + i + 1);
        (line, end)
    }

    /// Each run of `ranges` that only blanks on one line part, as one
    /// [`removal`](Self::removal): two rows side by side share the blanks
    /// between them, which two removals would each take.
    fn removals(&self, mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
        ranges.sort();
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (start, finish) in ranges {
            match runs.last_mut() {
                Some(run)
                    if start <= run.1
                        || self.src[run.1..start]
                            .chars()
                            .all(|c| c == ' ' || c == '\t') =>
                {
                    run.1 = run.1.max(finish)
                }
                _ => runs.push((start, finish)),
            }
        }
        runs.into_iter().map(|(s, f)| self.removal(s, f)).collect()
    }

    fn owner(&mut self, owner: Owner) -> Result<(), Vec<SyntaxError>> {
        let attrs = owner.attrs;
        let mut paints: Vec<_> = attrs
            .iter()
            .filter_map(|a| Some((a, property(&a.name)?)))
            .collect();
        paints.sort_by_key(|(a, _)| self.offset(a.span, false));
        // A retired row already in an `:active` part is renamed where it
        // stands, its place in the block kept.
        for attr in attrs {
            let Some(("active", row)) = crate::state::state_of(&attr.name) else {
                continue;
            };
            let Some(name) = property(row) else {
                continue;
            };
            let twice = attrs.iter().any(|a| a.name == format!(":active {name}"))
                || paints.iter().any(|(_, moved)| *moved == name);
            if twice {
                return Err(vec![SyntaxError {
                    id: "syntax-migrate-press",
                    message: format!("cannot rename `{row}` in `:active`: the same paint is already there as `{name}`; keep one value before migrating"),
                    span: attr.span,
                }]);
            }
            let start = self.offset(attr.span, false);
            let end = self.offset(attr.span, true);
            if self.src.get(start..end) != Some(row) {
                return Err(vec![SyntaxError {
                    id: "syntax-migrate-press",
                    message: format!("cannot rename `{row}` in `:active`: its name is not where the parser put it"),
                    span: attr.span,
                }]);
            }
            let first = self.at(attr.span);
            let finish = self.value_end(first)?;
            let held = self.held(&owner, attr, name, first, finish)?;
            self.edits.push((start, finish, format!("{name}{held}")));
        }
        if paints.is_empty() {
            return Ok(());
        }
        for (attr, name) in &paints {
            let why = if owner.unsupported {
                Some("this target does not accept an active part; choose a supported box or native parameter")
            } else if attrs.iter().any(|a| a.name == format!(":active {name}")) {
                Some("the same paint is already in :active; keep one value before migrating")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(vec![SyntaxError {
                    id: "syntax-migrate-press",
                    message: format!("cannot move `{}`: {why}", attr.name),
                    span: attr.span,
                }]);
            }
        }
        let ending = if self.src.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        // Each moved row's place, its value's end, and its row in the part.
        let mut moved = Vec::new();
        for (attr, name) in &paints {
            let first = self.at(attr.span);
            let finish = self.value_end(first)?;
            let held = self.held(&owner, attr, name, first, finish)?;
            moved.push((
                self.offset(attr.span, false),
                finish,
                format!("{name}{held}"),
            ));
        }
        let rows = |indent: u32| -> String {
            (moved.iter())
                .map(|(.., row)| format!("{}{row}{ending}", " ".repeat(indent as usize)))
                .collect()
        };
        if let Some(part) = attrs.iter().find(|a| a.name.starts_with(":active ")) {
            // Into the part the owner already has, above its rows.
            let at = self.starts[part.span.line as usize - 1];
            let block = rows(part.span.col - 1);
            for (start, finish) in self.removals(moved.iter().map(|m| (m.0, m.1)).collect()) {
                self.edits.push((start, finish, String::new()));
            }
            self.edits.push((at, at, block));
            return Ok(());
        }
        let first = self.at(owner.span);
        let line = first
            + self.tokens[first..]
                .iter()
                .position(|t| t.kind == TokenKind::Newline)
                .expect("parsed line");
        let indent = self.body_indent(line + 1).unwrap_or(owner.span.col + 1);
        let block = format!(
            "{}:active{ending}{}",
            " ".repeat(indent as usize),
            rows(indent + 2)
        );
        let (start, finish, _) = moved[0];
        let next_line = self.src[finish..]
            .find('\n')
            .map_or(self.src.len(), |i| finish + i + 1);
        // Splitting the header would strand its block colon or a positional
        // argument on an attribute continuation.
        if self.tokens[line - 1].kind == TokenKind::Punct(":")
            || owner
                .positional
                .iter()
                .any(|p| self.offset(p.span(), false) > start)
        {
            let last = attrs
                .iter()
                .map(|a| a.span.line)
                .max()
                .unwrap_or(owner.span.line);
            let end = self.tokens[line..]
                .iter()
                .find(|t| t.kind == TokenKind::Newline && t.span.line >= last)
                .expect("parsed attribute line");
            let at = (self.starts.get(end.span.line as usize))
                .copied()
                .unwrap_or(self.src.len());
            let prefix = if at > 0 && !self.src[..at].ends_with('\n') {
                ending
            } else {
                ""
            };
            for (start, finish) in self.removals(moved.iter().map(|m| (m.0, m.1)).collect()) {
                self.edits.push((start, finish, String::new()));
            }
            self.edits.push((at, at, format!("{prefix}{block}")));
            return Ok(());
        }
        // The rows the first one's line goes on with, which a continuation
        // line keeps below the part, and the moved rows among them.
        let rest_of_line = |a: &Attr| {
            let at = self.offset(a.span, false);
            at >= finish && at < next_line
        };
        let next = (attrs.iter())
            .filter(|a| property(&a.name).is_none() && rest_of_line(a))
            .map(|a| self.offset(a.span, false))
            .min();
        let covered = |at: usize| at >= finish && next.is_none_or(|n| at < n) && at < next_line;
        let last = (moved.iter())
            .filter(|(at, ..)| covered(*at))
            .map(|&(_, end, _)| end)
            .max()
            .unwrap_or(finish);
        let line_start = self.src[..start].rfind('\n').map_or(0, |i| i + 1);
        let blank = |c: char| c == ' ' || c == '\t';
        let before = self.src[line_start..start].trim_end_matches(blank).len() + line_start;
        let body = " ".repeat(indent as usize);
        // The part's place: where the first row stood, what followed it on
        // its line continuing below the part.
        match (before > line_start, next) {
            (true, Some(next)) => self
                .edits
                .push((before, next, format!("{ending}{block}{body}"))),
            (false, Some(next)) => self
                .edits
                .push((line_start, next, format!("{block}{body}"))),
            (has_before, None) => {
                // Nothing follows but a comment: the part goes on the next
                // line, or in place of the line the rows leave empty.
                let (from, to) = if has_before {
                    (before, last)
                } else {
                    self.removal(start, last)
                };
                if from == line_start {
                    self.edits.push((from, to, block));
                } else {
                    self.edits.push((from, to, String::new()));
                    let prefix = if next_line == self.src.len() && !self.src.ends_with('\n') {
                        ending
                    } else {
                        ""
                    };
                    self.edits
                        .push((next_line, next_line, format!("{prefix}{block}")));
                }
            }
        }
        let uncovered = (moved.iter().skip(1))
            .filter(|m| !covered(m.0))
            .map(|m| (m.0, m.1));
        let removed = self.removals(uncovered.collect());
        for &(start, finish) in &removed {
            self.edits.push((start, finish, String::new()));
        }
        // A later line of rows deeper than the part would be read as the
        // part's: it starts at the part's depth instead. A state's or part's
        // rows sit in its own block, which keeps its depth.
        let mut lines = Vec::new();
        for a in attrs.iter().filter(|a| !a.name.starts_with(':')) {
            let at = self.offset(a.span, false);
            let from = self.src[..at].rfind('\n').map_or(0, |i| i + 1);
            let leading = self.src[from..at].len();
            let opens = self.src[from..at].chars().all(blank);
            let gone = removed.iter().any(|&(start, _)| start == from);
            if at >= next_line && opens && !gone && leading > indent as usize {
                lines.push(from);
            }
        }
        lines.dedup();
        for from in lines {
            let at =
                from + self.src[from..].len() - self.src[from..].trim_start_matches(blank).len();
            self.edits.push((from, at, body.clone()));
        }
        Ok(())
    }

    /// The token at `span`'s start.
    fn at(&self, span: Span) -> usize {
        (self.tokens.iter())
            .position(|t| t.span == span)
            .expect("parsed token")
    }

    /// The source offset where the attribute whose name is token `first`
    /// ends, its value included.
    fn value_end(&self, first: usize) -> Result<usize, Vec<SyntaxError>> {
        let end = crate::parser::attribute_value_end(&self.tokens, first).map_err(|e| vec![e])?;
        Ok(self.offset(end, true))
    }
}
