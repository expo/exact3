//! Part declarations share the attribute merge order of styles and elements.
//! Lowering validates each part’s properties and owning element.

use super::*;

impl Parser<'_> {
    /// Whether the line starts a part: `::` and a name.
    pub(super) fn at_part(&self) -> bool {
        self.at_punct("::")
    }

    /// `::name`, through its block, its declarations added to `attrs`;
    /// `literal` in a `style`. `owner` names the style or element.
    pub(super) fn part(&mut self, owner: &str, literal: bool, attrs: &mut Vec<Attr>) -> R<()> {
        self.part_in_state(owner, literal, attrs, "")
    }

    pub(super) fn part_in_state(
        &mut self,
        owner: &str,
        literal: bool,
        attrs: &mut Vec<Attr>,
        state: &str,
    ) -> R<()> {
        let pm = self.mark();
        let span = self.next().span; // `::`
        let TokenKind::Ident(name) = self.peek_kind().clone() else {
            return Err(SyntaxError {
                id: "syntax-part",
                message: format!(
                    "`::` begins a part, `::placeholder`; found {}",
                    describe(self.peek_kind())
                ),
                span,
            });
        };
        let span = Span {
            end_col: self.next().span.end_col,
            ..span
        };
        let part = format!("{state}::{name}");
        let refusal = match name.as_str() {
            _ if !state.is_empty() && !(matches!(state, ":hover" | ":active") && name == "slider-thumb") => Some(format!("`{part}` is unsupported. A range thumb accepts :hover::slider-thumb and :active::slider-thumb.")),
            name if crate::grammar_table::PART_PSEUDOS.contains(&name) => None,
            "before" | "after" => Some(format!(
                "`{part}` has no generated box in Contract: write what it would show as a child (a `text`, an `image`), which every host lays out, draws and reads aloud"
            )),
            _ => Some(format!(
                "`{part}` is unsupported. Use `::selection` for selected text, `::placeholder` on a text field, `::backdrop` on a dialog, `::color-swatch` on a color input, or a slider part on a range input."
            )),
        };
        if let Some(message) = refusal {
            return Err(SyntaxError {
                id: "syntax-part",
                message,
                span,
            });
        }
        let within = format!("{owner} {part}");
        let mut declared = Vec::new();
        self.block_or_brace(|p| {
            if literal {
                declared.extend(p.literal_line(&within)?);
            } else {
                let mut positional = Vec::new();
                p.attr_line(&mut positional, &mut declared, true, None)?;
                p.item_end()?;
            }
            Ok(())
        })?;
        self.finish(pm, crate::cst::SyntaxKind::PartBlock);
        if declared.is_empty() {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: format!(
                    "`{part}` needs its declarations indented under it: `color=\"#6b7280\"`"
                ),
                span,
            });
        }
        for a in declared {
            let name = part_attr(&part, &a.name);
            if attrs.iter().any(|b| b.name == name) {
                return Err(SyntaxError {
                    id: "syntax-duplicate-attr",
                    message: format!("`{}` appears twice in `{part}` of {owner}", a.name),
                    span: a.span,
                });
            }
            attrs.push(Attr { name, ..a });
        }
        Ok(())
    }
}
