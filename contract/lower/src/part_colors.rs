//! Authored browser selection and scrollbar colors use the same literal and Forma
//! color grammar as a foreground or background.

use crate::{err, LowerError, Lowerer};
use contract_syntax::{Attr, Expr};
use contract_types::{Scope, Ty};
use exact_kernel_style::StyleId;

/// The authored declaration, reserved plan dataset key and CSS property.
pub const COLORS: &[(&str, &str, &str)] = &[
    ("::selection color", "exact-selection-color", "color"),
    (
        "::selection background-color",
        "exact-selection-background",
        "background-color",
    ),
    (
        "scrollbar-color",
        "exact-scrollbar-color",
        "scrollbar-color",
    ),
];

pub(crate) fn declaration(name: &str) -> Option<(&'static str, &'static str)> {
    COLORS
        .iter()
        .find(|row| row.0 == name)
        .map(|row| (row.1, row.2))
}

/// CSS property painted by this reserved dataset key.
pub fn property(key: &str) -> Option<&'static str> {
    COLORS.iter().find(|row| row.1 == key).map(|row| row.2)
}

/// An empty pair restores the platform scrollbar colors.
pub fn components<'a>(property: &str, value: &'a str) -> Result<Vec<&'a str>, &'static str> {
    if property != "scrollbar-color" {
        return Ok(vec![value]);
    }
    if value.trim() == "auto" {
        return Ok(Vec::new());
    }
    let pair = exact_kernel_style::gradient::split_top(value, ' ');
    if pair.len() == 2 {
        Ok(pair)
    } else {
        Err("scrollbar-color takes auto or a thumb color followed by a track color")
    }
}

impl Lowerer<'_> {
    pub(crate) fn check_part_colors(
        &self,
        property: &str,
        attr: &Attr,
        scope: &Scope,
    ) -> Result<(), LowerError> {
        let Expr::Str(value, span) = &attr.value else {
            return err(
                "lower-attr-value",
                format!("{} takes a literal color or Forma color token", attr.name),
                attr.span,
            );
        };
        for color in components(property, value).map_err(|message| LowerError {
            id: "lower-attr-value",
            message: message.into(),
            span: attr.span,
        })? {
            let color = Attr {
                name: "color".into(),
                value: Expr::Str(color.to_owned(), *span),
                ..attr.clone()
            };
            self.check_style(&color, &[StyleId::TextColor], &Ty::String, &[], scope)?;
        }
        Ok(())
    }
}
