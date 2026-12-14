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

    /// Only a page reply shares the aggregate limit with earlier replies.
    #[inline(always)]
    fn charge(&self, _nodes: usize, _bytes: usize) -> Result<(), CoreFault> {
        Ok(())
    }

    #[inline(always)]
    fn element(&self, _index: usize) -> Result<(), CoreFault> {
        Ok(())
    }

    #[inline(always)]
    fn child(self, _slot: usize) -> Self {
        self
    }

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
        reader.numbers.charge(1, 0)?;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Limit {
    Aggregate,
    List(std::num::NonZeroU32),
}

/// Shapes omit list maxima. Follow the corresponding type row as the reader descends.
#[derive(Clone, Copy)]
pub(crate) struct Page<'a> {
    pub plan: &'a Plan,
    pub ty: TypesId,
    pub left: &'a std::cell::Cell<Result<(u64, usize), Limit>>,
}

impl Numbers for Page<'_> {
    type Errors = Converted;

    fn charge(&self, nodes: usize, bytes: usize) -> Result<(), CoreFault> {
        let next = self.left.get().and_then(|(n, b)| {
            n.checked_sub(nodes as u64)
                .zip(b.checked_sub(bytes))
                .ok_or(Limit::Aggregate)
        });
        self.left.set(next);
        next.map(drop).map_err(|_| super::Bad)
    }

    fn element(&self, index: usize) -> Result<(), CoreFault> {
        if let Some(maximum) = self.plan.list_length_violation(self.ty, index + 1) {
            self.left.set(Err(Limit::List(maximum)));
            return Err(super::Bad);
        }
        self.charge(1, 0)
    }

    fn child(self, slot: usize) -> Self {
        let row = self.plan.type_(self.ty);
        let ty = match (row.kind, row.elem) {
            (TypeKind::Option | TypeKind::List, Some(ty)) => ty,
            _ => self.plan.fields[row.fields.start as usize + slot].ty,
        };
        Self { ty, ..self }
    }

    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        converted(reader, shape)
    }
}

impl Numbers for Converted {
    type Errors = Converted;

    #[inline(always)]
    fn number(reader: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        converted(reader, shape)
    }
}

#[inline(always)]
fn converted<P: Numbers>(reader: &mut Reader<'_, P>, shape: &Shape) -> Result<Got, CoreFault> {
    let n = reader.number()?;
    Ok((matches!(shape, Shape::Number) && n.is_finite()).then_some(Value::Number(n)))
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
    if !matches!(shape, Shape::Number) {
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
