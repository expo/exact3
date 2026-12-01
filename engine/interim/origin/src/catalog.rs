//! The partition's catalog of an app's one origin collection, as every host builds it. The
//! catalog and the rows know the collection's shape by a digest of its declaration, so the
//! rows another declaration wrote are refused when the collection opens and are never read
//! as other fields.
//!
//! The shape's id is 32 bits, as the store's catalog keeps it: two declarations whose
//! digests share their first four bytes would be taken for one (about one pair in 2^32).

use super::*;
use records::{Collection, Descriptor, Holding, Projection, Scalar};

/// The shape's id in the catalog and in every row: [`records::digest_id`] over the
/// collection's name, its key field's name, and each field's name and declared type in
/// order: a string enum's members in order, an id's entity and carrier, else the scalar.
/// A reorder, a rename, another declared type, an added or removed field or another key
/// gives another id; a shape the collection does not hold, a comment or a moved file
/// changes nothing. A field's parts begin with a token that says how many follow.
pub fn shape_id(plan: &CollectionPlan) -> Result<u32, String> {
    let (inner, declaration) = (plan.plan(), plan.declaration());
    let kinds = row_fields(inner, declaration)?;
    let ids = inner.type_(declaration.shape).fields.iter();
    let key = inner.str(inner.field(declaration.key).name);
    let mut parts = vec![declaration.name.clone(), key.to_owned()];
    for ((id, kind), entity) in ids.zip(kinds).zip(&declaration.entities) {
        let field = inner.field(id);
        let scalar = match kind {
            TypeKind::Number => "number",
            TypeKind::Bool => "bool",
            _ => "string",
        };
        let members = inner.type_(field.ty).fields;
        parts.push(inner.str(field.name).to_owned());
        if !entity.is_empty() {
            parts.extend(["id".to_owned(), entity.clone(), scalar.to_owned()]);
        } else if !members.is_empty() {
            parts.extend(["enum".to_owned(), members.len.to_string()]);
            parts.extend(
                members
                    .iter()
                    .map(|m| inner.str(inner.field(m).name).to_owned()),
            );
        } else {
            parts.push(scalar.to_owned());
        }
    }
    records::digest_id(parts.iter().map(String::as_str))
        .map_err(|e| format!("collection {:?}: {e:?}", declaration.name))
}

/// The partition's catalog as the plan declares its one collection, under `app_id`: each
/// field of the row shape by its kind, the key primary, ordered by the key ascending (the
/// slice's one order), the shape by [`shape_id`].
pub fn descriptor(plan: &CollectionPlan, app_id: &str) -> Result<Descriptor<'static>, String> {
    catalog(plan, app_id, shape_id(plan)?)
}

/// [`descriptor`] with the shape's id given: a host passes [`shape_id`], a test's seed
/// another.
pub fn catalog(
    plan: &CollectionPlan,
    app_id: &str,
    shape: u32,
) -> Result<Descriptor<'static>, String> {
    let (inner, declaration) = (plan.plan(), plan.declaration());
    let kinds = row_fields(inner, declaration)?;
    let key = (declaration.key.0 - inner.type_(declaration.shape).fields.start) as usize;
    let fields: Vec<_> = (kinds.into_iter().enumerate())
        .map(|(place, kind)| records::Field {
            // A compiled shape numbers a field through `field_number`.
            number: field_number(place as u32),
            scalar: match kind {
                TypeKind::Number => Scalar::Number,
                TypeKind::Bool => Scalar::Boolean,
                _ => Scalar::Text,
            },
            nullable: false,
            apart: None,
        })
        .collect();
    let key = fields[key].number;
    let id = collection_id(app_id, &declaration.name)
        .map_err(|e| format!("collection {:?}: {e:?}", declaration.name))?;
    let order = [Projection {
        field: key,
        descending: false,
    }];
    // The catalog lives as long as the writer that reads it: once per start.
    let collections = Box::leak(Box::new([Collection {
        id,
        holding: Holding::Windowed,
        shape,
        version: SHAPE_VERSION,
        fields: Box::leak(fields.into_boxed_slice()),
        primary: Box::leak(Box::new([key])),
        order: Box::leak(Box::new(order)),
        prefix_len: 0,
    }]));
    Ok(Descriptor {
        sources: &[],
        collections,
    })
}
