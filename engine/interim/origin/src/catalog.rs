//! The partition's catalog of an app's one origin collection, as every host builds it. The
//! catalog and the rows know the collection's shape by a digest of its declaration, so the
//! rows another declaration wrote are refused when the collection opens and are never read
//! as other fields.

use super::*;
use records::{Collection, Descriptor, Holding, Projection, Scalar};

/// The shape's id in the catalog and in every row: [`records::digest_id`] over the
/// collection's name, its key field's name, and each field's name and kind in order. A
/// reorder, a rename, a kind change, an added or removed field or another key gives
/// another id; a shape the collection does not hold changes nothing.
pub fn shape_id(plan: &CollectionPlan) -> Result<u32, String> {
    let (inner, declaration) = (plan.plan(), plan.declaration());
    let kinds = row_fields(inner, declaration)?;
    let ids = inner.type_(declaration.shape).fields.iter();
    let named = ids.zip(kinds).flat_map(|(id, kind)| {
        let kind = match kind {
            TypeKind::Number => "number",
            TypeKind::Bool => "bool",
            _ => "string",
        };
        [inner.str(inner.field(id).name), kind]
    });
    let key = inner.str(inner.field(declaration.key).name);
    let parts = [declaration.name.as_str(), key].into_iter().chain(named);
    records::digest_id(parts).map_err(|e| format!("collection {:?}: {e:?}", declaration.name))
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
            // A compiled shape numbers a field by its place from 0 (`field_number`).
            number: place as u32,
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
