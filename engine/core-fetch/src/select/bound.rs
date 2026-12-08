//! What a selected number becomes: an `f64` for a reply decoded into a value, or the
//! text the body spells it with for a reply bound to a collection, whose converter
//! applies the number rules a key or a count needs.
use super::{Got, Reader, Selection};
use exact_core::CoreFault;
use exact_js_value::Shape;
use exact_plan::{Plan, TypeKind, TypesId, Value};

/// One number lexeme read into the reader's scratch string under the JSON number
/// grammar, counted in development builds. The one scan both policies expand in place.
macro_rules! lexeme {
    ($reader:ident) => {
        $reader.lexeme.clear();
        if $reader.json.peek() == Some(b'-') {
            $reader.push()?;
        }
        if $reader.json.peek() == Some(b'0') {
            $reader.push()?;
        } else {
            $reader.digits()?;
        }
        if $reader.json.peek() == Some(b'.') {
            $reader.push()?;
            $reader.digits()?;
        }
        if matches!($reader.json.peek(), Some(b'e' | b'E')) {
            $reader.push()?;
            if matches!($reader.json.peek(), Some(b'+' | b'-')) {
                $reader.push()?;
            }
            $reader.digits()?;
        }
        #[cfg(debug_assertions)]
        {
            $reader.counts.numbers += 1;
        }
    };
}
pub(crate) use lexeme;

/// What a selected number becomes and how the reader projects the selected value.
/// Ordinary and flat bound requests use policies without per-reply configuration.
pub(crate) trait Numbers: Copy {
    /// The policy of the second pass over a GraphQL reply whose root is projected, which
    /// reads only `errors` after this pass has validated every number in the body.
    type Errors: Numbers + Default;

    const FLAT_FAILURE: bool = false;

    /// The number at the cursor as `shape` selects it.
    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault>;

    /// An ignored number at the cursor, converted so that one no `f64` holds is refused.
    #[inline(always)]
    fn ignored(reader: &mut Reader<'_, Self>) -> Result<(), CoreFault> {
        reader.number().map(drop)
    }

    /// Project the value reached at the pointer's end.
    #[inline(always)]
    fn leaf(
        reader: &mut Reader<'_, Self>,
        selection: &Selection<'_>,
        depth: usize,
    ) -> Result<Got, CoreFault> {
        reader.project(selection.shape, depth, selection.held)
    }
}

/// A selected number converted once to a finite `f64`.
#[derive(Clone, Copy, Default)]
pub(crate) struct Converted;

/// A selected number handed over as its lexeme, exactly as the body spells it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Spelled;

/// Each number checked against the JSON number grammar and converted to nothing: the
/// errors pass after [`Spelled`], which has already decided every number in the body.
#[derive(Clone, Copy, Default)]
pub(crate) struct Checked;

impl Numbers for Converted {
    type Errors = Converted;

    #[inline(always)]
    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        let n = reader.number()?;
        Ok(match shape {
            Shape::Number if n.is_finite() => Some(Value::Number(n)),
            Shape::Int
                if n.is_finite()
                    && n.fract() == 0.0
                    && n >= exact_plan::numeric::I53_MIN as f64
                    && n <= exact_plan::numeric::I53_MAX as f64
                    && exact_plan::numeric::is_i53(n as i64) =>
            {
                Some(Value::Int(n as i64))
            }
            Shape::Float => exact_plan::numeric::canonical_f64(n).map(Value::Float),
            _ => None,
        })
    }
}

impl Numbers for Spelled {
    type Errors = Checked;
    const FLAT_FAILURE: bool = true;

    /// The lexeme has passed the JSON number grammar and nothing more: one no `f64`
    /// holds (`1e400`) is handed over too, and the converter decides. A number where the
    /// type is not `number` is converted and refused as [`Converted`] refuses it.
    #[inline(always)]
    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        spelled_number(reader, shape)
    }
}

#[inline(always)]
fn spelled_number<P: Numbers>(reader: &mut Reader<'_, P>, shape: &Shape) -> Result<Got, CoreFault> {
    if !matches!(shape, Shape::Number | Shape::Int | Shape::Float) {
        reader.number()?;
        return Ok(None);
    }
    lexeme!(reader);
    let text = Value::str(&reader.lexeme);
    #[cfg(debug_assertions)]
    {
        reader.counts.copied += reader.lexeme.len() as u64;
    }
    Ok(Some(reader.built(text)))
}

impl Numbers for Checked {
    type Errors = Checked;

    /// Selects nothing: this policy only reads a body another pass has projected.
    fn number(reader: &mut Reader<'_, Self>, _: &Shape) -> Result<Got, CoreFault> {
        Self::ignored(reader).map(|()| None)
    }

    #[inline(always)]
    fn ignored(reader: &mut Reader<'_, Self>) -> Result<(), CoreFault> {
        lexeme!(reader);
        Ok(())
    }
}

/// Whether `v` conforms to `ty` with each `number` a string, as [`Spelled`] selects it;
/// every other kind is checked as a value decoded with numbers converted is.
pub(crate) fn conforms_spelled(plan: &Plan, ty: TypesId, v: &Value) -> bool {
    let row = plan.type_(ty);
    match (row.kind, v) {
        (TypeKind::Number, v) => v.is_str(),
        (TypeKind::Option, Value::Option(Some(inner))) => {
            row.elem.is_some_and(|e| conforms_spelled(plan, e, inner))
        }
        (TypeKind::List, Value::List(items)) => row.elem.is_some_and(|e| {
            plan.list_length_violation(ty, items.len()).is_none()
                && items.iter().all(|x| conforms_spelled(plan, e, x))
        }),
        (TypeKind::Record, Value::Record(values)) => {
            let fields = row.fields;
            values.len() == fields.len as usize
                && (fields.iter().zip(values.iter()))
                    .all(|(f, v)| conforms_spelled(plan, plan.field(f).ty, v))
        }
        _ => v.conforms(plan, ty),
    }
}

mod fields;
pub use fields::MappedFieldFailure;
pub(crate) use fields::{select_mapped, select_mapped_by};

#[cfg(all(test, debug_assertions))]
mod tests;
