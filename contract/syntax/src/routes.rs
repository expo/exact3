//! @ref LLP 1038 D2/D3, LLP 1209 D2 — indentation is parentage; declarative route metadata.

use super::*;

impl Parser<'_> {
    pub(super) fn routes_decl(&mut self) -> R<RoutesDecl> {
        let span = self.expect_word("routes")?;
        let slot = self.named_ident(span)?;
        let mut fields = Vec::new();
        self.attr_line(&mut Vec::new(), &mut fields, true, None)?;
        self.newline()?;
        let mut rows = Vec::new();
        self.block(|p| p.route_line(None, &mut rows))?;
        Ok(RoutesDecl {
            slot,
            fields,
            rows,
            span,
        })
    }

    fn route_line(&mut self, parent: Option<usize>, rows: &mut Vec<RouteDecl>) -> R<()> {
        let span = self.peek().span;
        let tab = self.at_ident("tab");
        if tab {
            self.next();
        }
        let name = self.named_ident(span)?;
        let notfound = name == "notfound" && !tab;
        let pattern = if notfound {
            String::new()
        } else {
            self.str_lit("a route pattern")?
        };
        // Optional presentation keyword (`modal` or `fullscreen`), only when not `name=value`.
        let presentation = match (self.peek_kind(), self.peek2()) {
            (TokenKind::Ident(w), k2)
                if matches!(w.as_str(), "modal" | "fullscreen") && k2 != &TokenKind::Punct("=") =>
            {
                let word = w.clone();
                self.next();
                Some(word)
            }
            _ => None,
        };
        // Optional screen component binding (UpperCamelCase identifier, not `name=value`).
        let component = match (self.peek_kind(), self.peek2()) {
            (TokenKind::Ident(w), k2)
                if w.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && k2 != &TokenKind::Punct("=") =>
            {
                Some(self.named_ident(span)?)
            }
            _ => None,
        };
        // @ref LLP 1048.003 D5 — `name=value` policy and route fields, as attributes.
        let mut fields = Vec::new();
        self.attr_line(&mut Vec::new(), &mut fields, true, None)?;
        self.newline()?;
        let index = rows.len();
        rows.push(RouteDecl {
            name,
            pattern,
            parent,
            tab,
            notfound,
            presentation,
            component,
            fields,
            span,
        });
        self.block(|p| p.route_line(Some(index), rows))?;
        Ok(())
    }
}
