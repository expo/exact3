//! Single-pass per-field JSON Pointer extraction for bound collection replies.
use super::super::{array_index, json_kind, scalar_kind, Counts, Got, Reader, Selection};
use super::{spelled_number, Checked, Numbers};
use exact_core::CoreFault::{self, MalformedRecord as Bad};
use exact_js_value::Shape;
use exact_plan::Value;

use std::cell::Cell;

/// A selected row field whose JSON kind does not match the declared type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MappedFieldFailure {
    /// Zero-based row within the selected list.
    pub row: usize,
    /// Zero-based field within the record; none when the row is not a record.
    pub slot: Option<usize>,
    /// The scalar type the field declares, or `object` for a row.
    pub expected: &'static str,
    /// The JSON kind present at the field's path or the row, or `missing`.
    pub actual: &'static str,
}

struct Field<'a> {
    path: Vec<String>,
    shape: &'a Shape,
    slot: usize,
}

type Found = Option<(Got, &'static str)>;

#[derive(Clone, Copy)]
struct Mapped<'a> {
    fields: &'a [(String, Shape)],
    paths: &'a [Field<'a>],
    failure: &'a Cell<Option<MappedFieldFailure>>,
}

fn scalar(shape: &Shape) -> &Shape {
    match shape {
        Shape::Option(inner) => inner,
        shape => shape,
    }
}

impl Numbers for Mapped<'_> {
    type Errors = Checked;

    #[inline(always)]
    fn number(r: &mut Reader<'_, Self>, shape: &Shape) -> Result<Got, CoreFault> {
        spelled_number(r, shape)
    }

    fn leaf(r: &mut Reader<'_, Self>, _: &Selection<'_>, depth: usize) -> Result<Got, CoreFault> {
        let Mapped {
            fields,
            paths,
            failure,
        } = r.numbers;
        r.json.space();
        if r.json.peek() != Some(b'[') {
            r.skip(depth)?;
            return Ok(None);
        }
        r.open(depth)?;
        // The diagnostic is this projection's: a later duplicate source member wins.
        failure.set(None);
        let mut list = Vec::new();
        let mut failed = false;
        r.elements(|r, row| {
            if failed {
                return r.skip(depth + 1);
            }
            r.json.space();
            let byte = r.json.peek().ok_or(Bad)?;
            if !matches!(byte, b'{' | b'[') {
                r.skip(depth + 1)?;
                failed = true;
                failure.set(Some(MappedFieldFailure {
                    row,
                    slot: None,
                    expected: "object",
                    actual: json_kind(byte),
                }));
                return Ok(());
            }
            let mut found = vec![None; fields.len()];
            walk(r, depth + 1, paths, 0, &mut found)?;
            let mut values = Vec::new();
            values.try_reserve(fields.len())?;
            for (slot, (value, (_, shape))) in found.into_iter().zip(fields).enumerate() {
                let (value, actual) = value.unwrap_or((None, "missing"));
                match (value, shape, actual) {
                    (Some(v), Shape::Option(_), _) => values.push(Value::some(v)),
                    (Some(v), _, _) => values.push(v),
                    (None, Shape::Option(_), "missing" | "null") => values.push(Value::NONE),
                    _ => {
                        let expected = scalar_kind(shape);
                        failure.set(Some(MappedFieldFailure {
                            row,
                            slot: Some(slot),
                            expected,
                            actual,
                        }));
                        failed = true;
                        return Ok(());
                    }
                }
            }
            list.try_reserve(1)?;
            list.push(r.built(Value::record(values)));
            Ok(())
        })?;
        // Carry the winning projection's diagnostic through duplicate source members
        // and the GraphQL errors check. A selected list cannot otherwise return Unit.
        Ok(Some(if failed {
            Value::Unit
        } else {
            r.built(Value::list(list))
        }))
    }
}

fn walk(
    r: &mut Reader<'_, Mapped<'_>>,
    depth: usize,
    paths: &[Field<'_>],
    level: usize,
    found: &mut [Found],
) -> Result<(), CoreFault> {
    r.json.space();
    let byte = r.json.peek().ok_or(Bad)?;
    let first = &paths[0];
    if first.path.len() == level {
        let actual = json_kind(byte);
        let value = r.project(first.shape, depth, None)?;
        for field in paths {
            found[field.slot] = Some((value.clone(), actual));
        }
        return Ok(());
    }

    let groups = || paths.chunk_by(|a, b| a.path[level] == b.path[level]);
    match byte {
        b'{' => {
            r.open(depth)?;
            let groups: Vec<_> = groups().collect();
            let names: Vec<_> = groups.iter().map(|g| g[0].path[level].as_str()).collect();
            r.members(
                |r, idx| {
                    let Some(i) = idx else {
                        return r.skip(depth + 1);
                    };
                    let group = groups[i];
                    // The last object member owns all fields below it, including missing ones.
                    for field in group {
                        found[field.slot] = None;
                    }
                    walk(r, depth + 1, group, level + 1, found)
                },
                &names,
            )
        }
        b'[' => {
            r.open(depth)?;
            let indices: Vec<_> = groups()
                .filter_map(|g| Some((array_index(&g[0].path[level])?, g)))
                .collect();
            r.elements(|r, i| match indices.iter().find(|(index, _)| *index == i) {
                Some((_, group)) => walk(r, depth + 1, group, level + 1, found),
                None => r.skip(depth + 1),
            })
        }
        _ => r.skip(depth),
    }
}

pub(crate) fn select_mapped(
    body: &[u8],
    selection: &Selection<'_>,
    field_pointers: &[String],
) -> (Option<Result<Value, MappedFieldFailure>>, Counts) {
    select_mapped_by(body, selection, field_pointers, super::super::Whole)
}

pub(crate) fn select_mapped_by(
    body: &[u8],
    selection: &Selection<'_>,
    field_pointers: &[String],
    doc: impl super::super::Document,
) -> (Option<Result<Value, MappedFieldFailure>>, Counts) {
    let refused = (None, Counts::default());
    let Shape::List(inner) = selection.shape else {
        return refused;
    };
    let Shape::Record(fields) = inner.as_ref() else {
        return refused;
    };
    if fields.len() != field_pointers.len() {
        return refused;
    }
    let mut paths = Vec::new();
    for (slot, ((name, shape), pointer)) in fields.iter().zip(field_pointers).enumerate() {
        let path = if pointer.is_empty() {
            vec![name.clone()]
        } else if let Some(path) = exact_plan::collection::parse_field_pointer(pointer) {
            path
        } else {
            return refused;
        };
        paths.push(Field {
            path,
            shape: scalar(shape),
            slot,
        });
    }
    paths.sort_by(|a, b| a.path.cmp(&b.path));
    if paths.is_empty()
        || paths.windows(2).any(|p| {
            p[1].path.starts_with(&p[0].path)
                && (p[0].path.len() != p[1].path.len() || p[0].shape != p[1].shape)
        })
    {
        return refused;
    }
    let failure = Cell::new(None);
    let (value, counts) = super::super::select_with_by(
        body,
        selection,
        Mapped {
            fields,
            paths: &paths,
            failure: &failure,
        },
        doc,
    );
    let value = match value {
        Some(Value::Unit) => failure.get().map(Err),
        value => value.map(Ok),
    };
    (value, counts)
}
