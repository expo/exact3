//! Pure plan-to-collection catalog derivation over `exact-plan` and `exact-collection-api`
//! (zero `exact-runner` dependency; LLP 1210.003 D1).

use exact_collection_api::{
    self as records, digest_id, Collection, CollectionId, Descriptor, Field, Holding, Projection,
    Row, Scalar, Source, SourceId,
};
use exact_collection_door::Write;
use exact_engine_api::door::{CapturedField, CapturedPoint};
use exact_plan::collection::{CollectionPlan, Declaration};
use exact_plan::{Plan, TypeKind};

/// The source id of a served collection's rows in its partition catalog.
pub const SOURCE: SourceId = 1;
const SHAPE_VERSION: u32 = 1;

/// Convert a 0-based plan field place into a 1-based `u32` collection field number.
pub const fn field_number(place: u32) -> u32 {
    place + 1
}

/// Convert a captured edit point (0-based field places) into a collection door [`Write`].
pub fn port_write(shape: u32, point: &CapturedPoint) -> Write {
    let key = |k: &String| vec![records::Value::Text(k.clone())];
    let row = |fields: &[CapturedField]| Row {
        shape,
        version: SHAPE_VERSION,
        fields: fields.iter().map(port_value).collect(),
    };
    match point {
        CapturedPoint::Add(fields) => Write::Add(row(fields)),
        CapturedPoint::Put(fields) => Write::Put(row(fields)),
        CapturedPoint::Set { key: k, fields } => Write::Set {
            key: key(k),
            fields: fields
                .iter()
                .map(|(place, value)| (field_number(*place), port_value(value)))
                .collect(),
        },
        CapturedPoint::Remove(k) => Write::Remove(key(k)),
    }
}

fn port_value(field: &CapturedField) -> records::Value {
    match field {
        CapturedField::Text(s) => records::Value::Text(s.clone()),
        CapturedField::Number(n) => records::Value::Number(*n),
        CapturedField::Bool(b) => records::Value::Boolean(*b),
    }
}

struct FieldSpec {
    kind: TypeKind,
    optional: bool,
}

fn row_fields(plan: &Plan, decl: &Declaration) -> Result<Vec<FieldSpec>, String> {
    let shape = plan.type_(decl.shape);
    let mut out = Vec::with_capacity(shape.fields.len as usize);
    for id in shape.fields.iter() {
        let field = plan.field(id);
        let ty = plan.type_(field.ty);
        let (kind, optional) = if ty.kind == TypeKind::Option {
            let elem = ty
                .elem
                .ok_or_else(|| "option field missing elem type".to_owned())?;
            let inner = plan.type_(elem);
            (inner.kind, true)
        } else {
            (ty.kind, false)
        };
        out.push(FieldSpec { kind, optional });
    }
    Ok(out)
}

/// Deterministic 32-bit digest identifying a collection's declared row schema.
pub fn shape_id(plan: &CollectionPlan) -> Result<u32, String> {
    let (inner, declaration) = (plan.plan(), plan.declaration());
    let kinds = row_fields(inner, declaration)?;
    let ids = inner.type_(declaration.shape).fields.iter();
    let key = inner.str(inner.field(declaration.key).name);
    let mut parts = vec![declaration.name.clone(), key.to_owned()];
    if let Some(served) = &declaration.served {
        let ranked = declaration.is_in_served_order();
        match (served.second_key, ranked) {
            (None, false) => parts.push("served".into()),
            (second, _) => {
                let count = if second.is_some() { "2" } else { "1" };
                let order = if ranked { "position" } else { "key" };
                parts.extend(["served-v2", count, order].map(str::to_owned));
                parts.extend(second.map(|id| inner.str(inner.field(id).name).to_owned()));
            }
        }
    }
    for ((id, field_kind), entity) in ids.zip(kinds).zip(&declaration.entities) {
        let field = inner.field(id);
        if field_kind.optional {
            parts.push("option".to_owned());
        }
        let scalar = match field_kind.kind {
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
    digest_id(parts.iter().map(String::as_str))
        .map_err(|e| format!("collection {:?}: {e:?}", declaration.name))
}

/// Derive a partition `Descriptor` from a `CollectionPlan` under `app_id`.
pub fn descriptor(plan: &CollectionPlan, app_id: &str) -> Result<Descriptor<'static>, String> {
    catalog(plan, app_id, shape_id(plan)?)
}

/// Derive a partition `Descriptor` with an explicit `shape` id (for seeded tests).
pub fn catalog(
    plan: &CollectionPlan,
    app_id: &str,
    shape: u32,
) -> Result<Descriptor<'static>, String> {
    let (inner, decl) = (plan.plan(), plan.declaration());
    let id: CollectionId = exact_collection_door::collection_id(app_id, &decl.name)
        .map_err(|e| format!("collection id {:?}: {e:?}", decl.name))?;
    let specs = row_fields(inner, decl)?;
    let start = inner.type_(decl.shape).fields.start;
    let first_key = (decl.key.0 - start) as usize;
    let second_key_place = decl
        .served
        .as_ref()
        .and_then(|s| s.second_key)
        .map(|fid| (fid.0 - start) as usize);
    let is_key = |place: usize| place == first_key || second_key_place == Some(place);
    let mut fields: Vec<Field> = specs
        .into_iter()
        .enumerate()
        .map(|(place, spec)| Field {
            number: field_number(u32::try_from(place).expect("field place fits u32")),
            scalar: match spec.kind {
                TypeKind::Number if is_key(place) && decl.served.is_some() => Scalar::Signed,
                TypeKind::Number => Scalar::Number,
                TypeKind::Bool => Scalar::Boolean,
                _ => Scalar::Text,
            },
            nullable: spec.optional,
            apart: None,
        })
        .collect();
    let key = fields
        .get(first_key)
        .ok_or_else(|| format!("collection {:?}: missing key field", decl.name))?
        .number;
    let second_key = second_key_place.map(|place| fields[place].number);
    let served_position = decl.is_in_served_order().then(|| {
        let number = field_number(u32::try_from(fields.len()).expect("field place fits u32"));
        fields.push(Field {
            number,
            scalar: Scalar::Unsigned,
            nullable: false,
            apart: None,
        });
        number
    });
    let primary_vec = match second_key {
        Some(second) => vec![key, second],
        None => vec![key],
    };
    let order_vec: Vec<Projection> = if let Some((fid, descending)) = decl.projected_order() {
        vec![Projection {
            field: field_number(fid.0 - start),
            descending,
        }]
    } else if let Some(pos) = served_position {
        vec![Projection {
            field: pos,
            descending: false,
        }]
    } else {
        primary_vec
            .iter()
            .map(|&field| Projection {
                field,
                descending: false,
            })
            .collect()
    };
    let fields: &'static [Field] = Box::leak(fields.into_boxed_slice());
    let primary: &'static [u32] = Box::leak(primary_vec.into_boxed_slice());
    let order: &'static [Projection] = Box::leak(order_vec.into_boxed_slice());
    let collections: &'static [Collection<'static>] = Box::leak(Box::new([Collection {
        id,
        holding: Holding::Windowed,
        shape,
        version: SHAPE_VERSION,
        fields,
        primary,
        order,
        prefix_len: 0,
    }]));
    let sources: &'static [Source<'static>] = if decl.served.is_some() {
        Box::leak(Box::new([Source {
            id: SOURCE,
            collections: Box::leak(Box::new([id])),
        }]))
    } else {
        &[]
    };
    Ok(Descriptor {
        sources,
        collections,
    })
}
