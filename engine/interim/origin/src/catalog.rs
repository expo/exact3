//! The partition's catalog of an app's one origin collection, as every host builds it. The
//! catalog and the rows know the collection's shape by a digest of its declaration, so the
//! rows another declaration wrote are refused when the collection opens and are never read
//! as other fields.
//!
//! The shape's id is 32 bits, as the store's catalog keeps it: two declarations whose
//! digests share their first four bytes would be taken for one (about one pair in 2^32).

use super::*;
use records::{Collection, Descriptor, Holding, Projection, Scalar, Source, SourceId};

/// The source of a served collection's rows, in its partition's catalog.
pub const SOURCE: SourceId = 1;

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
            TypeKind::Int => "int",
            TypeKind::Float => "float",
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
/// field of the row shape by its kind, one or two primary fields, and the declared key
/// order, projected origin order or reply-position order. The row carries the shape from [`shape_id`].
pub fn descriptor(plan: &CollectionPlan, app_id: &str) -> Result<Descriptor<'static>, String> {
    catalog(plan, app_id, shape_id(plan)?)
}

/// [`descriptor`] with the shape's id given: a host passes [`shape_id`], a test's seed
/// another. A served collection's catalog names its [`SOURCE`].
pub fn catalog(
    plan: &CollectionPlan,
    app_id: &str,
    shape: u32,
) -> Result<Descriptor<'static>, String> {
    let mut parts = Parts::new(plan, app_id)?;
    let fields: &'static [_] = Box::leak(std::mem::take(&mut parts.fields).into_boxed_slice());
    let id = parts.id;
    let collections = parts.with_collection(shape, |collection| {
        let order: Box<[_]> = collection
            .order
            .iter()
            .map(|p| Projection {
                field: p.field,
                descending: p.descending,
            })
            .collect();
        Box::leak(Box::new([Collection {
            id,
            holding: Holding::Windowed,
            shape,
            version: SHAPE_VERSION,
            fields,
            primary: Box::leak(Box::from(collection.primary)),
            order: Box::leak(order),
            prefix_len: 0,
        }]))
    });
    let sources: &[Source] = match plan.declaration().served {
        Some(_) => Box::leak(Box::new([Source {
            id: SOURCE,
            collections: Box::leak(Box::new([id])),
        }])),
        None => &[],
    };
    Ok(Descriptor {
        sources,
        collections,
    })
}

/// The collection's id, its fields as the catalog declares them, its primary key numbers,
/// its order projections, and its trailing served-position field number when ordered served.
pub(crate) struct Parts {
    pub(crate) id: records::CollectionId,
    pub(crate) fields: Vec<records::Field>,
    key: u32,
    projected: Option<(u32, bool)>,
    second_key: Option<u32>,
    pub(crate) served_position: Option<u32>,
}

impl Parts {
    /// Each field of the row shape by its kind, numbered by [`field_number`]; an option's
    /// field nullable. A served number key is stored exactly, as a signed integer.
    pub(crate) fn new(plan: &CollectionPlan, app_id: &str) -> Result<Self, String> {
        let (inner, declaration) = (plan.plan(), plan.declaration());
        let kinds = row_fields(inner, declaration)?;
        let start = inner.type_(declaration.shape).fields.start;
        let first_key = (declaration.key.0 - start) as usize;
        let second_key = declaration
            .served
            .as_ref()
            .and_then(|s| s.second_key)
            .map(|id| (id.0 - start) as usize);
        let is_key = |place: usize| place == first_key || second_key == Some(place);
        let mut fields: Vec<_> = (kinds.into_iter().enumerate())
            .map(|(place, field)| records::Field {
                // A compiled shape numbers a field through `field_number`.
                number: field_number(place as u32),
                scalar: match field.kind {
                    TypeKind::Number if is_key(place) && declaration.served.is_some() => {
                        Scalar::Signed
                    }
                    TypeKind::Int => Scalar::Signed,
                    TypeKind::Number | TypeKind::Float => Scalar::Number,
                    TypeKind::Bool => Scalar::Boolean,
                    _ => Scalar::Text,
                },
                nullable: field.optional,
                apart: None,
            })
            .collect();
        let key = fields[first_key].number;
        let second_key = second_key.map(|slot| fields[slot].number);
        let served_position = declaration.is_in_served_order().then(|| {
            let number = field_number(fields.len() as u32);
            fields.push(records::Field {
                number,
                scalar: Scalar::Unsigned,
                nullable: false,
                apart: None,
            });
            number
        });
        let id = collection_id(app_id, &declaration.name)
            .map_err(|e| format!("collection {:?}: {e:?}", declaration.name))?;
        Ok(Self {
            id,
            fields,
            key,
            projected: plan
                .projected_order()
                .map(|(field, descending)| (field_number(field.0 - start), descending)),
            second_key,
            served_position,
        })
    }

    /// The collection these parts declare, borrowing its fields and stack projections.
    pub(crate) fn with_collection<T>(&self, shape: u32, f: impl FnOnce(Collection<'_>) -> T) -> T {
        let len = 1 + usize::from(self.second_key.is_some());
        let keys = [self.key, self.second_key.unwrap_or(self.key)];
        let mut order =
            [self.served_position.unwrap_or(self.key), keys[1]].map(|field| Projection {
                field,
                descending: false,
            });
        if let Some((field, descending)) = self.projected {
            order[0] = Projection { field, descending };
        }
        let ordered = if self.served_position.is_some() {
            1
        } else {
            len
        };
        f(Collection {
            id: self.id,
            holding: Holding::Windowed,
            shape,
            version: SHAPE_VERSION,
            fields: &self.fields,
            primary: &keys[..len],
            order: &order[..ordered],
            prefix_len: 0,
        })
    }
}
