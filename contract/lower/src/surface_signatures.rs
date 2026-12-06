//! Checked surface argument types for source-based publication.

use crate::{LowerError, Lowerer};
use contract_syntax::{Expr, Span};
use contract_types::{Scope, Shapes, Ty};
use exact_plan::SurfacesId;

/// A surface argument's checked type at the drawing boundary.
/// Record fields are expanded in declaration order where the boundary admits them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceType {
    /// A number.
    Number,
    /// A string.
    String,
    /// A finite vocabulary of strings.
    Enum(Vec<String>),
    /// A boolean.
    Bool,
    /// The result of a procedure.
    Unit,
    /// A value that may be absent.
    Option,
    /// A list's element type.
    List(Box<Self>),
    /// Field names and types in declaration order.
    Record(Vec<(String, Self)>),
    /// A record held within a record field.
    NestedRecord,
    /// A list held within another list or a record.
    NestedList,
    /// An action reference.
    Action,
    /// An unresolved element type, such as the item of an untyped empty list.
    Unknown,
}

#[derive(Clone, Copy)]
enum Position {
    Argument,
    Item,
    Field,
}

impl SurfaceType {
    fn checked(ty: &Ty, shapes: &Shapes, position: Position) -> Self {
        match ty {
            Ty::Number | Ty::Id(_, contract_syntax::IdCarrier::Number) => Self::Number,
            Ty::String | Ty::Id(_, contract_syntax::IdCarrier::String) => Self::String,
            Ty::Enum(words) => Self::Enum(words.clone()),
            Ty::TaggedEnum(_) if matches!(position, Position::Field) => Self::NestedRecord,
            Ty::TaggedEnum(name) => Self::Record(
                shapes
                    .enum_record_fields(name)
                    .unwrap_or_default()
                    .iter()
                    .map(|(field, ty)| (field.clone(), Self::checked(ty, shapes, Position::Field)))
                    .collect(),
            ),
            Ty::Bool => Self::Bool,
            Ty::Unit => Self::Unit,
            Ty::Option(_) => Self::Option,
            Ty::List(item) | Ty::BoundedList(item, _) | Ty::Set(item)
                if matches!(position, Position::Argument) =>
            {
                Self::List(Box::new(Self::checked(item, shapes, Position::Item)))
            }
            Ty::List(_) | Ty::BoundedList(..) | Ty::Set(_) | Ty::Map(..) => Self::NestedList,
            Ty::MapEntry(..) => Self::NestedRecord,
            Ty::Record(_) if matches!(position, Position::Field) => Self::NestedRecord,
            Ty::Record(name) => Self::Record(
                shapes.map[name]
                    .iter()
                    .map(|(field, ty)| (field.clone(), Self::checked(ty, shapes, Position::Field)))
                    .collect(),
            ),
            Ty::Action(_) => Self::Action,
            Ty::Unknown => Self::Unknown,
        }
    }
}

impl Lowerer<'_> {
    pub(crate) fn surface(
        &mut self,
        value: &Expr,
        scope: &Scope,
        locals: u16,
        span: Span,
        instance: Option<u32>,
    ) -> Result<SurfacesId, LowerError> {
        let (name, args): (&str, &[Expr]) = match value {
            Expr::Ident(n, _) => (n, &[]),
            Expr::Call(n, args, _) => (n, args),
            _ => return crate::err("lower-surface", "a surface is a name or `name(args)`", span),
        };
        let capture = self
            .sites
            .as_ref()
            .is_some_and(|sites| sites.surface_signatures.is_some());
        let signature = if capture {
            let checked = instance
                .and_then(|instance| self.types.components[0].surface_arguments(instance, span))
                .filter(|checked| checked.len() == args.len())
                .ok_or_else(|| LowerError {
                    id: "lower-surface-signature",
                    message: format!("Drawer {name}: place the call on a canvas with a checked argument signature"),
                    span,
                })?;
            Some(
                checked
                    .iter()
                    .map(|ty| SurfaceType::checked(ty, &self.types.shapes, Position::Argument))
                    .collect(),
            )
        } else {
            None
        };
        let mut codes = Vec::with_capacity(args.len());
        for arg in args {
            let (name, value) = match arg {
                Expr::NamedArg(name, value, _) => (name.as_str(), value.as_ref()),
                _ => ("", arg),
            };
            codes.push((name, self.expr_code(value, scope, locals)?));
        }
        let id = self.b.surface(name, &codes);
        if let Some(signature) = signature {
            self.sites
                .as_mut()
                .unwrap()
                .surface_signatures
                .as_mut()
                .unwrap()
                .insert(id.0, signature);
        }
        Ok(id)
    }
}
